//! The Windows video path: Windows.Graphics.Capture, a Direct3D 11 compositor and an H.264 Media
//! Foundation encoder. One pipeline serves every computer; only the device and the encoder differ.

mod capture;
mod compose;
mod cpu;
mod decode;
mod device;
mod encode;
#[cfg(test)]
mod offline;
mod routes;
#[cfg(test)]
mod tests;
mod thumb;

use super::init_com;
use crate::{
    Error, Result,
    frame::{Layer, Nv12, Rect},
    platform::{Source, VideoRequest, nvenc::Nvenc},
    soft::{SoftwarePath, camera_rect},
    video::{Change, FrameHint, Nv12Encoder, PacketSink, VideoCodec, VideoPath, output_size, seen_scale},
};
pub use decode::{Frames, Sound};

use capture::{Capture, Item};
use compose::{Composer, Target};
use device::{Gpu, Output};
use encode::Encoder;
use routes::{Adapter, Api, FAILURES, Route};
use std::{
    sync::{Arc, Mutex, OnceLock, PoisonError},
    thread,
    time::{Duration, Instant},
};
use windows::{
    Graphics::Capture::GraphicsCaptureItem,
    Win32::{
        Foundation::HWND,
        Graphics::{Direct3D11::*, Dxgi::Common::*, Dxgi::IDXGIAdapter1},
    },
};

/// Opens the best path that works here: the display adapter's hardware encoder, else another adapter's, else
/// the CPU path. The hardware paths really encode a test frame, because some drivers only fail then.
pub fn open_video(request: &VideoRequest) -> Result<Box<dyn VideoPath>> {
    init_com();
    let (output, target, region) = resolve(&request.source)?;
    // Making the capture item and the device take 100 ms each and do not need one another.
    let (item, warm) = both(|| target.create(), || (!request.software).then(|| Gpu::shared(&output.adapter)));
    let item = item?;
    let full = item.Size().map_err(|_| Error::SourceClosed)?;
    let full = (full.Width as u32, full.Height as u32);
    if full.0 == 0 || full.1 == 0 {
        return Err(Error::Unsupported("the window has no picture, it may be minimised".into()));
    }
    let crop = region.map(|r| clamp(r, full)).transpose()?;
    let source = crop.map_or(full, |c| (c.w, c.h));
    // Only a picture at the screen's own pixels is seen at half its size on a 200 % display.
    let scale = |size| seen_scale(source, size, super::sources::monitor_scale(output.monitor));
    let mut why = String::new();
    if !request.software {
        let (found, passed) = hardware(&output.adapter, &FAILURES, |route, compose, chip| {
            // The encoder reads the composed textures where it is on the same device, else a copy in memory.
            let direct = route.api == Api::MediaFoundation && luid(compose)? == luid(chip)?;
            let codec = if direct { request.codec } else { VideoCodec::H264 };
            let size = output_size(source, request.quality, request.resolution, false, codec);
            let capture = (target, item.clone(), crop);
            open_gpu((route, compose, (!direct).then_some(chip)), capture, size, request, scale(size))
        })?;
        why = passed;
        if let Some(mut pipeline) = found {
            if !why.is_empty() {
                pipeline.name = format!("{} (not the first choice: {why})", pipeline.name);
            }
            return Ok(Box::new(pipeline));
        }
    }
    drop(warm);
    let size = output_size(source, request.quality, request.resolution, true, VideoCodec::H264);
    let (capture, encoder) = both(
        || cpu::WgcCpu::open(target, item, crop, request.cursor, request.fps),
        || {
            let fps = request.fps;
            cpu::Threaded::open(move || cpu::SoftMft::open(size, fps))
        },
    );
    // Nothing is left: the next opening tries every encoder again.
    let failed = |e: Error| {
        FAILURES.lock().unwrap_or_else(PoisonError::into_inner).clear();
        if why.is_empty() { e } else { Error::platform("Opening the video path", format!("{why}; {e}")) }
    };
    let capture = capture.map_err(failed)?;
    let encoder = encoder.map_err(failed)?;
    let path = SoftwarePath::new(capture, encoder, size.0, size.1).viewed_at(scale(size));
    Ok(Box::new(if why.is_empty() { path } else { path.because(why) }))
}

const ADAPTER: &str = "Reading the graphics adapter";

fn luid(adapter: &IDXGIAdapter1) -> Result<u64> {
    Ok(device::id(unsafe { adapter.GetDesc1() }.map_err(device::fail(ADAPTER))?.AdapterLuid))
}

/// Runs `open` for each hardware way to encode what `display` shows, best first, until one works. It gets the
/// route, the adapter to compose on and the encoder's adapter. Also says why the ones before were passed over.
fn hardware<T>(
    display: &IDXGIAdapter1,
    failures: &Mutex<routes::Failures>,
    mut open: impl FnMut(Route, &IDXGIAdapter1, &IDXGIAdapter1) -> Result<T>,
) -> Result<(Option<T>, String)> {
    let (adapters, handles): (Vec<Adapter>, Vec<IDXGIAdapter1>) = device::adapters()?.into_iter().unzip();
    let shows = luid(display)?;
    // Windows' software adapter composes too slowly: then the encoder's own adapter does.
    let software = adapters.iter().any(|a| a.luid == shows && a.software);
    let routes = routes::routes(&adapters, shows);
    if routes.is_empty() {
        return Ok((None, "no graphics chip here can encode".into()));
    }
    routes::first(&routes, &adapters, failures, Instant::now(), |route| {
        let at = adapters.iter().position(|a| a.luid == route.luid).expect("a route names a listed adapter");
        let chip = &handles[at];
        open(route, if software { chip } else { display }, chip)
    })
}

/// A hardware encoder on `chip` that is fed pictures from memory.
fn memory_encoder(route: Route, chip: &IDXGIAdapter1, size: (u32, u32), fps: u32) -> Result<Box<dyn Nv12Encoder>> {
    Ok(match route.api {
        Api::MediaFoundation => Box::new(HardwareMft::open_on(Gpu::shared(chip)?, size, fps)?),
        Api::Nvenc => Box::new(Nvenc::new(size.0, size.1, fps)?),
    })
}

/// An encoder for the camera's own file: the hardware one the screen uses when it works here, else the CPU
/// one, which then says why in its name.
pub fn camera_encoder(size: (u32, u32), fps: u32) -> Result<Box<dyn Nv12Encoder>> {
    init_com();
    choose(|| hardware_camera(size, fps), || Ok(Box::new(cpu::SoftMft::open(size, fps)?)))
}

fn hardware_camera(size: (u32, u32), fps: u32) -> Result<Box<dyn Nv12Encoder>> {
    let output = device::outputs()?.into_iter().next().ok_or_else(|| Error::Unsupported("no display".into()))?;
    // It heeds what the screen's encoders failed at, and adds nothing: a camera's odd size is not their fault.
    let failures = Mutex::new(FAILURES.lock().unwrap_or_else(PoisonError::into_inner).clone());
    let (found, why) = hardware(&output.adapter, &failures, |route, _, chip| memory_encoder(route, chip, size, fps))?;
    match found {
        Some(inner) if why.is_empty() => Ok(inner),
        Some(inner) => Ok(Box::new(Because { inner, why })),
        None => Err(Error::Unsupported(why)),
    }
}

/// The CPU encoder alone, for work that a failed hardware encoder starts again.
pub fn software_encoder(size: (u32, u32), fps: u32) -> Result<Box<dyn Nv12Encoder>> {
    init_com();
    Ok(Box::new(cpu::SoftMft::open(size, fps)?))
}

fn choose(
    hardware: impl FnOnce() -> Result<Box<dyn Nv12Encoder>>,
    software: impl FnOnce() -> Result<Box<dyn Nv12Encoder>>,
) -> Result<Box<dyn Nv12Encoder>> {
    let why = match hardware() {
        Ok(encoder) => return Ok(encoder),
        Err(why) => why,
    };
    match software() {
        Ok(inner) => Ok(Box::new(Because { inner, why: why.to_string() })),
        Err(e) => Err(Error::platform("Opening the camera encoder", format!("{why}; {e}"))),
    }
}

/// An encoder that tells why the hardware one was not used.
struct Because {
    inner: Box<dyn Nv12Encoder>,
    why: String,
}

impl Nv12Encoder for Because {
    fn encode(&mut self, frame: &Nv12, pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        self.inner.encode(frame, pts, hint, sink)
    }
    fn collect(&mut self, sink: PacketSink) -> Result<()> {
        self.inner.collect(sink)
    }
    fn finish(&mut self, sink: PacketSink) -> Result<()> {
        self.inner.finish(sink)
    }
    fn scene(&mut self, change: Option<Change>, camera: Option<Rect>) {
        self.inner.scene(change, camera);
    }
    fn name(&self) -> String {
        format!("{} (the hardware encoder failed: {})", self.inner.name(), self.why)
    }
}

const UPLOAD: &str = "Uploading a camera picture";

/// The hardware H.264 encoder of an adapter, fed pictures from memory. It is the screen's own `Encoder`,
/// which takes Direct3D textures, so each picture is copied into the texture it hands out.
struct HardwareMft {
    // The encoder goes first: it must be dropped before the device it was made on.
    encoder: Encoder,
    /// Each picture is written here, then copied into the encoder's texture.
    staging: ID3D11Texture2D,
    size: (u32, u32),
    gpu: Arc<Gpu>,
}

impl HardwareMft {
    /// The one of the first display's adapter, as most computers use it.
    #[cfg(test)]
    fn open(size: (u32, u32), fps: u32) -> Result<Self> {
        let output = device::outputs()?.into_iter().next().ok_or_else(|| Error::Unsupported("no display".into()))?;
        Self::open_on(Gpu::shared(&output.adapter)?, size, fps)
    }

    fn open_on(gpu: Arc<Gpu>, size: (u32, u32), fps: u32) -> Result<Self> {
        let mut encoder = Encoder::open(Some(&gpu), VideoCodec::H264, size, fps, false)?;
        encoder.test()?;
        // Not `UpdateSubresource`: for an NV12 texture the AMD driver keeps the memory of every upload, about
        // 90 MB after a few seconds at 720p, and much of it after the recording ended (docs/research/memory-camera-audio.md).
        let staging = staging(&gpu, size, D3D11_CPU_ACCESS_WRITE)?;
        Ok(Self { encoder, staging, size, gpu })
    }
}

impl Nv12Encoder for HardwareMft {
    fn encode(&mut self, frame: &Nv12, pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        let texture = self.encoder.acquire(&mut *sink)?.tex.clone();
        if (frame.w, frame.h) != self.size {
            return Err(Error::platform(UPLOAD, "the camera picture changed its size"));
        }
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe { self.gpu.ctx.Map(&self.staging, 0, D3D11_MAP_WRITE, 0, Some(&mut map)) }
            .map_err(device::fail(UPLOAD))?;
        // The rows of both planes follow one another, in the frame and in the texture.
        for (y, row) in frame.data.chunks_exact(frame.w as usize).enumerate() {
            // SAFETY: the texture has the frame's size, so it has this row and the row is as long.
            let to = unsafe { map.pData.cast::<u8>().add(y * map.RowPitch as usize) };
            unsafe { std::ptr::copy_nonoverlapping(row.as_ptr(), to, row.len()) };
        }
        unsafe { self.gpu.ctx.Unmap(&self.staging, 0) };
        unsafe { self.gpu.ctx.CopyResource(&texture, &self.staging) };
        self.encoder.submit(pts, hint, sink)
    }
    fn collect(&mut self, sink: PacketSink) -> Result<()> {
        self.encoder.collect(sink)
    }
    fn finish(&mut self, sink: PacketSink) -> Result<()> {
        self.encoder.finish(sink)
    }
    fn name(&self) -> String {
        format!("{}, {}", self.gpu.name, self.encoder.name)
    }
}

/// Whether the adapter of the first display has a hardware AV1 encoder. Asked once: it takes a Direct3D
/// device. shortcut: a display on another adapter finds out when it opens, and then records H.264 on that
/// adapter; upgrade when a computer with two adapters needs better.
pub fn av1_available() -> bool {
    static FOUND: OnceLock<bool> = OnceLock::new();
    *FOUND.get_or_init(|| {
        init_com();
        let gpu = device::outputs().ok().and_then(|o| o.into_iter().next()).and_then(|o| Gpu::on(&o.adapter).ok());
        gpu.is_some_and(|gpu| encode::has_av1(&gpu))
    })
}

/// Runs two independent steps of opening at once.
fn both<A, B>(a: impl FnOnce() -> A, b: impl FnOnce() -> B) -> (A, B) {
    /// SAFETY: every thread belongs to the multithreaded apartment, where these objects are
    /// free-threaded, and Direct3D guards its device. The steps use them one call at a time.
    struct Agile<T>(T);
    unsafe impl<T> Send for Agile<T> {}
    thread::scope(|scope| {
        let step = Agile(a);
        let a = scope.spawn(move || {
            let step = step;
            Agile((step.0)())
        });
        let b = b();
        (a.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)).0, b)
    })
}

/// The GPU path: composed on `compose`, encoded by `route`, which is on `chip` when that is another device.
fn open_gpu(
    (route, compose, chip): (Route, &IDXGIAdapter1, Option<&IDXGIAdapter1>),
    (target, item, crop): (Item, GraphicsCaptureItem, Option<Rect>),
    size: (u32, u32),
    request: &VideoRequest,
    scale: f32,
) -> Result<Pipeline> {
    let gpu = Gpu::shared(compose)?;
    // The encoder needs the longest; the capture and the compositor open meanwhile.
    let (encoder, rest) = both(
        || -> Result<_> {
            let Some(chip) = chip else {
                let open = |codec| -> Result<_> {
                    let mut encoder = Encoder::open(Some(&gpu), codec, size, request.fps, false)?;
                    encoder.test()?;
                    Ok(encoder)
                };
                // An AV1 encoder that does not start leaves H.264 on the same chip, not the CPU path.
                // shortcut: at the AV1 size, so above 4096 pixels H.264 fails too and the CPU path records at
                // 4096; reopen the GPU path at the H.264 size if a chip that lists AV1 refuses large pictures.
                let encoder = open(request.codec)
                    .or_else(|e| if request.codec == VideoCodec::H264 { Err(e) } else { open(VideoCodec::H264) })?;
                return Ok(Feed::Textures(Box::new(encoder)));
            };
            let fps = request.fps;
            // NVENC returns a picture only when it is done, so it gets a thread; the other overlaps by itself.
            // shortcut: an NVENC call that hangs is not noticed, unlike Media Foundation's stall after 10 s; upgrade
            // with a time limit on that thread if one is ever seen.
            let encoder = match route.api {
                Api::Nvenc => Box::new(cpu::Threaded::open(move || Nvenc::new(size.0, size.1, fps))?),
                Api::MediaFoundation => memory_encoder(route, chip, size, fps)?,
            };
            Ok(Feed::Memory(Readback::new(&gpu, size, encoder)?))
        },
        || -> Result<_> {
            let capture = Capture::open(&gpu, target, item, crop, request.cursor, request.fps, false)?;
            Ok((capture, Composer::new(&gpu, size)?))
        },
    );
    let (encoder, (capture, composer)) = (encoder?, rest?);
    let (name, scale) = match &encoder {
        // Measured with H.264 only.
        Feed::Textures(e) => (e.name.clone(), if e.format == VideoCodec::H264 { scale } else { 1.0 }),
        Feed::Memory(read) => (read.encoder.name(), scale),
    };
    Ok(Pipeline {
        name: format!("WGC, {}, {name}", gpu.name),
        scale,
        encoder,
        composer,
        capture,
        gpu,
        size,
        fresh: true,
        change: None,
        route,
        opened: Instant::now(),
        failed: false,
    })
}

/// Where the composed pictures go.
enum Feed {
    /// The encoder reads the textures they are drawn into.
    Textures(Box<Encoder>),
    /// The encoder is on another adapter, or takes memory.
    Memory(Readback),
}

/// Reads each composed picture back once, for an encoder that takes it from memory.
struct Readback {
    encoder: Box<dyn Nv12Encoder>,
    /// Drawn into, then copied to `staging`, which the processor reads.
    target: Target,
    staging: ID3D11Texture2D,
    picture: Nv12,
}

const READBACK: &str = "Reading the picture for the other graphics chip";

/// An NV12 texture in memory the processor shares with the device, to read pictures from or to write them to.
fn staging(gpu: &Gpu, (w, h): (u32, u32), access: D3D11_CPU_ACCESS_FLAG) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_NV12,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_STAGING,
        CPUAccessFlags: access.0 as u32,
        ..Default::default()
    };
    let mut texture = None;
    unsafe { gpu.dev.CreateTexture2D(&desc, None, Some(&mut texture)) }.map_err(device::fail(UPLOAD))?;
    Ok(texture.expect("set on success"))
}

impl Readback {
    fn new(gpu: &Gpu, size: (u32, u32), encoder: Box<dyn Nv12Encoder>) -> Result<Self> {
        let target = Target::new(&gpu.dev, size, None)?;
        let staging = staging(gpu, size, D3D11_CPU_ACCESS_READ)?;
        Ok(Self { encoder, target, staging, picture: Nv12::new(size.0, size.1) })
    }

    /// Copies what was drawn into `target` to `picture`; waits for the drawing to be done.
    fn read(&mut self, gpu: &Gpu) -> Result<()> {
        unsafe { gpu.ctx.CopyResource(&self.staging, &self.target.tex) };
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe { gpu.ctx.Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut map)) }.map_err(device::fail(READBACK))?;
        // The rows of both planes follow one another, in the frame and in the texture.
        for (y, row) in self.picture.data.chunks_exact_mut(self.picture.w as usize).enumerate() {
            // SAFETY: the texture has the picture's size, so it has this row and the row is as long.
            let from = unsafe { map.pData.cast::<u8>().add(y * map.RowPitch as usize) };
            unsafe { std::ptr::copy_nonoverlapping(from, row.as_mut_ptr(), row.len()) };
        }
        unsafe { gpu.ctx.Unmap(&self.staging, 0) };
        Ok(())
    }
}

/// The monitor or window to capture, the adapter that drives it, and the requested region.
fn resolve(source: &Source) -> Result<(Output, Item, Option<Rect>)> {
    Ok(match source {
        Source::Display(id) | Source::Region(id, _) => {
            let output = device::display(id)?;
            let item = Item::Monitor(output.monitor);
            (output, item, if let Source::Region(_, r) = source { Some(*r) } else { None })
        }
        Source::Window(id) => {
            let window = HWND(*id as *mut _);
            (device::display_of(window)?, Item::Window(window), None)
        }
    })
}

/// The part of the region that lies inside a display of size `full`.
fn clamp(region: Rect, full: (u32, u32)) -> Result<Rect> {
    let screen = Rect { x: 0, y: 0, w: full.0, h: full.1 };
    region.intersect(screen).ok_or_else(|| Error::Unsupported("the region lies outside the display".into()))
}

struct Pipeline {
    // Dropped in this order: the encoder before the device it uses.
    encoder: Feed,
    composer: Composer,
    capture: Capture,
    gpu: Arc<Gpu>,
    size: (u32, u32),
    /// The display's scale, for the quality.
    scale: f32,
    /// The screen changed since the last frame was drawn.
    fresh: bool,
    /// What the screen changed since the last frame was encoded, for the long-term references.
    change: Option<Change>,
    name: String,
    route: Route,
    opened: Instant,
    /// The failure has been noted.
    failed: bool,
}

impl Pipeline {
    /// Notes the first failure of this path, so that the next opening knows which encoder it was.
    fn watch<T>(&mut self, result: Result<T>) -> Result<T> {
        // A closed window and a changed video format are no fault of the chip.
        if let Err(e) = &result
            && !self.failed
            && !matches!(e, Error::SourceClosed | Error::PermissionDenied(_) | Error::StreamChanged)
        {
            self.failed = true;
            let mut failures = FAILURES.lock().unwrap_or_else(PoisonError::into_inner);
            failures.note(self.route, self.opened.elapsed(), Instant::now());
        }
        result
    }

    fn draw(&mut self, layers: &[Layer], pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        let (camera, fresh) = (camera_rect(layers), std::mem::replace(&mut self.fresh, false));
        match &mut self.encoder {
            Feed::Textures(encoder) => {
                encoder.camera(camera);
                let target = encoder.acquire(&mut *sink)?;
                self.composer.render(&self.capture.screen, fresh, layers, target)?;
                encoder.retain(&self.gpu, &self.capture.screen, self.change.take(), hint.key);
                encoder.submit(pts, hint, sink)
            }
            Feed::Memory(read) => {
                self.composer.render(&self.capture.screen, fresh, layers, &read.target)?;
                read.read(&self.gpu)?;
                read.encoder.scene(self.change.take(), camera);
                read.encoder.encode(&read.picture, pts, hint, sink)
            }
        }
    }
}

impl VideoPath for Pipeline {
    fn codec(&self) -> VideoCodec {
        match &self.encoder {
            Feed::Textures(encoder) => encoder.format,
            Feed::Memory(_) => VideoCodec::H264,
        }
    }

    fn update(&mut self) -> Result<Option<Change>> {
        let change = self.capture.update(&self.gpu);
        let change = self.watch(change)?;
        self.fresh |= change.is_some();
        self.change = crate::video::merge(self.change, change);
        Ok(change)
    }

    fn wait(&mut self, _: Duration, still: Duration) {
        self.capture.wait(still);
    }

    fn encode(&mut self, layers: &[Layer], pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        let drawn = self.draw(layers, pts, hint, sink);
        self.watch(drawn)
    }

    fn collect(&mut self, sink: PacketSink) -> Result<()> {
        let collected = match &mut self.encoder {
            Feed::Textures(encoder) => encoder.collect(sink),
            Feed::Memory(read) => read.encoder.collect(sink),
        };
        self.watch(collected)
    }

    fn finish(&mut self, sink: PacketSink) -> Result<()> {
        let finished = match &mut self.encoder {
            Feed::Textures(encoder) => encoder.finish(sink),
            Feed::Memory(read) => read.encoder.finish(sink),
        };
        self.watch(finished)
    }

    fn size(&self) -> (u32, u32) {
        self.size
    }

    fn name(&self) -> String {
        self.name.clone()
    }

    fn display_scale(&self) -> f32 {
        self.scale
    }

    fn warning(&self) -> Option<&'static str> {
        self.capture.warning()
    }

    fn set_view(&mut self, view: crate::zoom::View) -> bool {
        self.composer.set_view(view);
        true
    }
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        // Views and textures are released when the context lets go of them.
        unsafe { self.gpu.ctx.ClearState() };
        unsafe { self.gpu.ctx.Flush() };
    }
}
