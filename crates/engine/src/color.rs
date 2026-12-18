//! Conversion between BGRA and limited-range YUV.

use yuv::{BufferStoreMut, YuvGrayImageMut, YuvRange, YuvStandardMatrix, bgra_to_yuv400};

/// Luma weights of a standard; chroma follows from them.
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
/// byte stride. Chroma is sited like H.264 without chroma_loc_info says (type 0): on the even column,
/// halfway between its two rows, with the columns either side at half weight. The first column
/// repeats on its left. `left` says that every source row starts one pixel early, so that the
/// first sample sees its real neighbour; a region cut out of a picture needs it, or its edge would differ.
/// `yuv` picks AVX2, SSE or NEON at run time for the luma.
pub fn bgra_to_nv12(
    src: &[u8],
    src_stride: usize,
    (w, h): (usize, usize),
    Planes { y, uv, stride }: Planes,
    left: bool,
) {
    let first = if left { 4 } else { 0 };
    for (r, luma) in y.chunks_mut(stride).take(h).enumerate() {
        let row = &src[r * src_stride + first..][..w * 4];
        let mut gray = YuvGrayImageMut {
            y_plane: BufferStoreMut::Borrowed(&mut luma[..w]),
            y_stride: w as u32,
            width: w as u32,
            height: 1,
        };
        bgra_to_yuv400(&mut gray, row, w as u32 * 4, YuvRange::Limited, YuvStandardMatrix::Bt709)
            .expect("the buffers cover w pixels");
    }
    // shortcut: scalar chroma, about 3 ms per 1080p frame over the old SIMD pass (release, one thread); vectorise if it shows in profiles.
    // Both rows added up first, so the pass below is plain arithmetic the compiler can vectorise.
    let mut rows = vec![0u16; first + w * 4];
    for (r, out) in uv.chunks_mut(stride).take(h / 2).enumerate() {
        let (a, b) = (&src[2 * r * src_stride..], &src[(2 * r + 1) * src_stride..]);
        for (d, (a, b)) in rows.iter_mut().zip(a.iter().zip(b)) {
            *d = *a as u16 + *b as u16;
        }
        for (k, d) in out[..w].as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let at = first + k * 8;
            let near = if k == 0 { at.saturating_sub(4) } else { at - 4 };
            let sum = |c: usize| rows[near + c] as i32 + 2 * rows[at + c] as i32 + rows[at + 4 + c] as i32;
            let bgr = [sum(0), sum(1), sum(2)];
            for (c, v) in d.iter_mut().enumerate() {
                *v = (128 + ((weigh(c + 1, bgr) + (1 << 18)) >> 19)) as u8;
            }
        }
    }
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
        bgra_to_nv12(&src, 8, (2, 2), Planes { y: &mut y, uv: &mut uv, stride: 2 }, false);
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
    fn chroma_sits_on_the_even_column() {
        // See the GPU test of the same name: type 0, weights 1, 2, 1 over columns 2k-1, 2k, 2k+1.
        for x in [0usize, 1, 20, 21, 63] {
            let src: Vec<u8> =
                (0..64 * 4).flat_map(|i| if i % 64 == x { [0, 0, 255, 255] } else { [0, 0, 0, 255] }).collect();
            let (mut y, mut uv) = ([0; 64 * 4], [0; 64 * 2]);
            bgra_to_nv12(&src, 64 * 4, (64, 4), Planes { y: &mut y, uv: &mut uv, stride: 64 }, false);
            for k in 0..32usize {
                let quarters = [(2 * k).saturating_sub(1), 2 * k, 2 * k + 1]
                    .into_iter()
                    .zip([1.0, 2.0, 1.0])
                    .filter(|&(at, _)| at == x)
                    .map(|(_, w)| w)
                    .sum::<f32>();
                let want = [128.0 - 26.0 * quarters / 4.0, 128.0 + 112.0 * quarters / 4.0];
                for (got, want) in uv[2 * k..][..2].iter().zip(want) {
                    assert!((f32::from(*got) - want).abs() <= 1.0, "column {x}, sample {k}: {got}, expected {want}");
                }
            }
        }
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
