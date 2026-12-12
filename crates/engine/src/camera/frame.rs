//! The PNG drawn over the camera.

use super::{MAX_PNG_BYTES, MAX_PNG_SIDE, bad, mul255};
use crate::{
    Result,
    scale::{Scratch, Taps, resample},
};
use png::{BitDepth, ColorType, Decoder, Limits, Transformations};
use std::{
    io::{Cursor, Read},
    path::Path,
};

/// Alpha below this counts as transparent when looking for the outside of a frame.
const OUTSIDE: u8 = 8;

/// A decoded frame: premultiplied BGRA.
pub struct Png {
    w: usize,
    h: usize,
    data: Vec<u8>,
}

impl Png {
    /// Reads a PNG of at most 16 MB and 4096 x 4096 pixels.
    pub fn load(path: &Path) -> Result<Self> {
        let mut bytes = Vec::new();
        std::fs::File::open(path)?.take(MAX_PNG_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_PNG_BYTES {
            return Err(bad("the frame PNG is larger than 16 MB"));
        }
        let png = |e: png::DecodingError| bad(format!("the frame PNG is invalid: {e}"));
        let mut decoder = Decoder::new_with_limits(Cursor::new(bytes), Limits { bytes: 80 << 20 });
        decoder.set_transformations(Transformations::EXPAND | Transformations::STRIP_16);
        let mut reader = decoder.read_info().map_err(png)?;
        let (w, h) = reader.info().size();
        if w > MAX_PNG_SIDE || h > MAX_PNG_SIDE {
            return Err(bad("the frame PNG is larger than 4096 x 4096 pixels"));
        }
        let mut raw = vec![0; reader.output_buffer_size().ok_or_else(|| bad("the frame PNG is too large"))?];
        let info = reader.next_frame(&mut raw).map_err(png)?;
        if info.bit_depth != BitDepth::Eight {
            return Err(bad("the frame PNG has an unsupported bit depth"));
        }
        let channels = match info.color_type {
            ColorType::Grayscale => 1,
            ColorType::GrayscaleAlpha => 2,
            ColorType::Rgb => 3,
            ColorType::Rgba => 4,
            ColorType::Indexed => return Err(bad("the frame PNG has an unsupported palette")),
        };
        let data = raw[..w as usize * h as usize * channels]
            .chunks_exact(channels)
            .flat_map(|p| {
                let (gray, a) = (channels < 3, if channels % 2 == 0 { p[channels - 1] } else { 255 });
                let (r, g, b) = if gray { (p[0], p[0], p[0]) } else { (p[0], p[1], p[2]) };
                [mul255(b, a), mul255(g, a), mul255(r, a), a]
            })
            .collect();
        Ok(Self { w: w as usize, h: h as usize, data })
    }

    /// The frame stretched to `w` x `h`. Averaging premultiplied colours leaves no halos.
    pub fn fit(&self, w: usize, h: usize) -> Vec<u8> {
        let taps = (Taps::new(0.0, self.w as f64, w, self.w, false), Taps::new(0.0, self.h as f64, h, self.h, false));
        let mut out = vec![0; w * h * 4];
        resample::<4>(&self.data, self.w * 4, (&taps.0, &taps.1), 0..w, 0..h, &mut out, &mut Scratch::default());
        out
    }
}

/// 255 where the camera may show, 0 on the transparent area that reaches the image edge and the
/// pixel row along it (which would otherwise leave a thin ring of camera around the frame).
pub fn visible(sprite: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut outside = vec![false; w * h];
    let transparent = |i: usize| sprite[i * 4 + 3] < OUTSIDE;
    let mut todo: Vec<usize> =
        (0..w * h).filter(|&i| (i % w == 0 || i % w == w - 1 || i < w || i >= w * (h - 1)) && transparent(i)).collect();
    todo.iter().for_each(|&i| outside[i] = true);
    while let Some(i) = todo.pop() {
        for n in neighbours(i, w, h) {
            if !outside[n] && transparent(n) {
                outside[n] = true;
                todo.push(n);
            }
        }
    }
    (0..w * h).map(|i| if outside[i] || neighbours(i, w, h).any(|n| outside[n]) { 0 } else { 255 }).collect()
}

fn neighbours(i: usize, w: usize, h: usize) -> impl Iterator<Item = usize> {
    let (x, y) = (i % w, i / w);
    [(x > 0).then(|| i - 1), (x + 1 < w).then(|| i + 1), (y > 0).then(|| i - w), (y + 1 < h).then(|| i + w)]
        .into_iter()
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 12 x 12 frame: an opaque ring (3..9) around a transparent hole, plus a gap-free outside.
    fn ring_sprite() -> Vec<u8> {
        (0..144)
            .flat_map(|i| {
                let (x, y) = (i % 12, i / 12);
                let ring = (3..9).contains(&x) && (3..9).contains(&y) && !((5..7).contains(&x) && (5..7).contains(&y));
                if ring { [9, 9, 9, 255] } else { [0; 4] }
            })
            .collect()
    }

    #[test]
    fn camera_shows_in_the_enclosed_hole_but_not_outside() {
        let v = visible(&ring_sprite(), 12, 12);
        assert_eq!((v[0], v[2 * 12 + 2], v[6 * 12 + 6]), (0, 0, 255));
        assert_eq!(v[4 * 12 + 4], 255, "the camera stays under the ring itself");
    }
}
