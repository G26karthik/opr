//! Pixel data passed between pipeline stages. Strides are in bytes.

use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    /// 8-bit B, G, R, A. Alpha is ignored for screen and camera frames.
    Bgra,
    /// BT.709 limited range; the UV plane follows the Y plane at `stride * h`.
    Nv12,
    /// BT.601 limited range, the usual webcam format.
    Yuy2,
}

/// A borrowed CPU frame. Valid only for the duration of the call that lends it.
pub struct FrameView<'a> {
    pub format: PixelFormat,
    pub w: u32,
    pub h: u32,
    pub stride: usize,
    pub data: &'a [u8],
    /// Regions changed since the previous frame. Empty means "assume everything changed".
    pub dirty: &'a [Rect],
}

/// An owned premultiplied BGRA sprite with `stride == w * 4`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
}

/// A sprite placed on the output. Coordinates are output pixels and may lie partly outside.
/// Every overlay (camera, annotation, privacy mask) reduces to layers, so compositors only
/// have to know how to blend these, in order.
#[derive(Clone)]
pub struct Layer {
    pub image: Arc<Image>,
    pub x: i32,
    pub y: i32,
}

/// An owned NV12 picture, BT.709 limited range, even dimensions, `stride == w`.
pub struct Nv12 {
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
}

impl Nv12 {
    pub fn new(w: u32, h: u32) -> Self {
        assert!(w.is_multiple_of(2) && h.is_multiple_of(2), "NV12 needs even dimensions, got {w}x{h}");
        let luma = (w * h) as usize;
        let mut data = vec![16; luma * 3 / 2];
        data[luma..].fill(128);
        Self { w, h, data }
    }

    pub fn planes_mut(&mut self) -> (&mut [u8], &mut [u8]) {
        self.data.split_at_mut((self.w * self.h) as usize)
    }
}
