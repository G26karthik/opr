//! Conversion between BGRA and limited-range YUV.

use yuv::{BufferStoreMut, YuvBiPlanarImageMut, YuvConversionMode, YuvRange, YuvStandardMatrix};

/// Luma weights of a standard; chroma follows from them.
#[derive(Clone, Copy)]
pub struct Matrix {
    kr: f64,
    kb: f64,
}

pub const BT709: Matrix = Matrix { kr: 0.2126, kb: 0.0722 };
pub const BT601: Matrix = Matrix { kr: 0.299, kb: 0.114 };

/// 16-bit fixed point, rounded away from zero.
const fn fx(v: f64) -> i32 {
    (v * 65536.0 + if v < 0.0 { -0.5 } else { 0.5 }) as i32
}

/// Forward weights of limited-range BT.709: [Y, Cb, Cr] x [R, G, B].
const FWD: [[i32; 3]; 3] = {
    let (kr, kb) = (BT709.kr, BT709.kb);
    let kg = 1.0 - kr - kb;
    let (y, c) = (219.0 / 255.0, 224.0 / 255.0);
    let (cb, cr) = (c * 0.5 / (1.0 - kb), c * 0.5 / (1.0 - kr));
    [
        [fx(y * kr), fx(y * kg), fx(y * kb)],
        [fx(-cb * kr), fx(-cb * kg), fx(cb * (1.0 - kb))],
        [fx(cr * (1.0 - kr)), fx(-cr * kg), fx(-cr * kb)],
    ]
};

/// Linear part of the Y (row 0), Cb (1) or Cr (2) of a colour, without the 16/128 offset, in 16-bit
/// fixed point. Feed it a premultiplied colour and the result is the premultiplied component.
#[inline(always)]
pub fn weigh(row: usize, [b, g, r]: [i32; 3]) -> i32 {
    FWD[row][0] * r + FWD[row][1] * g + FWD[row][2] * b
}

/// NV12 planes to write to, starting at the first converted pixel, with their shared byte stride.
pub struct Planes<'a> {
    pub y: &'a mut [u8],
    pub uv: &'a mut [u8],
    pub stride: usize,
}

/// Converts `w` x `h` BGRA pixels (even sizes) to limited-range BT.709 NV12 planes with the given
/// byte stride. Chroma comes from 2x2 blocks. `yuv` picks AVX2, SSE or NEON at run time.
/// `tmp` is scratch space.
pub fn bgra_to_nv12(
    src: &[u8],
    src_stride: usize,
    (w, h): (usize, usize),
    Planes { y, uv, stride }: Planes,
    tmp: &mut Vec<u8>,
) {
    // `yuv` walks whole rows of every buffer, so the last row of a region that does not span
    // them (or a short last source row) would be skipped; such regions go through tight copies.
    if stride == w && src.len() >= src_stride * h {
        return convert(src, src_stride, (w, h), &mut y[..w * h], &mut uv[..w * h / 2]);
    }
    tmp.resize(w * h * 11 / 2, 0);
    let (tight, planes) = tmp.split_at_mut(w * h * 4);
    for (d, s) in tight.chunks_exact_mut(w * 4).zip(src.chunks(src_stride)) {
        d.copy_from_slice(&s[..w * 4]);
    }
    let (ty, tuv) = planes.split_at_mut(w * h);
    convert(tight, w * 4, (w, h), ty, tuv);
    for (d, s) in y.chunks_mut(stride).zip(ty.chunks_exact(w)) {
        d[..w].copy_from_slice(s);
    }
    for (d, s) in uv.chunks_mut(stride).zip(tuv.chunks_exact(w)) {
        d[..w].copy_from_slice(s);
    }
}

fn convert(src: &[u8], src_stride: usize, (w, h): (usize, usize), y: &mut [u8], uv: &mut [u8]) {
    let mut planes = YuvBiPlanarImageMut {
        y_plane: BufferStoreMut::Borrowed(y),
        y_stride: w as u32,
        uv_plane: BufferStoreMut::Borrowed(uv),
        uv_stride: w as u32,
        width: w as u32,
        height: h as u32,
    };
    let mode = YuvConversionMode::Balanced;
    yuv::bgra_to_yuv_nv12(&mut planes, src, src_stride as u32, YuvRange::Limited, YuvStandardMatrix::Bt709, mode)
        .expect("the buffers cover w x h pixels");
}

/// Inverse weights, 16-bit fixed point, for converting limited-range YUV to RGB.
pub struct Inverse {
    ys: i32,
    rv: i32,
    gu: i32,
    gv: i32,
    bu: i32,
}

impl Matrix {
    pub const fn inverse(self) -> Inverse {
        let (kr, kb) = (self.kr, self.kb);
        let kg = 1.0 - kr - kb;
        let c = 255.0 / 224.0 * 2.0;
        Inverse {
            ys: fx(255.0 / 219.0),
            rv: fx(c * (1.0 - kr)),
            gu: fx(c * (1.0 - kb) * kb / kg),
            gv: fx(c * (1.0 - kr) * kr / kg),
            bu: fx(c * (1.0 - kb)),
        }
    }
}

impl Inverse {
    /// Returns [b, g, r].
    #[inline(always)]
    pub fn bgr(&self, y: u8, u: u8, v: u8) -> [u8; 3] {
        let (ys, u, v) = ((y as i32 - 16) * self.ys, u as i32 - 128, v as i32 - 128);
        let q = |x: i32| ((x + 32768) >> 16).clamp(0, 255) as u8;
        [q(ys + self.bu * u), q(ys - self.gu * u - self.gv * v), q(ys + self.rv * v)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn convert(b: u8, g: u8, r: u8) -> [u8; 3] {
        let src = [[b, g, r, 255]; 4].concat();
        let (mut y, mut uv) = ([0; 4], [0; 2]);
        bgra_to_nv12(&src, 8, (2, 2), Planes { y: &mut y, uv: &mut uv, stride: 2 }, &mut Vec::new());
        assert!(y.iter().all(|&v| v == y[0]));
        [y[0], uv[0], uv[1]]
    }

    #[test]
    fn matches_the_bt709_formula_for_the_cube_corners() {
        for corner in 0..8u8 {
            let (r, g, b) = ((corner & 1) as f64, (corner >> 1 & 1) as f64, (corner >> 2 & 1) as f64);
            let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            let want = [16.0 + 219.0 * y, 128.0 + 224.0 * (b - y) / 1.8556, 128.0 + 224.0 * (r - y) / 1.5748];
            let got = convert(b as u8 * 255, g as u8 * 255, r as u8 * 255);
            for (g, w) in got.iter().zip(want) {
                assert!((*g as f64 - w).abs() <= 1.0, "corner {corner}: {got:?} vs {want:?}");
            }
        }
        assert_eq!(convert(255, 255, 255), [235, 128, 128]);
        assert_eq!(convert(0, 0, 0), [16, 128, 128]);
    }

    #[test]
    fn inverse_undoes_forward() {
        let inv = BT709.inverse();
        for (b, g, r) in [(255, 255, 255), (0, 0, 0), (200, 40, 90), (10, 220, 30)] {
            let [y, u, v] = convert(b, g, r);
            let got = inv.bgr(y, u, v);
            for (a, e) in got.iter().zip([b, g, r]) {
                assert!(a.abs_diff(e) <= 3, "{got:?} vs {:?}", [b, g, r]);
            }
        }
    }
}
