//! Windows.Graphics.Capture of a monitor or a window. The newest picture is the pool surface of the
//! newest frame, read in place, or where that cannot be sampled a copy in an own texture.

use super::{
    compose::texture,
    device::{Gpu, fail},
};
use crate::{
    Error, Result,
    frame::Rect,
    platform::{self, guard, windows::sources::may_see},
    timeline::SECOND,
    video::Change,
};
use std::{
    sync::{
        Arc, Condvar, Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::Duration,
};
use windows::{
    Foundation::{Metadata::ApiInformation, TimeSpan, TypedEventHandler},
    Graphics::{
        Capture::{
            Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureDirtyRegionMode, GraphicsCaptureItem,
            GraphicsCaptureSession,
        },
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
        SizeInt32,
    },
    Win32::{
        Foundation::HWND,
        Graphics::{
            Direct3D11::*,
            Dxgi::{
                Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
                IDXGIDevice,
            },
            Gdi::HMONITOR,
        },
        System::WinRT::{
            Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
            Graphics::Capture::IGraphicsCaptureItemInterop,
        },
        UI::WindowsAndMessaging::IsWindow,
    },
    core::{HSTRING, Interface, factory},
};

/// Frames the pool holds. More than the callers need, so that a late tick still finds the newest: one of them
/// may be the frame that is kept while the screen is read in place, and one the picture that waits for its turn.
const BUFFERS: i32 = 4;
/// How often the copy path copies the whole picture whatever the regions say.
const REFRESH: i64 = 5 * SECOND;

#[derive(Clone, Copy)]
pub(super) enum Item {
    Monitor(HMONITOR),
    Window(HWND),
}

impl Item {
    pub fn create(&self) -> Result<GraphicsCaptureItem> {
        let allowed = match self {
            Self::Monitor(_) => guard::screen(),
            Self::Window(w) => may_see(*w),
        };
        if !allowed {
            return Err(guard::refused());
        }
        // Every call of IsSupported leaves an ALPC port open until the process ends (measured: 60 calls, 60 ports).
        static SUPPORTED: OnceLock<bool> = OnceLock::new();
        if !SUPPORTED.get_or_init(|| GraphicsCaptureSession::IsSupported().unwrap_or(false)) {
            return Err(Error::Unsupported("Windows.Graphics.Capture needs Windows 10 version 1903".into()));
        }
        let interop =
            factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().map_err(fail("Starting the capture"))?;
        match self {
            Self::Monitor(m) => unsafe { interop.CreateForMonitor(*m) }.map_err(fail("Capturing the display")),
            Self::Window(w) => unsafe { interop.CreateForWindow(*w) }.map_err(|e| {
                let open = unsafe { IsWindow(Some(*w)) }.as_bool();
                if open { fail("Capturing the window")(e) } else { Error::SourceClosed }
            }),
        }
    }
}

/// The newest screen picture: a texture the compositor reads, or for the CPU path one that can be mapped.
/// The GPU path reads a WGC pool surface in place, so the picture is the part of `tex` from `origin` to `last`.
pub(super) struct Screen {
    pub tex: ID3D11Texture2D,
    pub(super) srv: Option<ID3D11ShaderResourceView>,
    pub size: (u32, u32),
    pub origin: (u32, u32),
    /// The last pixel of `tex` that holds picture.
    pub last: (u32, u32),
}

impl Screen {
    /// The GPU path's picture until the first frame arrives: one black pixel. The compositor reads it for every
    /// pixel of the frame, so nothing of the full size is allocated for a picture nobody has seen yet.
    pub const BLANK: (u32, u32) = (1, 1);

    fn new(gpu: &Gpu, size: (u32, u32), cpu: bool) -> Result<Self> {
        let err = fail("Creating the screen texture");
        if cpu {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: size.0,
                Height: size.1,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_STAGING,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                ..Default::default()
            };
            let mut tex = None;
            unsafe { gpu.dev.CreateTexture2D(&desc, None, Some(&mut tex)) }.map_err(err)?;
            return Ok(Self::whole(tex.expect("set on success"), None, size));
        }
        let bind = D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET;
        let tex = texture(&gpu.dev, size, DXGI_FORMAT_B8G8R8A8_UNORM, bind, None)?;
        let (mut srv, mut rtv) = (None, None);
        unsafe {
            gpu.dev.CreateShaderResourceView(&tex, None, Some(&mut srv)).map_err(&err)?;
            gpu.dev.CreateRenderTargetView(&tex, None, Some(&mut rtv)).map_err(&err)?;
            // Black until the first frame arrives.
            gpu.ctx.ClearRenderTargetView(&rtv.expect("set on success"), &[0.0, 0.0, 0.0, 1.0]);
        }
        Ok(Self::whole(tex, srv, size))
    }

    /// A picture that fills its texture.
    pub fn whole(tex: ID3D11Texture2D, srv: Option<ID3D11ShaderResourceView>, size: (u32, u32)) -> Self {
        Self { tex, srv, size, origin: (0, 0), last: (size.0.saturating_sub(1), size.1.saturating_sub(1)) }
    }

    /// The compositor's view of a screen made for the GPU path.
    pub fn view(&self) -> &ID3D11ShaderResourceView {
        self.srv.as_ref().expect("the GPU path creates a view")
    }
}

pub(super) struct Capture {
    _item: GraphicsCaptureItem,
    window: Option<HWND>,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    d3d: IDirect3DDevice,
    closed: Arc<AtomicBool>,
    /// Set when the pool receives a frame, for `wait`.
    arrived: Arc<(Mutex<bool>, Condvar)>,
    /// Pool size, which follows the content of a window that is resized.
    pool_size: SizeInt32,
    /// The part of the frame to keep; `None` is all of it.
    crop: Option<Rect>,
    /// The display changed size under an area recording.
    moved: bool,
    /// The screen is read on the CPU.
    cpu: bool,
    /// The frame whose surface is the screen, kept (open) until a newer one replaces it: a static screen
    /// sends no new frames, and the recorder still encodes from this one.
    held: Option<Direct3D11CaptureFrame>,
    /// Pictures pulled from the pool and not taken yet, oldest first, with their capture times.
    waiting: Vec<(i64, Direct3D11CaptureFrame)>,
    /// A frame of the recording.
    step: i64,
    /// The capture time of the picture taken last.
    pub(super) taken: i64,
    /// Capturing begins with the first `update`.
    started: bool,
    /// Views of the pool surfaces, which the pool reuses.
    views: Vec<(ID3D11Texture2D, ID3D11ShaderResourceView)>,
    pub screen: Screen,
    /// Frames report the regions they changed (Windows 11 24H2 and later).
    regions: bool,
    /// Regions of the frames taken since the last picture was adopted, in frame coordinates.
    damage: Vec<Rect>,
    /// The next picture is a whole new one: the first, after a resize, in a new texture, or when a frame
    /// reported no regions.
    whole: bool,
    /// The part of `screen` (in crop coordinates) that the last picture changed; empty is all of it. The CPU
    /// path can then leave the rest of its staging texture, which keeps the previous picture, alone.
    pub dirty: Vec<Rect>,
    /// When the copy path next copies the whole picture.
    refresh_at: i64,
}

pub(super) fn has(property: &str) -> bool {
    let class = HSTRING::from("Windows.Graphics.Capture.GraphicsCaptureSession");
    ApiInformation::IsPropertyPresent(&class, &HSTRING::from(property)).unwrap_or(false)
}

impl Capture {
    pub fn open(
        gpu: &Gpu,
        source: Item,
        item: GraphicsCaptureItem,
        crop: Option<Rect>,
        cursor: bool,
        fps: u32,
        cpu: bool,
    ) -> Result<Self> {
        let err = fail("Starting the capture");
        let dxgi = gpu.dev.cast::<IDXGIDevice>().map_err(&err)?;
        let d3d = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }
            .map_err(&err)?
            .cast::<IDirect3DDevice>()
            .map_err(&err)?;
        let pool_size = item.Size().map_err(&err)?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &d3d,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            BUFFERS,
            pool_size,
        )
        .map_err(&err)?;
        let session = pool.CreateCaptureSession(&item).map_err(&err)?;
        // Older Windows lacks these switches; the capture then shows the cursor and a border.
        if has("IsCursorCaptureEnabled") {
            session.SetIsCursorCaptureEnabled(cursor).map_err(&err)?;
        }
        if has("IsBorderRequired") {
            let _ = session.SetIsBorderRequired(false); // refused where the user has not allowed it
        }
        // ReportOnly adds the changed regions to a frame that still holds the whole picture; ReportAndRender
        // renders only those regions into the buffer, which would leave the rest of it stale.
        let regions =
            has("DirtyRegionMode") && session.SetDirtyRegionMode(GraphicsCaptureDirtyRegionMode::ReportOnly).is_ok();
        if has("MinUpdateInterval") {
            // The default delivers every third refresh of a 144 Hz panel: 48 pictures per second.
            // A tenth of a frame, not 80%: at 80% WGC skipped ~41 of 446 frames on fast motion
            // (live bench 2026-12-17), at 10% none.
            let interval = 100 * 10_000 / i64::from(fps.max(1));
            session.SetMinUpdateInterval(TimeSpan { duration: interval }).map_err(&err)?;
        }
        let closed = Arc::new(AtomicBool::new(false));
        let flag = closed.clone();
        item.Closed(&TypedEventHandler::new(move |_, _| {
            flag.store(true, Relaxed);
            Ok(())
        }))
        .map_err(&err)?;
        let arrived = Arc::new((Mutex::new(false), Condvar::new()));
        let signal = arrived.clone();
        pool.FrameArrived(&TypedEventHandler::new(move |_, _| {
            *signal.0.lock().unwrap_or_else(PoisonError::into_inner) = true;
            signal.1.notify_one();
            Ok(())
        }))
        .map_err(&err)?;
        let size = crop.map_or((pool_size.Width as u32, pool_size.Height as u32), |c| (c.w, c.h));
        let window = if let Item::Window(w) = source { Some(w) } else { None };
        Ok(Self {
            _item: item,
            window,
            pool,
            session,
            d3d,
            closed,
            arrived,
            pool_size,
            crop,
            cpu,
            held: None,
            waiting: Vec::new(),
            step: SECOND / i64::from(fps.max(1)),
            taken: 0,
            started: false,
            views: Vec::new(),
            screen: Screen::new(gpu, if cpu { size } else { Screen::BLANK }, cpu)?,
            regions,
            damage: Vec::new(),
            whole: true,
            dirty: Vec::new(),
            refresh_at: 0,
            moved: false,
        })
    }

    /// Set once the display changed under an area recording.
    pub fn warning(&self) -> Option<&'static str> {
        let text = "The display changed, so the recorded area may be wrong. Stop and choose the area again.";
        self.moved.then_some(text)
    }

    /// Remembers what `frame` changed; a frame that reports no regions changed all of it.
    fn note(&mut self, frame: &Direct3D11CaptureFrame) {
        // shortcut: more than 64 rectangles count as the whole picture, when a scene needs finer, merge them.
        let regions = self.regions.then(|| frame.DirtyRegions().ok()).flatten();
        match regions {
            Some(list) if (1..=64).contains(&list.Size().unwrap_or(0)) && self.damage.len() < 64 => {
                let rect = |r: windows::Graphics::RectInt32| Rect {
                    x: r.X,
                    y: r.Y,
                    w: r.Width.max(0) as u32,
                    h: r.Height.max(0) as u32,
                };
                self.damage.extend(list.into_iter().map(rect));
            }
            _ => self.whole = true,
        }
    }

    /// Sets `dirty` from the regions noted since the last picture: in crop coordinates, cut to `inside`.
    fn take_dirty(&mut self, (ox, oy): (u32, u32), inside: Rect) {
        self.dirty.clear();
        if !std::mem::take(&mut self.whole) {
            let shifted = self.damage.iter().map(|r| Rect { x: r.x - ox as i32, y: r.y - oy as i32, ..*r });
            self.dirty.extend(shifted.filter_map(|r| r.intersect(inside))); // none left: all of it
        }
        self.damage.clear();
    }

    /// Waits for a new picture, at most `still`.
    pub fn wait(&self, still: Duration) {
        if !self.waiting.is_empty() {
            return;
        }
        let (arrived, signal) = &*self.arrived;
        let guard = arrived.lock().unwrap_or_else(PoisonError::into_inner);
        let waited = signal.wait_timeout_while(guard, still, |arrived| !*arrived);
        *waited.unwrap_or_else(PoisonError::into_inner).0 = false;
    }

    /// Takes the newest frame, if any, as the screen and says what it changed. `SourceClosed` ends the recording.
    pub fn update(&mut self, gpu: &Gpu) -> Result<Option<Change>> {
        let err = fail("Capturing the screen");
        // A destroyed window raised no Closed event within seconds on Windows 11 (build 26300).
        let gone = self.window.is_some_and(|w| !unsafe { IsWindow(Some(w)) }.as_bool());
        if gone || self.closed.load(Relaxed) {
            return Err(Error::SourceClosed);
        }
        // Not in `open`: the pool keeps the first pictures nobody takes and drops the newer ones, so a capture that
        // runs while the encoder opens, seconds on a new computer, gives the first frame a picture from back then.
        if !std::mem::replace(&mut self.started, true) {
            self.session.StartCapture().map_err(&err)?;
        }
        while let Ok(frame) = self.pool.TryGetNextFrame() {
            // In 100 ns units of QueryPerformanceCounter time.
            let time = frame.SystemRelativeTime().map_or_else(|_| platform::now(), |t| t.duration * 100);
            self.waiting.push((time, frame));
        }
        let times: Vec<i64> = self.waiting.iter().map(|w| w.0).collect();
        // The pool is made again for a new size and the pictures that wait go with it, so only the newest counts then:
        // the one before may show a window that has not painted itself in its new size yet.
        let pool = (self.pool_size.Width, self.pool_size.Height);
        let resized = self.waiting.iter().any(|(_, f)| f.ContentSize().is_ok_and(|s| (s.Width, s.Height) != pool));
        let skip = if resized { times.len() - 1 } else { choose(self.taken, &times, self.step) };
        for (_, old) in self.waiting.drain(..skip).collect::<Vec<_>>() {
            self.note(&old); // what a skipped picture changed is still to be shown
            let _ = old.Close();
        }
        if self.waiting.is_empty() {
            return Ok(None);
        }
        let (time, frame) = self.waiting.remove(0);
        self.taken = time;
        self.note(&frame);
        let content = frame.ContentSize().map_err(&err)?;
        // A minimised window reports an empty picture; the last one stays.
        if content.Width <= 0 || content.Height <= 0 {
            let _ = frame.Close();
            return Ok(None);
        }
        if (content.Width, content.Height) != (self.pool_size.Width, self.pool_size.Height) {
            let (was, now) = ((self.pool_size.Width, self.pool_size.Height), (content.Width, content.Height));
            self.moved |= area_outdated(self.crop, self.window.is_some(), was, now);
            self.pool
                .Recreate(&self.d3d, DirectXPixelFormat::B8G8R8A8UIntNormalized, BUFFERS, content)
                .map_err(&err)?;
            self.pool_size = content;
            self.waiting.clear(); // pictures of the old buffers
            self.views.clear();
            self.whole = true;
        }
        let frame_tex = frame
            .Surface()
            .and_then(|s| s.cast::<IDirect3DDxgiInterfaceAccess>())
            .and_then(|a| unsafe { a.GetInterface::<ID3D11Texture2D>() })
            .map_err(&err)?;
        let size = self.crop.map_or((content.Width as u32, content.Height as u32), |c| (c.w, c.h));
        let (x, y) = self.crop.map_or((0, 0), |c| (c.x as u32, c.y as u32));
        // The part of the frame inside the content, which may be smaller than the crop. Right after a
        // resize the surface is still the old size until the pool has recreated its buffers.
        let mut surface = D3D11_TEXTURE2D_DESC::default();
        unsafe { frame_tex.GetDesc(&mut surface) };
        let (right, bottom) = (
            (x + size.0).min(content.Width as u32).min(surface.Width),
            (y + size.1).min(content.Height as u32).min(surface.Height),
        );
        let inside = x < right && y < bottom;
        let part = Rect { x: 0, y: 0, w: right.saturating_sub(x), h: bottom.saturating_sub(y) };
        if let Some(srv) = self.view(gpu, &frame_tex, &surface) {
            self.take_dirty((x, y), part);
            if inside {
                self.screen =
                    Screen { tex: frame_tex, srv: Some(srv), size, origin: (x, y), last: (right - 1, bottom - 1) };
                if let Some(old) = self.held.replace(frame) {
                    let _ = old.Close();
                }
            } else {
                let _ = frame.Close();
            }
            return Ok(Some(Change::of(size.0, size.1, &self.dirty)));
        }
        // The surface cannot be sampled: copy it into a texture of our own.
        let held = self.held.take();
        if let Some(old) = &held {
            let _ = old.Close();
        }
        if held.is_some() || self.screen.size != size {
            self.screen = Screen::new(gpu, size, self.cpu)?;
            self.whole = true;
        }
        self.take_dirty((x, y), part);
        let change = Change::of(size.0, size.1, &self.dirty);
        // shortcut: trusts the reported regions for up to REFRESH, a recopy of everything then repairs what
        // a compositor missed; the change stays as reported so quality does not pulse.
        let now = platform::now();
        if now >= self.refresh_at {
            self.dirty.clear();
            self.refresh_at = now + REFRESH;
        }
        if inside {
            // The texture keeps the previous picture, so the changed boxes are enough.
            let all = [part];
            let boxes: &[Rect] = if self.dirty.is_empty() { &all } else { &self.dirty };
            for r in boxes {
                let (left, top) = (x + r.x as u32, y + r.y as u32);
                let src = D3D11_BOX { left, top, front: 0, right: left + r.w, bottom: top + r.h, back: 1 };
                unsafe {
                    gpu.ctx.CopySubresourceRegion(
                        &self.screen.tex,
                        0,
                        r.x as u32,
                        r.y as u32,
                        0,
                        &frame_tex,
                        0,
                        Some(&src),
                    )
                };
            }
        } else {
            self.whole = true; // the texture was not written
            self.dirty.clear();
        }
        let _ = frame.Close();
        Ok(Some(if inside { change } else { Change::WHOLE }))
    }

    /// A view of a pool surface, or `None` where the surface is to be copied: on the CPU path, or when it
    /// cannot be sampled.
    fn view(
        &mut self,
        gpu: &Gpu,
        tex: &ID3D11Texture2D,
        desc: &D3D11_TEXTURE2D_DESC,
    ) -> Option<ID3D11ShaderResourceView> {
        let sampled = desc.BindFlags & D3D11_BIND_SHADER_RESOURCE.0 as u32 != 0;
        if self.cpu
            || !sampled
            || desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM
            || desc.SampleDesc.Count != 1
            || desc.ArraySize != 1
        {
            return None;
        }
        if let Some((_, view)) = self.views.iter().find(|(t, _)| t.as_raw() == tex.as_raw()) {
            return Some(view.clone());
        }
        let mut view = None;
        unsafe { gpu.dev.CreateShaderResourceView(tex, None, Some(&mut view)) }.ok()?;
        let view = view?;
        if self.views.len() >= 2 * BUFFERS as usize {
            self.views.clear();
        }
        self.views.push((tex.clone(), view.clone()));
        Some(view)
    }
}

/// Helper threads that are still closing a capture; the tests check that none pile up.
pub(super) static HELPERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

impl Drop for Capture {
    fn drop(&mut self) {
        if let Some(frame) = self.held.take() {
            let _ = frame.Close();
        }
        for (_, frame) in self.waiting.drain(..) {
            let _ = frame.Close();
        }
        // StopCapture once never answered (ALPC wait inside Close); a bounded wait keeps the recording
        // thread free. The pool closes first (as OBS does; it is in-process) so that a hung session.Close
        // no longer keeps the pool's GPU buffers. shortcut: a hung Close still leaves its helper thread,
        // the session (so the border) and the item behind until exit; upgrade if one is ever seen.
        let (session, pool) = (self.session.clone(), self.pool.clone());
        let (done, closed) = std::sync::mpsc::channel();
        HELPERS.fetch_add(1, Relaxed);
        std::thread::spawn(move || {
            let _ = pool.Close();
            let _ = session.Close();
            HELPERS.fetch_sub(1, Relaxed);
            let _ = done.send(());
        });
        let _ = closed.recv_timeout(std::time::Duration::from_secs(2));
    }
}

/// Which of the pictures that wait, by their capture times (oldest first), to take now: the newest, or the one
/// before it, which leaves the newest for the next frame. `taken` is the time of the picture taken last.
///
/// Two that are a frame apart each get a frame of their own.
///
/// At 30 fps a source at twice the rate needs more. Taking the newest of its two pictures by turns advances one
/// source picture, then three, when the recording looks at about the moment one arrives. So when three wait, the
/// newest stays: two and two, whenever the recording looks. And two that are a frame apart only count when the
/// picture taken before them was as far back, since two of 60 a second arrive that far apart under load.
/// Not at 60 fps, where the source would have to run at 120: a 60 a second one then loses more pictures, and a
/// 144 a second one gets 10 ms older (simulated, docs/dev/research/frame-delivery.md).
fn choose(taken: i64, times: &[i64], step: i64) -> usize {
    let half_rate = step > SECOND / 45;
    let older = match times {
        // Not for a much faster source: the pool has no room for a picture that is kept back.
        [.., first, _, last] if half_rate && last - first >= step * 5 / 8 => true,
        [.., before, last] => last - before >= step * 3 / 4 && (!half_rate || last - taken >= step * 3 / 2),
        _ => false,
    };
    times.len().saturating_sub(1 + usize::from(older))
}

/// Whether an area recording's display changed its size: the area keeps its pixels and may now show something else.
fn area_outdated(area: Option<Rect>, window: bool, was: (i32, i32), now: (i32, i32)) -> bool {
    area.is_some() && !window && was != now
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_that_arrive_in_pairs_each_get_a_frame() {
        let step = 16_666_667;
        assert_eq!(choose(-step, &[0], step), 0);
        assert_eq!(choose(-step, &[0, step], step), 0, "a slot apart: the older now, the newer next");
        assert_eq!(choose(-step, &[0, step, 2 * step], step), 1, "never more than one behind");
        assert_eq!(choose(-step, &[0, 6_900_000], step), 1, "a source faster than the recording: the newest");
        assert_eq!(choose(-step, &[0, step], 2 * step), 1, "60 pictures a second into 30 frames");
        // Two of those can still be nearly a frame apart; the picture taken before them says how fast the source is.
        assert_eq!(choose(-step, &[0, 27_800_000], 2 * step), 1, "a late one, not a slow source");
        assert_eq!(choose(-2 * step, &[0, 2 * step], 2 * step), 0, "30 pictures a second into 30 frames");
        assert_eq!(choose(-step, &[0, 6_900_000, 13_900_000], step), 2, "at 60 fps, 144 a second: the newest");
    }

    /// Looks once per frame, from `phase` on, at a source with a picture every `every` ns that reaches the capture on
    /// a 144 Hz grid, up to 5 ms late. Returns the numbers of the pictures taken and the greatest age of one, in ms.
    fn sample(every: i64, fps: i64, phase: i64) -> (Vec<i64>, i64) {
        let (step, grid) = (SECOND / fps, 6_944_444);
        let arrival = |n: i64| (n * every + n * 7919 % 97 * 5_000_000 / 97 + grid - 1) / grid * grid;
        let (mut waiting, mut taken, mut next, mut age) = (Vec::<(i64, i64)>::new(), 0, 0, 0);
        let mut pictures = Vec::new();
        for frame in 1..600 {
            let now = frame * step + phase + frame * 104_729 % 89 * 2_000_000 / 89;
            while arrival(next) <= now {
                // The pool has four buffers, one of them holding the screen.
                if waiting.len() < 3 {
                    waiting.push((arrival(next), next));
                }
                next += 1;
            }
            if waiting.is_empty() {
                continue;
            }
            let times: Vec<i64> = waiting.iter().map(|w| w.0).collect();
            let skip = choose(taken, &times, step);
            let (time, n) = waiting.drain(..=skip).next_back().expect("one is taken");
            taken = time;
            age = age.max((now - time) / 1_000_000);
            pictures.push(n);
        }
        (pictures, age)
    }

    #[test]
    fn a_60_a_second_source_in_a_30_fps_recording_advances_two_pictures_a_frame_from_any_phase() {
        for phase in 0..67 {
            let (pictures, age) = sample(16_666_667, 30, phase * 500_000);
            let uneven = pictures.windows(2).filter(|p| p[1] - p[0] != 2).count();
            assert!(uneven * 20 < pictures.len(), "phase {phase}: {uneven} of {} steps uneven", pictures.len());
            assert!(age < 50, "phase {phase}: {age} ms old");
        }
    }

    #[test]
    fn a_source_at_or_below_the_recording_rate_keeps_every_picture_from_any_phase() {
        for (every, fps) in [(33_333_333, 30), (40_000_000, 30), (41_666_667, 30), (33_333_333, 60)] {
            for phase in 0..34 {
                let (pictures, _) = sample(every, fps, phase * 500_000);
                let lost = pictures.windows(2).map(|p| p[1] - p[0] - 1).sum::<i64>();
                assert_eq!(lost, 0, "{every} at {fps}, phase {phase}");
            }
        }
    }

    #[test]
    fn only_an_area_on_a_display_that_changed_size_is_outdated() {
        let area = Some(Rect { x: 0, y: 0, w: 640, h: 480 });
        let (before, after) = ((2560, 1440), (1920, 1080));
        assert!(area_outdated(area, false, before, after));
        assert!(!area_outdated(area, false, before, before));
        assert!(!area_outdated(None, false, before, after), "a whole display follows its size");
        assert!(!area_outdated(area, true, before, after), "a window changes size all the time");
    }
}
