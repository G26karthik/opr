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
#[cfg(test)]
mod tests;
mod thumb;

use super::init_com;
use crate::{
    Error, Result,
    frame::{Layer, Nv12, Rect},
    platform::{Source, VideoRequest},
    soft::{SoftwarePath, camera_rect},
    video::{Change, FrameHint, Nv12Encoder, PacketSink, VideoCodec, VideoPath, output_size, seen_scale},
};
pub use decode::{Frames, Sound};

use capture::{Capture, Item};
use compose::Composer;
use device::{Gpu, Output};
use encode::Encoder;
use std::{
    sync::{Arc, OnceLock},
    thread,
    time::Duration,
};
use windows::{
    Graphics::Capture::GraphicsCaptureItem,
    Win32::{
        Foundation::HWND,
        Graphics::{Direct3D11::*, Dxgi::Common::*},
    },
};

/// Opens the best path that works here: the GPU with its hardware encoder, else the CPU path. The
/// GPU path really encodes a test frame, because some drivers only fail then.
pub fn open_video(request: &VideoRequest) -> Result<Box<dyn VideoPath>> {
    init_com();
    let (output, target, region) = resolve(&request.source)?;
    // Making the capture item and the device take 100 ms each and do not need one another.
    let (item, gpu) = both(|| target.create(), || (!request.software).then(|| Gpu::shared(&output.adapter)));
    let item = item?;
    let full = item.Size().map_err(|_| Error::SourceClosed)?;
    let full = (full.Width as u32, full.Height as u32);
    if full.0 == 0 || full.1 == 0 {
        return Err(Error::Unsupported("the window has no picture, it may be minimised".into()));
    }
    let crop = region.map(|r| clamp(r, full)).transpose()?;
    let source = crop.map_or(full, |c| (c.w, c.h));
    let mut failure = None;
    if let Some(gpu) = gpu {
        let size = output_size(source, request.quality, request.resolution, false, request.codec);
        // Only a picture at the screen's own pixels is seen at half its size on a 200 % display.
        let scale = seen_scale(source, size, super::sources::monitor_scale(output.monitor));
        match gpu.and_then(|gpu| open_gpu(gpu, (target, item.clone()), crop, size, request, scale)) {
            Ok(pipeline) => return Ok(Box::new(pipeline)),
            Err(e @ (Error::SourceClosed | Error::PermissionDenied(_))) => return Err(e),
            Err(e) => failure = Some(e),
        }
    }
    let size = output_size(source, request.quality, request.resolution, true, VideoCodec::H264);
    let (capture, encoder) = both(
        || cpu::WgcCpu::open(target, item, crop, request.cursor, request.fps),
        || {
            let fps = request.fps;
            cpu::Threaded::open(move || cpu::SoftMft::open(size, fps))
        },
    );
    let capture = capture?;
    let encoder = encoder.map_err(|e| match &failure {
        Some(gpu) => Error::platform("Opening the video path", format!("{gpu}; {e}")),
        None => e,
    })?;
    let scale = seen_scale(source, size, super::sources::monitor_scale(output.monitor));
    let path = SoftwarePath::new(capture, encoder, size.0, size.1).viewed_at(scale);
    Ok(Box::new(match failure {
        Some(gpu) => path.because(gpu.to_string()),
        None => path,
    }))
}

/// An encoder for the camera's own file: the hardware one the screen uses when it works here, else the CPU
/// one, which then says why in its name.
pub fn camera_encoder(size: (u32, u32), fps: u32) -> Result<Box<dyn Nv12Encoder>> {
    init_com();
    choose(|| Ok(Box::new(HardwareMft::open(size, fps)?)), || Ok(Box::new(cpu::SoftMft::open(size, fps)?)))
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

/// The hardware H.264 encoder of the first display's adapter, fed pictures from memory. It is the screen's
/// own `Encoder`, which takes Direct3D textures, so each picture is copied into the texture it hands out.
struct HardwareMft {
    // The encoder goes first: it must be dropped before the device it was made on.
    encoder: Encoder,
    /// Each picture is written here, then copied into the encoder's texture.
    staging: ID3D11Texture2D,
    size: (u32, u32),
    gpu: Arc<Gpu>,
}

impl HardwareMft {
    fn open(size: (u32, u32), fps: u32) -> Result<Self> {
        let output = device::outputs()?.into_iter().next().ok_or_else(|| Error::Unsupported("no display".into()))?;
        let gpu = Gpu::shared(&output.adapter)?;
        let mut encoder = Encoder::open(Some(&gpu), VideoCodec::H264, size, fps, false)?;
        encoder.test()?;
        // Not `UpdateSubresource`: for an NV12 texture the AMD driver keeps the memory of every upload, about
        // 90 MB after a few seconds at 720p, and much of it after the recording ended (docs/research/memory-camera-audio.md).
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            ..Default::default()
        };
        let mut staging = None;
        unsafe { gpu.dev.CreateTexture2D(&desc, None, Some(&mut staging)) }.map_err(device::fail(UPLOAD))?;
        Ok(Self { encoder, staging: staging.expect("set on success"), size, gpu })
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

fn open_gpu(
    gpu: Arc<Gpu>,
    (target, item): (Item, GraphicsCaptureItem),
    crop: Option<Rect>,
    size: (u32, u32),
    request: &VideoRequest,
    scale: f32,
) -> Result<Pipeline> {
    // The encoder needs the longest; the capture and the compositor open meanwhile.
    let (encoder, rest) = both(
        || -> Result<_> {
            let open = |codec| -> Result<_> {
                let mut encoder = Encoder::open(Some(&gpu), codec, size, request.fps, false)?;
                encoder.test()?;
                Ok(encoder)
            };
            // An AV1 encoder that does not start leaves H.264 on the same chip, not the CPU path.
            // shortcut: at the AV1 size, so above 4096 pixels H.264 fails too and the CPU path records at
            // 4096; reopen the GPU path at the H.264 size if a chip that lists AV1 refuses large pictures.
            open(request.codec)
                .or_else(|e| if request.codec == VideoCodec::H264 { Err(e) } else { open(VideoCodec::H264) })
        },
        || -> Result<_> {
            let capture = Capture::open(&gpu, target, item, crop, request.cursor, request.fps, false)?;
            Ok((capture, Composer::new(&gpu, size)?))
        },
    );
    let (encoder, (capture, composer)) = (encoder?, rest?);
    Ok(Pipeline {
        name: format!("WGC, {}, {}", gpu.name, encoder.name),
        // Measured with H.264 only.
        scale: if encoder.format == VideoCodec::H264 { scale } else { 1.0 },
        encoder,
        composer,
        capture,
        gpu,
        size,
        fresh: true,
        change: None,
    })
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
    encoder: Encoder,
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
}

impl VideoPath for Pipeline {
    fn codec(&self) -> VideoCodec {
        self.encoder.format
    }

    fn update(&mut self) -> Result<Option<Change>> {
        let change = self.capture.update(&self.gpu)?;
        self.fresh |= change.is_some();
        self.change = crate::video::merge(self.change, change);
        Ok(change)
    }

    fn wait(&mut self, _: Duration, still: Duration) {
        self.capture.wait(still);
    }

    fn encode(&mut self, layers: &[Layer], pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        self.encoder.camera(camera_rect(layers));
        let target = self.encoder.acquire(&mut *sink)?;
        self.composer.render(&self.capture.screen, self.fresh, layers, target)?;
        self.fresh = false;
        self.encoder.retain(&self.gpu, &self.capture.screen, self.change.take(), hint.key);
        self.encoder.submit(pts, hint, sink)
    }

    fn collect(&mut self, sink: PacketSink) -> Result<()> {
        self.encoder.collect(sink)
    }

    fn finish(&mut self, sink: PacketSink) -> Result<()> {
        self.encoder.finish(sink)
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
