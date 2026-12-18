//! The zero-copy video path: ScreenCaptureKit's NV12 picture goes to VideoToolbox as it is. Pictures with layers
//! (pointer highlight, camera, annotations) are copied into the CPU canvas, blended and encoded; the conversion
//! from BGRA, the costly pass of the CPU path, is gone in both cases. Dirty rectangles stay unused as in the BGRA
//! capture (see `SckCapture::latest`), so every new picture counts as whole.

use super::{Unchecked, encoder::VideoToolbox, screen::SckCapture};
use crate::{
    Error, Result,
    frame::Layer,
    platform::macos_logic::{Route, route},
    soft::Canvas,
    video::{Change, CpuCapture, FrameHint, Nv12Encoder, PacketSink, VideoPath},
};
use objc2_core_foundation::CFRetained;
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
};
use std::slice;
pub struct SurfacePath {
    capture: SckCapture,
    encoder: VideoToolbox,
    /// Where pictures with layers are put together.
    canvas: Canvas,
    /// The newest picture; encoded again when only the layers changed.
    picture: Unchecked<CFRetained<CVPixelBuffer>>,
    size: (u32, u32),
    scale: f32,
}

impl SurfacePath {
    /// `first` and every later picture are 420v at exactly `size`, which `SckCapture` checks before it keeps one.
    pub fn new(
        capture: SckCapture,
        first: Unchecked<CFRetained<CVPixelBuffer>>,
        encoder: VideoToolbox,
        size: (u32, u32),
        scale: f32,
    ) -> Self {
        Self { capture, encoder, canvas: Canvas::new(size.0, size.1), picture: first, size, scale }
    }
}

impl VideoPath for SurfacePath {
    fn update(&mut self) -> Result<Option<Change>> {
        Ok(self.capture.surface()?.map(|picture| {
            self.picture = picture;
            Change::WHOLE
        }))
    }

    fn encode(&mut self, layers: &[Layer], pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        let buffer = &*self.picture.0;
        if route(!layers.is_empty()) == Route::Direct {
            return self.encoder.encode_surface(buffer, pts, hint, sink);
        }
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        let fail = |what: &str| Error::platform("Encoding video", what.to_string());
        // SAFETY: the buffer is locked while its planes are read; each plane holds its rows of `stride` bytes, the last
        // one at least `w` long, and the slices are not used after the unlock.
        let frame = unsafe {
            if CVPixelBufferLockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly) != 0 {
                return Err(fail("pixel buffer lock"));
            }
            let plane = |i: usize, rows: usize| {
                let base = CVPixelBufferGetBaseAddressOfPlane(buffer, i).cast::<u8>();
                let stride = CVPixelBufferGetBytesPerRowOfPlane(buffer, i);
                (!base.is_null()).then(|| (slice::from_raw_parts(base, (rows - 1) * stride + w), stride))
            };
            let planes = plane(0, h).zip(plane(1, h / 2));
            let frame = planes.map(|(luma, chroma)| self.canvas.compose_nv12(luma, chroma, layers));
            CVPixelBufferUnlockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly);
            frame.ok_or_else(|| fail("pixel buffer without planes"))?
        };
        self.encoder.encode(frame, pts, hint, sink)
    }

    fn finish(&mut self, sink: PacketSink) -> Result<()> {
        self.encoder.finish(sink)
    }

    fn size(&self) -> (u32, u32) {
        self.size
    }

    fn name(&self) -> String {
        format!("{}, zero-copy NV12, {}", self.capture.name(), self.encoder.name())
    }

    fn display_scale(&self) -> f32 {
        self.scale
    }
}
