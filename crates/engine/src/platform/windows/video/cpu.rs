//! The CPU path: the screen is read into system memory, where `SoftwarePath` composes it and the
//! Microsoft software encoder takes it. It needs no GPU; WARP only gives Windows.Graphics.Capture a device.

use super::{
    capture::{Capture, Item},
    device::{Gpu, fail},
    encode::Encoder,
};
use crate::{
    Result,
    frame::{FrameView, Nv12, PixelFormat, Rect},
    video::{CpuCapture, FrameHint, Nv12Encoder, PacketSink},
};
use windows::{
    Graphics::Capture::GraphicsCaptureItem,
    Win32::Graphics::Direct3D11::{D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE},
};

pub(super) struct WgcCpu {
    capture: Capture,
    gpu: Gpu,
}

impl WgcCpu {
    pub fn open(source: Item, item: GraphicsCaptureItem, crop: Option<Rect>, cursor: bool, fps: u32) -> Result<Self> {
        let gpu = Gpu::warp()?;
        let capture = Capture::open(&gpu, source, item, crop, cursor, fps, true)?;
        Ok(Self { capture, gpu })
    }
}

impl CpuCapture for WgcCpu {
    fn latest(&mut self, lend: &mut dyn FnMut(FrameView)) -> Result<bool> {
        if !self.capture.update(&self.gpu)? {
            return Ok(false);
        }
        let screen = &self.capture.screen;
        let ctx = &self.gpu.ctx;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe { ctx.Map(&screen.tex, 0, D3D11_MAP_READ, 0, Some(&mut mapped)) }.map_err(fail("Reading the screen"))?;
        let (w, h) = screen.size;
        let stride = mapped.RowPitch as usize;
        // SAFETY: the mapping holds `h` rows of `stride` bytes until `Unmap`.
        let data = unsafe { std::slice::from_raw_parts(mapped.pData.cast::<u8>(), stride * h as usize) };
        lend(FrameView { format: PixelFormat::Bgra, w, h, stride, data, dirty: &[] });
        unsafe { ctx.Unmap(&screen.tex, 0) };
        Ok(true)
    }

    fn name(&self) -> String {
        "WGC".into()
    }
}

pub(super) struct SoftMft(Encoder);

impl SoftMft {
    pub fn open(size: (u32, u32), fps: u32) -> Result<Self> {
        let mut encoder = Encoder::open(None, size, fps)?;
        encoder.test()?;
        Ok(Self(encoder))
    }
}

impl Nv12Encoder for SoftMft {
    fn encode(&mut self, frame: &Nv12, pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        self.0.submit_memory(frame, pts, hint, sink)
    }

    fn finish(&mut self, sink: PacketSink) -> Result<()> {
        self.0.finish(sink)
    }

    fn name(&self) -> String {
        self.0.name.clone()
    }
}
