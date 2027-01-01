//! The zero-copy video path: ScreenCaptureKit's NV12 picture goes to VideoToolbox as it is. Pictures with layers
//! (pointer highlight, camera, annotations) are copied once into an encoder buffer and only the parts the layers cover
//! are blended; the conversion from BGRA, the costly pass of the CPU path, is gone in both cases. The change of a new picture
//! comes from the dirty rectangles ScreenCaptureKit lists for it, and is whole where it lists none; it sizes only the
//! change, so a wrong unit costs quality, not stale pixels.

use super::{
    Unchecked,
    encoder::{VideoToolbox, copy_plane},
    screen::SckCapture,
};
use crate::{
    Error, Result,
    frame::Layer,
    platform::macos_logic::{Route, route},
    soft::blend_planes,
    video::{Change, CpuCapture, FrameHint, Nv12Encoder, PacketSink, VideoPath},
};
use objc2_core_foundation::CFRetained;
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
};
use std::{slice, time::Duration};

pub struct SurfacePath {
    capture: SckCapture,
    encoder: VideoToolbox,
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
        Self { capture, encoder, picture: first, size, scale }
    }
}

impl VideoPath for SurfacePath {
    fn update(&mut self) -> Result<Option<Change>> {
        Ok(self.capture.surface()?.map(|picture| {
            self.picture = picture;
            Change::of(self.size.0, self.size.1, self.capture.dirty())
        }))
    }

    fn wait(&mut self, _: Duration, still: Duration) {
        self.capture.wait(still);
    }

    fn encode(&mut self, layers: &[Layer], pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        let buffer = &*self.picture.0;
        if route(!layers.is_empty()) == Route::Direct {
            return self.encoder.encode_surface(buffer, pts, hint, sink);
        }
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        let fail = |what: &str| Error::platform("Encoding video", what.to_string());
        // The capture's picture is shared with the window server, so the layers go into a copy in an encoder buffer;
        // only the part each layer covers is blended through `Nv12`.
        // SAFETY: the buffer is locked while its planes are read; each plane holds its rows of `stride` bytes, the last
        // one at least `w` long, and the slices are not used after the unlock.
        let copy = unsafe {
            if CVPixelBufferLockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly) != 0 {
                return Err(fail("pixel buffer lock"));
            }
            let plane = |i: usize, rows: usize| {
                let base = CVPixelBufferGetBaseAddressOfPlane(buffer, i).cast::<u8>();
                let stride = CVPixelBufferGetBytesPerRowOfPlane(buffer, i);
                (!base.is_null()).then(|| (slice::from_raw_parts(base, (rows - 1) * stride + w), stride))
            };
            let copy = match plane(0, h).zip(plane(1, h / 2)) {
                Some((luma, chroma)) => self.encoder.pool_buffer(|y, uv| {
                    copy_plane((&mut *y.0, y.1), luma, w, h);
                    copy_plane((&mut *uv.0, uv.1), chroma, w, h / 2);
                    blend_planes(y, uv, self.size.0, self.size.1, layers);
                }),
                None => Err(fail("pixel buffer without planes")),
            };
            CVPixelBufferUnlockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly);
            copy?
        };
        self.encoder.encode_surface(&copy, pts, hint, sink)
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
