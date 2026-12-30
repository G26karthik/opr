//! Pixel data passed between pipeline stages. Strides are in bytes.

use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    /// The part both rectangles cover, if any.
    pub fn intersect(self, other: Self) -> Option<Self> {
        let (x0, y0) = (self.x.max(other.x), self.y.max(other.y));
        let x1 = self.x.saturating_add_unsigned(self.w).min(other.x.saturating_add_unsigned(other.w));
        let y1 = self.y.saturating_add_unsigned(self.h).min(other.y.saturating_add_unsigned(other.h));
        (x1 > x0 && y1 > y0).then(|| Self { x: x0, y: y0, w: x1.abs_diff(x0), h: y1.abs_diff(y0) })
    }

    /// The smallest rectangle that holds all of `rects`; empty for none.
    pub fn bounds(rects: &[Self]) -> Self {
        let x0 = rects.iter().map(|r| r.x).min().unwrap_or(0);
        let y0 = rects.iter().map(|r| r.y).min().unwrap_or(0);
        let x1 = rects.iter().map(|r| r.x.saturating_add_unsigned(r.w)).max().unwrap_or(0);
        let y1 = rects.iter().map(|r| r.y.saturating_add_unsigned(r.h)).max().unwrap_or(0);
        Self { x: x0, y: y0, w: x1.abs_diff(x0), h: y1.abs_diff(y0) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    /// 8-bit B, G, R, A. Alpha is ignored for screen and camera frames.
    Bgra,
    /// The UV plane follows the Y plane at `stride * h`.
    Nv12,
    Yuy2,
}

/// What the numbers of a YUV picture stand for; meaningless for BGRA. The default, limited-range BT.601,
/// is what a webcam means when it declares nothing (UVC).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Yuv {
    pub bt709: bool,
    pub full_range: bool,
}

impl Yuv {
    /// What the engine encodes, and so what every NV12 picture it makes itself holds.
    pub const BT709: Self = Self { bt709: true, full_range: false };
}

/// A borrowed CPU frame. Valid only for the duration of the call that lends it.
pub struct FrameView<'a> {
    pub format: PixelFormat,
    pub color: Yuv,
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

#[cfg(test)]
mod tests {
    use super::*;

    const fn rect(x: i32, y: i32, w: u32, h: u32) -> Rect {
        Rect { x, y, w, h }
    }

    #[test]
    fn rectangles_intersect_and_have_bounds() {
        assert_eq!(rect(0, 0, 10, 10).intersect(rect(5, 6, 10, 10)), Some(rect(5, 6, 5, 4)));
        assert_eq!(rect(0, 0, 10, 10).intersect(rect(10, 0, 5, 5)), None); // touching is not overlapping
        assert_eq!(rect(-50, 1000, 300, 200).intersect(rect(0, 0, 1920, 1080)), Some(rect(0, 1000, 250, 80)));
        assert_eq!(Rect::bounds(&[rect(5, 5, 2, 2), rect(0, 8, 3, 4)]), rect(0, 5, 7, 7));
        assert_eq!(Rect::bounds(&[]), rect(0, 0, 0, 0));
    }

    #[test]
    fn bounds_of_rectangles_as_wide_as_the_coordinate_range_does_not_overflow() {
        // x + w passes i32::MAX, and the span from -1 to i32::MAX does not fit i32.
        assert_eq!(Rect::bounds(&[rect(-1, 0, 1, 1), rect(i32::MAX - 1, 0, 1, 1)]), rect(-1, 0, 1 << 31, 1));
        let widest = rect(i32::MIN, i32::MIN, u32::MAX, u32::MAX);
        assert_eq!(Rect::bounds(&[widest, widest]), widest); // w as i32 would be -1
    }

    #[test]
    fn intersecting_rectangles_as_wide_as_the_coordinate_range_does_not_overflow() {
        let widest = rect(i32::MIN, i32::MIN, u32::MAX, u32::MAX);
        assert_eq!(widest.intersect(widest), Some(widest));
    }
}

/// Bounded model checks, run with `cargo kani -p opr-engine` (docs/dev/PROGRESS.md, "Formal checks").
#[cfg(kani)]
mod proofs {
    use super::*;

    #[kani::proof]
    fn intersect_lies_inside_both_rectangles() {
        let any = || Rect { x: kani::any(), y: kani::any(), w: kani::any(), h: kani::any() };
        let (a, b) = (any(), any());
        if let Some(r) = a.intersect(b) {
            assert!(r.w > 0 && r.h > 0);
            for o in [a, b] {
                assert!(r.x >= o.x && r.y >= o.y);
                assert!(r.x as i64 + r.w as i64 <= o.x as i64 + o.w as i64);
                assert!(r.y as i64 + r.h as i64 <= o.y as i64 + o.h as i64);
            }
        }
    }

    #[kani::proof]
    fn bounds_hold_both_rectangles_without_overflow() {
        let any = || Rect { x: kani::any(), y: kani::any(), w: kani::any(), h: kani::any() };
        let (a, b) = (any(), any());
        let r = Rect::bounds(&[a, b]); // any input: no overflow
        for o in [a, b] {
            // Past i32::MAX the far edge saturates, so only edges that fit are checked.
            kani::assume(o.x as i64 + o.w as i64 <= i32::MAX as i64 && o.y as i64 + o.h as i64 <= i32::MAX as i64);
            assert!(r.x <= o.x && r.y <= o.y);
            assert!(r.x as i64 + r.w as i64 >= o.x as i64 + o.w as i64);
            assert!(r.y as i64 + r.h as i64 >= o.y as i64 + o.h as i64);
        }
    }
}
