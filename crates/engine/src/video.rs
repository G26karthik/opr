//! Contracts between the session's video thread and the capture/compose/encode backends.

use crate::{
    Result,
    frame::{FrameView, Layer, Nv12, PixelFormat},
    platform::Quality,
};
use std::sync::Arc;

/// Output size for a source: never enlarged, capped by quality, even in both dimensions.
pub fn output_size(source: (u32, u32), quality: Quality, software: bool) -> (u32, u32) {
    // Lines, for a landscape picture; the long side may be up to twice that (21:9 and wider fit).
    let cap = match quality {
        Quality::Compact => 1080,
        Quality::Automatic if software => 1080,
        Quality::Automatic => 1440,
        Quality::High => 2160,
    } as f32;
    let (short, long) = (source.0.min(source.1) as f32, source.0.max(source.1) as f32);
    // Hardware H.264 encoders stop at 4096 pixels.
    let scale = (cap / short).min((cap * 2.0).min(4096.0) / long).min(1.0);
    let even = |v: u32| ((v as f32 * scale / 2.0).round() as u32 * 2).max(2);
    (even(source.0), even(source.1))
}

/// What the scheduler wants from one encoded frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameHint {
    /// Start a new independently decodable group of pictures.
    pub key: bool,
    /// The picture has settled: spend extra bits once so that text becomes sharp.
    pub refine: bool,
}

/// One encoded video access unit, in decode order. No backend emits B-frames, so pts == dts.
pub struct VideoPacket {
    /// Media time in nanoseconds.
    pub pts: i64,
    pub key: bool,
    /// H.264 Annex B. Key frames carry SPS and PPS in band.
    pub data: Vec<u8>,
}

pub type PacketSink<'a> = &'a mut dyn FnMut(VideoPacket) -> Result<()>;

/// The complete route from the screen to the bitstream, owned by the video thread.
///
/// It retains the newest screen picture, because the camera or a layer can change while the
/// screen does not. Backends keep every resource bounded: when the encoder falls behind,
/// `encode` blocks and the session skips ticks; nothing queues up.
pub trait VideoPath {
    /// Adopts the newest captured picture and says whether there was one. Never blocks.
    /// `Error::SourceClosed` ends the recording normally.
    fn update(&mut self) -> Result<bool>;

    /// Composes the retained picture with `layers` and encodes the result at media time `pts`
    /// (nanoseconds, strictly increasing). Finished packets may belong to earlier calls.
    fn encode(&mut self, layers: &[Layer], pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()>;

    /// Flushes the remaining packets.
    fn finish(&mut self, sink: PacketSink) -> Result<()>;

    /// Output size in pixels; constant for the lifetime of the path.
    fn size(&self) -> (u32, u32);

    /// For diagnostics, e.g. "WGC, D3D11, AMD H.264".
    fn name(&self) -> String;
}

/// An open webcam. The preview and the recording share it, so starting a recording does not
/// interrupt the picture.
pub trait Camera: Send + Sync {
    /// The newest picture with a number that changes with every picture.
    fn latest(&self) -> Option<(u64, Arc<CameraFrame>)>;
}

pub struct CameraFrame {
    pub format: PixelFormat,
    pub w: u32,
    pub h: u32,
    pub stride: usize,
    pub data: Vec<u8>,
}

impl CameraFrame {
    pub fn view(&self) -> FrameView<'_> {
        FrameView { format: self.format, w: self.w, h: self.h, stride: self.stride, data: &self.data, dirty: &[] }
    }
}

/// A screen source that delivers CPU-readable frames, for `SoftwarePath`.
pub trait CpuCapture {
    /// Lends the newest frame, if there is one since the last call. Never blocks.
    fn latest(&mut self, lend: &mut dyn FnMut(FrameView)) -> Result<bool>;
    fn name(&self) -> String;
}

/// An encoder fed from system memory, for `SoftwarePath`.
pub trait Nv12Encoder {
    fn encode(&mut self, frame: &Nv12, pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()>;
    fn finish(&mut self, sink: PacketSink) -> Result<()>;
    fn name(&self) -> String;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_is_even_capped_and_never_enlarged() {
        use Quality::*;
        assert_eq!(output_size((1920, 1080), Automatic, false), (1920, 1080));
        assert_eq!(output_size((1001, 701), High, false), (1002, 702)); // half rounds away from zero
        assert_eq!(output_size((3840, 2160), Automatic, false), (2560, 1440));
        assert_eq!(output_size((3840, 2160), Automatic, true), (1920, 1080));
        assert_eq!(output_size((3840, 2160), High, false), (3840, 2160));
        assert_eq!(output_size((1080, 1920), Compact, false), (1080, 1920));
        assert_eq!(output_size((5120, 1440), High, false), (4096, 1152));
        assert_eq!(output_size((1, 1), High, false), (2, 2));
    }
}
