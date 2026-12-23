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
    video::{CpuCapture, FrameHint, Nv12Encoder, PacketSink, VideoCodec},
};
use std::time::{Duration, Instant};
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
        if self.capture.update(&self.gpu)?.is_none() {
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
        lend(FrameView {
            format: PixelFormat::Bgra,
            color: Default::default(),
            w,
            h,
            stride,
            data,
            dirty: &self.capture.dirty,
        });
        unsafe { ctx.Unmap(&screen.tex, 0) };
        Ok(true)
    }

    fn wait(&mut self, _: Duration, still: Duration) {
        self.capture.wait(still);
    }

    fn warning(&self) -> Option<&'static str> {
        self.capture.warning()
    }

    fn name(&self) -> String {
        "WGC".into()
    }
}

/// Encodes with the Microsoft software encoder. The extra effort that makes its files smaller costs
/// up to twice the time per frame on fast motion; when that does not fit beside the rest of the frame, a
/// replacement without it takes over (the effort cannot be changed while an encoder runs).
pub(super) struct SoftMft {
    encoder: Encoder,
    size: (u32, u32),
    fps: u32,
    /// Time spent encoding the `frames` since the last check.
    spent: Duration,
    frames: u32,
    cheaper: bool,
}

/// The encoder alone uses more than half of the time between frames, which leaves too little for reading
/// and converting the screen (19 ms of 33 at 1080p on two processors, docs/research/cpu-only.md).
fn is_slow(spent: Duration, frames: u32, fps: u32) -> bool {
    spent * 2 * fps > Duration::from_secs(1) * frames
}

fn start(size: (u32, u32), fps: u32, cheaper: bool) -> Result<Encoder> {
    let mut encoder = Encoder::open(None, VideoCodec::H264, size, fps, cheaper)?;
    encoder.test()?;
    Ok(encoder)
}

impl SoftMft {
    pub fn open(size: (u32, u32), fps: u32) -> Result<Self> {
        let encoder = start(size, fps, false)?;
        Ok(Self { encoder, size, fps, spent: Duration::ZERO, frames: 0, cheaper: false })
    }

    /// Replaces the encoder with a cheaper one; the new stream starts with a key frame. Once only: if
    /// the cheaper one fails to open, the running encoder stays.
    fn replace(&mut self, sink: PacketSink) -> Result<()> {
        self.cheaper = true;
        if let Ok(next) = start(self.size, self.fps, true) {
            self.encoder.finish(sink)?;
            self.encoder = next;
        }
        Ok(())
    }
}

impl Nv12Encoder for SoftMft {
    fn encode(&mut self, frame: &Nv12, pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        let begin = Instant::now();
        self.encoder.submit_memory(frame, pts, hint, &mut *sink)?;
        self.spent += begin.elapsed();
        self.frames += 1;
        if self.frames == self.fps {
            let slow = !self.cheaper && is_slow(self.spent, self.frames, self.fps);
            (self.spent, self.frames) = (Duration::ZERO, 0);
            if slow {
                self.replace(sink)?;
            }
        }
        Ok(())
    }

    fn finish(&mut self, sink: PacketSink) -> Result<()> {
        self.encoder.finish(sink)
    }

    fn name(&self) -> String {
        self.encoder.name.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        mp4::{Mp4Writer, VideoTrack},
        testing::tool,
        video::VideoPacket,
    };
    use std::process::Command;

    #[test]
    fn an_encoder_is_slow_when_it_takes_more_than_half_of_the_frame_interval() {
        let ms = Duration::from_millis;
        // Half the interval is the limit: on two processors at 1080p the rest of the frame takes the other half.
        assert!(!is_slow(ms(16 * 30), 30, 30) && is_slow(ms(17 * 30), 30, 30));
        assert!(!is_slow(ms(8 * 60), 60, 60) && is_slow(ms(9 * 60), 60, 60));
    }

    #[test]
    fn the_stream_goes_on_in_one_piece_when_the_encoder_is_replaced() {
        let Some(ffmpeg) = tool("ffmpeg") else { return };
        let (w, h) = (320, 240);
        let mut encoder = SoftMft::open((w, h), 30).unwrap();
        let file = std::env::temp_dir().join(format!("opr-replace-{}.mp4", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let mut writer = Mp4Writer::create(&file, VideoTrack { w, h, codec: Default::default() }, Vec::new()).unwrap();
        let mut keys = Vec::new();
        let mut sink = |p: VideoPacket| {
            keys.push(p.key);
            writer.video(&p) // refuses other parameter sets
        };
        let mut frame = Nv12::new(w, h);
        for i in 0..40 {
            frame.data[..(w * h) as usize].fill(20 + 5 * i as u8);
            if i == 20 {
                encoder.replace(&mut sink).unwrap();
            }
            encoder.encode(&frame, i * 33_333_333, FrameHint { key: i == 0, qp: 30, camera: 0 }, &mut sink).unwrap();
        }
        encoder.finish(&mut sink).unwrap();
        assert!(encoder.cheaper && keys.len() == 40 && keys[20], "{keys:?}");
        writer.finish(40 * 33_333_333).unwrap();
        let decoded = Command::new(ffmpeg)
            .args(["-v", "error", "-i"])
            .arg(&file)
            .args(["-f", "rawvideo", "-pix_fmt", "gray", "-"])
            .output()
            .unwrap();
        let _ = std::fs::remove_file(&file);
        assert!(decoded.stderr.is_empty(), "{}", String::from_utf8_lossy(&decoded.stderr));
        assert_eq!(decoded.stdout.len(), 40 * (w * h) as usize);
    }
}
