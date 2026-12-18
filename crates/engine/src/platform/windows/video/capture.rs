//! Windows.Graphics.Capture of a monitor or a window. The newest picture is the pool surface of the
//! newest frame, read in place, or where that cannot be sampled a copy in an own texture.

use super::{
    compose::texture,
    device::{Gpu, fail},
};
use crate::{Error, Result, frame::Rect};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering::Relaxed},
};
use windows::{
    Foundation::{Metadata::ApiInformation, TimeSpan, TypedEventHandler},
    Graphics::{
        Capture::{Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession},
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

/// Frames the pool holds. More than the callers need, so that a late tick still finds the newest, and one
/// more than that for the frame that is kept while the screen is read in place.
const BUFFERS: i32 = 4;

#[derive(Clone, Copy)]
pub(super) enum Item {
    Monitor(HMONITOR),
    Window(HWND),
}

impl Item {
    pub fn create(&self) -> Result<GraphicsCaptureItem> {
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
    /// Pool size, which follows the content of a window that is resized.
    pool_size: SizeInt32,
    /// The part of the frame to keep; `None` is all of it.
    crop: Option<Rect>,
    /// The screen is read on the CPU.
    cpu: bool,
    /// The frame whose surface is the screen, kept (open) until a newer one replaces it: a static screen
    /// sends no new frames, and the recorder still encodes from this one.
    held: Option<Direct3D11CaptureFrame>,
    /// Views of the pool surfaces, which the pool reuses.
    views: Vec<(ID3D11Texture2D, ID3D11ShaderResourceView)>,
    pub screen: Screen,
}

fn has(property: &str) -> bool {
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
        if has("MinUpdateInterval") {
            // The default delivers every third refresh of a 144 Hz panel: 48 pictures per second.
            // A tenth of a frame, not 80%: at 80% WGC skipped ~41 of 446 frames on fast motion
            // (live bench 2026-12-17), at 10% none.
            let interval = 100 * 10_000 / i64::from(fps.max(1));
            session.SetMinUpdateInterval(TimeSpan { Duration: interval }).map_err(&err)?;
        }
        let closed = Arc::new(AtomicBool::new(false));
        let flag = closed.clone();
        item.Closed(&TypedEventHandler::new(move |_, _| {
            flag.store(true, Relaxed);
            Ok(())
        }))
        .map_err(&err)?;
        session.StartCapture().map_err(&err)?;
        let size = crop.map_or((pool_size.Width as u32, pool_size.Height as u32), |c| (c.w, c.h));
        let window = if let Item::Window(w) = source { Some(w) } else { None };
        Ok(Self {
            _item: item,
            window,
            pool,
            session,
            d3d,
            closed,
            pool_size,
            crop,
            cpu,
            held: None,
            views: Vec::new(),
            screen: Screen::new(gpu, size, cpu)?,
        })
    }

    /// Takes the newest frame, if any, as the screen. `SourceClosed` ends the recording.
    pub fn update(&mut self, gpu: &Gpu) -> Result<bool> {
        let err = fail("Capturing the screen");
        // A destroyed window raised no Closed event within seconds on Windows 11 (build 26300).
        let gone = self.window.is_some_and(|w| !unsafe { IsWindow(Some(w)) }.as_bool());
        if gone || self.closed.load(Relaxed) {
            return Err(Error::SourceClosed);
        }
        let mut newest = None;
        while let Ok(frame) = self.pool.TryGetNextFrame() {
            if let Some(old) = newest.replace(frame) {
                let _ = old.Close();
            }
        }
        let Some(frame) = newest else { return Ok(false) };
        let content = frame.ContentSize().map_err(&err)?;
        // A minimised window reports an empty picture; the last one stays.
        if content.Width <= 0 || content.Height <= 0 {
            let _ = frame.Close();
            return Ok(false);
        }
        if (content.Width, content.Height) != (self.pool_size.Width, self.pool_size.Height) {
            self.pool
                .Recreate(&self.d3d, DirectXPixelFormat::B8G8R8A8UIntNormalized, BUFFERS, content)
                .map_err(&err)?;
            self.pool_size = content;
            self.views.clear();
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
        if let Some(srv) = self.view(gpu, &frame_tex, &surface) {
            if inside {
                self.screen =
                    Screen { tex: frame_tex, srv: Some(srv), size, origin: (x, y), last: (right - 1, bottom - 1) };
                if let Some(old) = self.held.replace(frame) {
                    let _ = old.Close();
                }
            } else {
                let _ = frame.Close();
            }
            return Ok(true);
        }
        // The surface cannot be sampled: copy it into a texture of our own.
        let held = self.held.take();
        if let Some(old) = &held {
            let _ = old.Close();
        }
        if held.is_some() || self.screen.size != size {
            self.screen = Screen::new(gpu, size, self.cpu)?;
        }
        if inside {
            let part = D3D11_BOX { left: x, top: y, front: 0, right, bottom, back: 1 };
            unsafe { gpu.ctx.CopySubresourceRegion(&self.screen.tex, 0, 0, 0, 0, &frame_tex, 0, Some(&part)) };
        }
        let _ = frame.Close();
        Ok(true)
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

impl Drop for Capture {
    fn drop(&mut self) {
        if let Some(frame) = self.held.take() {
            let _ = frame.Close();
        }
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}
