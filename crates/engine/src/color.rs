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
    let mut sums = vec![0u32; 2 * (w + 2)];
    // Bands of rows, so the rows luma has just read are still in cache when chroma reads them.
    for top in (0..h).step_by(32) {
        let rows = 32.min(h - top);
        luma(&src[top * src_stride + first..], src_stride, (w, rows), &mut y[top * stride..], stride);
        for (r, out) in uv[top / 2 * stride..].chunks_mut(stride).take(rows / 2).enumerate() {
            let (a, b) = (&src[(top + 2 * r) * src_stride..], &src[(top + 2 * r + 1) * src_stride..]);
            chroma_row(a, b, first, &mut out[..w], &mut sums);
        }
    }
}

/// `yuv` skips a last row that is shorter than its stride, so that row goes on its own.
fn luma(src: &[u8], src_stride: usize, (w, h): (usize, usize), y: &mut [u8], stride: usize) {
    let gray = |src: &[u8], src_stride: usize, y: &mut [u8], stride: usize, h: usize| {
        let mut plane = YuvGrayImageMut {
            y_plane: BufferStoreMut::Borrowed(y),
            y_stride: stride as u32,
            width: w as u32,
            height: h as u32,
        };
        bgra_to_yuv400(&mut plane, src, src_stride as u32, YuvRange::Limited, YuvStandardMatrix::Bt709)
            .expect("the buffers cover w pixels of h rows");
    };
    let (body, last) = ((h - 1) * stride, (h - 1) * src_stride);
    gray(src, src_stride, &mut y[..body], stride, h - 1);
    gray(&src[last..last + w * 4], w * 4, &mut y[body..body + w], w, 1);
}

/// One row of chroma samples from a pair of source rows. The first four bytes of a row are the pixel
/// left of the first sample's column (that column itself when `first` is 0, which repeats it). Colour
/// channels sit two to a 16-bit lane of a 32-bit word, so adding whole pixels needs no unpacking:
/// a sum of 16 weights of 255 is 4080, and the mask lets the compiler use 16-bit multiplies.
/// `sums` is scratch of at least `2 * (w + 2)` words.
fn chroma_row(a: &[u8], b: &[u8], first: usize, out: &mut [u8], sums: &mut [u32]) {
    const LANES: u32 = 0x00FF_00FF;
    let w = out.len();
    let (br, ga) = sums[..2 * (w + 2)].split_at_mut(w + 2);
    let px = |s: &[u8]| u32::from_le_bytes([s[0], s[1], s[2], s[3]]);
    let (ca, cb) = (a[first..][..w * 4].as_chunks::<4>().0, b[first..][..w * 4].as_chunks::<4>().0);
    for (((br, ga), pa), pb) in br[1..].iter_mut().zip(&mut ga[1..]).zip(ca).zip(cb) {
        let (pa, pb) = (u32::from_le_bytes(*pa), u32::from_le_bytes(*pb));
        *br = (pa & LANES) + (pb & LANES);
        *ga = (pa >> 8 & LANES) + (pb >> 8 & LANES);
    }
    (br[0], ga[0]) = if first > 0 {
        let (pa, pb) = (px(a), px(b));
        ((pa & LANES) + (pb & LANES), (pa >> 8 & LANES) + (pb >> 8 & LANES))
    } else {
        (br[1], ga[1])
    };
    let (br, ga) = (br.as_chunks::<2>().0, ga.as_chunks::<2>().0);
    for (((d, x), nx), (y, ny)) in
        out.as_chunks_mut::<2>().0.iter_mut().zip(br).zip(&br[1..]).zip(ga.iter().zip(&ga[1..]))
    {
        let (x, y) = (x[0] + 2 * x[1] + nx[0], y[0] + 2 * y[1] + ny[0]);
        let bgr = [(x & 0xFFF) as i32, (y & 0xFFF) as i32, (x >> 16 & 0xFFF) as i32];
        d[0] = (128 + ((weigh(1, bgr) + (1 << 18)) >> 19)) as u8;
        d[1] = (128 + ((weigh(2, bgr) + (1 << 18)) >> 19)) as u8;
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

    /// Sample k sits on column 2k with weights 1,2,1 across and a plain average down; the picture's left edge repeats.
    #[test]
    fn chroma_matches_the_plain_formula_with_and_without_left_context() {
        let (w, h, stride) = (22, 6, 22 * 4 + 12);
        let src: Vec<u8> = (0..stride * h).map(|i| (i * 7 + i / 5 * 13) as u8).collect();
        for left in [false, true] {
            let (mut y, mut uv) = (vec![0; w * h], vec![0; w * h / 2]);
            bgra_to_nv12(&src, stride, (w, h), Planes { y: &mut y, uv: &mut uv, stride: w }, left);
            for (r, row) in uv.chunks(w).enumerate() {
                for (k, d) in row.chunks(2).enumerate() {
                    let at = |row: usize, col: isize| {
                        let col = (col.max(if left { -1 } else { 0 }) + isize::from(left)) as usize;
                        let p = &src[row * stride + col * 4..][..3];
                        [p[0] as i32, p[1] as i32, p[2] as i32]
                    };
                    let mut sum = [0; 3];
                    for (dc, wt) in [(-1, 1), (0, 2), (1, 1)] {
                        for row in [2 * r, 2 * r + 1] {
                            let p = at(row, 2 * k as isize + dc);
                            (0..3).for_each(|c| sum[c] += wt * p[c]);
                        }
                    }
                    for (i, d) in d.iter().enumerate() {
                        assert_eq!(
                            *d as i32,
                            128 + ((weigh(i + 1, sum) + (1 << 18)) >> 19),
                            "left {left} row {r} sample {k} plane {i}"
                        );
                    }
                }
            }
        }
    }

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
