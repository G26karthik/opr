//! The Windows video path: Windows.Graphics.Capture, a Direct3D 11 compositor and an H.264 Media
//! Foundation encoder. One pipeline serves every computer; only the device and the encoder differ.

mod capture;
mod compose;
mod device;
mod encode;
#[cfg(test)]
mod tests;

use super::audio::init_com;
use crate::{
    Error, Result,
    frame::{Layer, Rect},
    platform::{Source, VideoRequest},
    video::{FrameHint, PacketSink, VideoPath, output_size},
};
use capture::{Capture, Item};
use compose::Composer;
use device::{Gpu, Output};
use encode::Encoder;
use std::sync::Once;
use windows::Win32::{Foundation::HWND, System::Com::CoIncrementMTAUsage};

/// Opens the best path that works here: GPU and hardware encoder, GPU and software encoder, WARP
/// and software encoder. Each candidate really encodes a test frame, because some drivers only
/// fail then.
pub fn open_video(request: &VideoRequest) -> Result<Box<dyn VideoPath>> {
    init_com();
    // The WinRT factories are cached for the life of the process, but a multithreaded apartment
    // ends with its last thread, which leaves the cache dangling for the next recording's thread.
    static APARTMENT: Once = Once::new();
    APARTMENT.call_once(|| drop(unsafe { CoIncrementMTAUsage() }));
    let (output, item, region) = resolve(&request.source)?;
    let full = item.create()?.Size().map_err(|_| Error::SourceClosed)?;
    let full = (full.Width as u32, full.Height as u32);
    if full.0 == 0 || full.1 == 0 {
        return Err(Error::Unsupported("the window has no picture, it may be minimised".into()));
    }
    let crop = region.map(|r| clamp(r, full)).transpose()?;
    let source = crop.map_or(full, |c| (c.w, c.h));
    let ladder: &[(bool, bool)] =
        if request.software { &[(false, false)] } else { &[(true, true), (true, false), (false, false)] };
    let mut failures = Vec::new();
    for &(gpu_hardware, encoder_hardware) in ladder {
        let size = output_size(source, request.quality, !(gpu_hardware && encoder_hardware));
        let attempt = || -> Result<Pipeline> {
            let gpu = if gpu_hardware { Gpu::on(&output.adapter)? } else { Gpu::warp()? };
            let mut encoder = Encoder::open(&gpu, encoder_hardware, size, request.fps)?;
            encoder.test()?;
            let capture = Capture::open(&gpu, item, crop, request.cursor, request.fps)?;
            let composer = Composer::new(&gpu, size)?;
            Ok(Pipeline {
                name: format!("WGC, {}, {}", gpu.name, encoder.name),
                encoder,
                composer,
                capture,
                gpu,
                size,
                fresh: true,
            })
        };
        match attempt() {
            Ok(pipeline) => return Ok(Box::new(pipeline)),
            Err(e @ (Error::SourceClosed | Error::PermissionDenied(_))) => return Err(e),
            Err(e) => failures.push(e.to_string()),
        }
    }
    Err(Error::platform("Opening the video path", failures.join("; ")))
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
    let (right, bottom) =
        ((region.x + region.w as i32).min(full.0 as i32), (region.y + region.h as i32).min(full.1 as i32));
    let (x, y) = (region.x.max(0), region.y.max(0));
    if x >= right || y >= bottom {
        return Err(Error::Unsupported("the region lies outside the display".into()));
    }
    Ok(Rect { x, y, w: (right - x) as u32, h: (bottom - y) as u32 })
}

struct Pipeline {
    // Dropped in this order: the encoder before the device it uses.
    encoder: Encoder,
    composer: Composer,
    capture: Capture,
    gpu: Gpu,
    size: (u32, u32),
    /// The screen changed since the last frame was drawn.
    fresh: bool,
    name: String,
}

impl VideoPath for Pipeline {
    fn update(&mut self) -> Result<bool> {
        let new = self.capture.update(&self.gpu)?;
        self.fresh |= new;
        Ok(new)
    }

    fn encode(&mut self, layers: &[Layer], pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        let target = self.encoder.acquire(&mut *sink)?;
        self.composer.render(&self.capture.screen, self.fresh, layers, target)?;
        self.fresh = false;
        self.encoder.submit(pts, hint, sink)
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
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        // Views and textures are released when the context lets go of them.
        unsafe { self.gpu.ctx.ClearState() };
        unsafe { self.gpu.ctx.Flush() };
    }
}
