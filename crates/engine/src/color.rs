//! Conversion between BGRA and limited-range YUV.

use std::cell::RefCell;
use yuv::{BufferStoreMut, YuvGrayImageMut, YuvRange, YuvStandardMatrix, bgra_to_yuv400};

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

/// Y'CbCr of `from` to limited-range BT.709, on values without their offsets (luma black, 128):
/// [Y, Cb, Cr] x [Y, Cb, Cr] in 16-bit fixed point. Grey stays grey, so the Cb and Cr rows ignore Y.
pub const fn to_bt709(from: Matrix, full_range: bool) -> [[i32; 3]; 3] {
    /// Where one component vector of `from`, as fractions of the full swing, lands in BT.709.
    const fn to709(from: Matrix, y: f64, pb: f64, pr: f64) -> [f64; 3] {
        let (kr, kb) = (from.kr, from.kb);
        let (r, b) = (y + 2.0 * (1.0 - kr) * pr, y + 2.0 * (1.0 - kb) * pb);
        let g = (y - kr * r - kb * b) / (1.0 - kr - kb);
        let (kr, kb) = (BT709.kr, BT709.kb);
        let y = kr * r + (1.0 - kr - kb) * g + kb * b;
        [y * 219.0, (b - y) / (2.0 * (1.0 - kb)) * 224.0, (r - y) / (2.0 * (1.0 - kr)) * 224.0]
    }
    let (luma, chroma) = if full_range { (255.0, 255.0) } else { (219.0, 224.0) };
    let (y, cb, cr) =
        (to709(from, 1.0 / luma, 0.0, 0.0), to709(from, 0.0, 1.0 / chroma, 0.0), to709(from, 0.0, 0.0, 1.0 / chroma));
    [[fx(y[0]), fx(cb[0]), fx(cr[0])], [fx(y[1]), fx(cb[1]), fx(cr[1])], [fx(y[2]), fx(cb[2]), fx(cr[2])]]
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
    let avx2 = has_avx2();
    // Callers convert in strips, so the scratch outlives the call.
    thread_local!(static SUMS: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) });
    SUMS.with_borrow_mut(|sums| {
        sums.resize(2 * (w + 2), 0);
        // Bands of rows, so the rows luma has just read are still in cache when chroma reads them.
        for top in (0..h).step_by(32) {
            let rows = 32.min(h - top);
            luma(&src[top * src_stride + first..], src_stride, (w, rows), &mut y[top * stride..], stride);
            for (r, out) in uv[top / 2 * stride..].chunks_mut(stride).take(rows / 2).enumerate() {
                let (a, b) = (&src[(top + 2 * r) * src_stride..], &src[(top + 2 * r + 1) * src_stride..]);
                chroma_row(a, b, first, &mut out[..w], sums, avx2);
            }
        }
    });
}

fn has_avx2() -> bool {
    #[cfg(target_arch = "x86_64")]
    return is_x86_feature_detected!("avx2");
    #[cfg(not(target_arch = "x86_64"))]
    false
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

/// One row of chroma samples from a pair of source rows; `first` and `sums` as in `chroma_swar`.
#[inline]
#[cfg_attr(not(target_arch = "x86_64"), allow(unused_variables))]
fn chroma_row(a: &[u8], b: &[u8], first: usize, out: &mut [u8], sums: &mut [u32], avx2: bool) {
    #[cfg(target_arch = "x86_64")]
    x86::chroma(a, b, first, out, sums, avx2);
    #[cfg(target_arch = "aarch64")]
    arm::chroma(a, b, first, out, sums);
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    chroma_swar(a, b, first, out, sums);
}

// SIMD kernels read the weights as i16, the colour sums (at most 8 * 255) as i16 as well.
const _: () = {
    let mut i = 1;
    while i < 3 {
        let mut j = 0;
        while j < 3 {
            assert!(FWD[i][j] >= i16::MIN as i32 && FWD[i][j] <= i16::MAX as i32);
            j += 1;
        }
        i += 1;
    }
};

/// After a SIMD kernel converted the first `done` samples of a row, the portable code takes the tail, starting one
/// pixel early so its first sample sees the same left neighbour.
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
fn finish(done: usize, a: &[u8], b: &[u8], first: usize, out: &mut [u8], sums: &mut [u32]) {
    if done == out.len() {
        return;
    }
    let at = if done > 0 { first + 4 * done - 4 } else { 0 };
    let (a, b, first, out) = if done > 0 { (&a[at..], &b[at..], 4, &mut out[done..]) } else { (a, b, first, out) };
    chroma_swar(a, b, first, out, sums);
}

/// Portable version of `chroma_row`, and what the SIMD ones must match bit for bit. The first four bytes of a row are the pixel
/// left of the first sample's column (that column itself when `first` is 0, which repeats it). Colour
/// channels sit two to a 16-bit lane of a 32-bit word, so adding whole pixels needs no unpacking:
/// a sum of 16 weights of 255 is 4080, and the mask lets the compiler use 16-bit multiplies.
/// `sums` is scratch of at least `2 * (w + 2)` words.
fn chroma_swar(a: &[u8], b: &[u8], first: usize, out: &mut [u8], sums: &mut [u32]) {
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

/// SSE2 (always there on x86_64) chroma: the same arithmetic as `chroma_swar`, 16-bit sums and `pmaddwd`
/// dot products, so the results are equal bit for bit.
#[cfg(target_arch = "x86_64")]
mod x86 {
    use super::FWD;
    use std::arch::x86_64::*;

    #[target_feature(enable = "sse2")]
    fn load(p: &[u8; 16]) -> __m128i {
        // SAFETY: a reference to 16 readable bytes; the load has no alignment requirement.
        unsafe { _mm_loadu_si128(p.as_ptr().cast()) }
    }

    /// Weights of one plane for two pixels laid out b, g, r, a (alpha weighs nothing).
    #[target_feature(enable = "sse2")]
    fn weights(row: usize) -> __m128i {
        let [r, g, b] = FWD[row].map(|v| v as i16);
        _mm_set_epi16(0, r, g, b, 0, r, g, b)
    }

    /// Four pixels from each row: the two samples' dot products, `[t0 t1 t2 t3]` per plane, where a
    /// sample's value is t0 + t1 (b and g, then r and the zero). `odd` carries the odd pixels of the
    /// group before, so it holds the left neighbour of the first sample.
    #[target_feature(enable = "sse2")]
    fn dots(a: &[u8; 16], b: &[u8; 16], odd: &mut __m128i, cb: __m128i, cr: __m128i) -> (__m128i, __m128i) {
        let z = _mm_setzero_si128();
        let lo = _mm_add_epi16(_mm_unpacklo_epi8(load(a), z), _mm_unpacklo_epi8(load(b), z));
        let hi = _mm_add_epi16(_mm_unpackhi_epi8(load(a), z), _mm_unpackhi_epi8(load(b), z));
        let (even, new) = (_mm_unpacklo_epi64(lo, hi), _mm_unpackhi_epi64(lo, hi));
        let left = _mm_unpacklo_epi64(_mm_srli_si128::<8>(*odd), new);
        *odd = new;
        let sum = _mm_add_epi16(_mm_add_epi16(even, even), _mm_add_epi16(new, left));
        (_mm_madd_epi16(sum, cb), _mm_madd_epi16(sum, cr))
    }

    /// [Cb0 Cb1 Cr0 Cr1] sums for two samples, from the dot products of `dots`.
    #[target_feature(enable = "sse2")]
    fn fold((t, u): (__m128i, __m128i)) -> __m128i {
        let (t, u) = (_mm_castsi128_ps(t), _mm_castsi128_ps(u));
        let (even, odd) = (_mm_shuffle_ps::<0x88>(t, u), _mm_shuffle_ps::<0xDD>(t, u));
        _mm_add_epi32(_mm_castps_si128(even), _mm_castps_si128(odd))
    }

    /// Vertical sum of the first pixel of both rows, which is the one left of the first sample's column, or that column itself when the rows start there.
    #[target_feature(enable = "sse2")]
    fn edge(a: &[u8], b: &[u8]) -> __m128i {
        let p = |s: &[u8]| {
            _mm_unpacklo_epi8(_mm_cvtsi32_si128(i32::from_le_bytes([s[0], s[1], s[2], s[3]])), _mm_setzero_si128())
        };
        _mm_add_epi16(p(a), p(b))
    }

    /// Converts the leading whole groups of 8 pixels of a row pair and returns how many pixels it did;
    /// the caller does the rest. Arguments as in `chroma_swar`.
    pub fn chroma(a: &[u8], b: &[u8], first: usize, out: &mut [u8], sums: &mut [u32], avx2: bool) {
        let done = if avx2 {
            // SAFETY: the caller detected AVX2.
            unsafe { chroma_avx2(a, b, first, out) }
        } else {
            // SAFETY: SSE2 is part of the x86_64 baseline.
            unsafe { chroma_sse2(a, b, first, out) }
        };
        super::finish(done, a, b, first, out, sums);
    }

    #[target_feature(enable = "sse2")]
    fn chroma_sse2(a: &[u8], b: &[u8], first: usize, out: &mut [u8]) -> usize {
        let groups = out.len() / 8;
        let (ca, cb_rows) = (a[first..].as_chunks::<32>().0, b[first..].as_chunks::<32>().0);
        let groups = groups.min(ca.len()).min(cb_rows.len());
        if groups == 0 {
            return 0;
        }
        let (wb, wr) = (weights(1), weights(2));
        // The pixel left of the first column (that column itself when `first` is 0), as the odd pixels of a group before.
        let mut odd = _mm_slli_si128::<8>(edge(a, b));
        let (rnd, bias) = (_mm_set1_epi32(1 << 18), _mm_set1_epi16(128));
        for ((ca, cb), out) in ca.iter().zip(cb_rows).zip(out.as_chunks_mut::<8>().0).take(groups) {
            let (a0, a1) = ca.split_at(16);
            let (b0, b1) = cb.split_at(16);
            let first = fold(dots(a0.try_into().unwrap(), b0.try_into().unwrap(), &mut odd, wb, wr));
            let second = fold(dots(a1.try_into().unwrap(), b1.try_into().unwrap(), &mut odd, wb, wr));
            let planes = |v: __m128i| _mm_srai_epi32::<19>(_mm_add_epi32(v, rnd));
            let packed = _mm_add_epi16(_mm_packs_epi32(planes(first), planes(second)), bias);
            // [Cb Cb Cr Cr] pairs to [Cb Cr Cb Cr]
            let packed = _mm_shufflehi_epi16::<0xD8>(_mm_shufflelo_epi16::<0xD8>(packed));
            *out = _mm_cvtsi128_si64(_mm_packus_epi16(packed, packed)).to_le_bytes();
        }
        8 * groups
    }
    #[target_feature(enable = "avx2")]
    fn load256(p: &[u8; 32]) -> __m256i {
        // SAFETY: a reference to 32 readable bytes; the load has no alignment requirement.
        unsafe { _mm256_loadu_si256(p.as_ptr().cast()) }
    }

    /// `dots` for 8 pixels; the two 128-bit lanes hold two samples each.
    #[target_feature(enable = "avx2")]
    fn dots256(a: &[u8; 32], b: &[u8; 32], odd: &mut __m256i, cb: __m256i, cr: __m256i) -> (__m256i, __m256i) {
        let z = _mm256_setzero_si256();
        let (va, vb) = (load256(a), load256(b));
        let lo = _mm256_add_epi16(_mm256_unpacklo_epi8(va, z), _mm256_unpacklo_epi8(vb, z));
        let hi = _mm256_add_epi16(_mm256_unpackhi_epi8(va, z), _mm256_unpackhi_epi8(vb, z));
        let (even, new) = (_mm256_unpacklo_epi64(lo, hi), _mm256_unpackhi_epi64(lo, hi));
        // The second lane's left neighbour is the first lane's last odd pixel.
        let prev = _mm256_permute2x128_si256::<0x21>(*odd, new);
        let left = _mm256_unpacklo_epi64(_mm256_srli_si256::<8>(prev), new);
        *odd = new;
        let sum = _mm256_add_epi16(_mm256_add_epi16(even, even), _mm256_add_epi16(new, left));
        (_mm256_madd_epi16(sum, cb), _mm256_madd_epi16(sum, cr))
    }

    /// 16 pixels per step. Arguments and result as in `chroma_sse2`.
    #[target_feature(enable = "avx2")]
    fn chroma_avx2(a: &[u8], b: &[u8], first: usize, out: &mut [u8]) -> usize {
        let groups = (out.len() / 16).min(a[first..].len() / 64).min(b[first..].len() / 64);
        if groups == 0 {
            return 0;
        }
        let (wb, wr) = (_mm256_broadcastsi128_si256(weights(1)), _mm256_broadcastsi128_si256(weights(2)));
        let mut odd = _mm256_inserti128_si256::<1>(_mm256_setzero_si256(), _mm_slli_si128::<8>(edge(a, b)));
        let (rnd, bias) = (_mm256_set1_epi32(1 << 18), _mm256_set1_epi16(128));
        let order = _mm256_set_epi32(0, 0, 0, 0, 5, 1, 4, 0);
        let (ca, cb) = (a[first..].as_chunks::<64>().0, b[first..].as_chunks::<64>().0);
        for ((ca, cb), out) in ca.iter().zip(cb).zip(out.as_chunks_mut::<16>().0).take(groups) {
            let (a0, a1) = ca.split_at(32);
            let (b0, b1) = cb.split_at(32);
            let (first, second) = (
                fold256(dots256(a0.try_into().unwrap(), b0.try_into().unwrap(), &mut odd, wb, wr)),
                fold256(dots256(a1.try_into().unwrap(), b1.try_into().unwrap(), &mut odd, wb, wr)),
            );
            let planes = |v: __m256i| _mm256_srai_epi32::<19>(_mm256_add_epi32(v, rnd));
            let packed = _mm256_add_epi16(_mm256_packs_epi32(planes(first), planes(second)), bias);
            let packed = _mm256_shufflehi_epi16::<0xD8>(_mm256_shufflelo_epi16::<0xD8>(packed));
            // Each lane holds every other pair of samples; put the pairs in order.
            let bytes = _mm256_permutevar8x32_epi32(_mm256_packus_epi16(packed, packed), order);
            let low = _mm256_castsi256_si128(bytes);
            *out = [_mm_cvtsi128_si64(low).to_le_bytes(), _mm_extract_epi64::<1>(low).to_le_bytes()]
                .concat()
                .try_into()
                .unwrap();
        }
        16 * groups
    }

    #[target_feature(enable = "avx2")]
    fn fold256((t, u): (__m256i, __m256i)) -> __m256i {
        let (t, u) = (_mm256_castsi256_ps(t), _mm256_castsi256_ps(u));
        let (even, odd) = (_mm256_shuffle_ps::<0x88>(t, u), _mm256_shuffle_ps::<0xDD>(t, u));
        _mm256_add_epi32(_mm256_castps_si256(even), _mm256_castps_si256(odd))
    }
}

/// NEON (baseline on aarch64) chroma: the same arithmetic as `chroma_swar` on 16-bit vertical sums, so the results
/// are equal bit for bit.
#[cfg(target_arch = "aarch64")]
mod arm {
    use super::FWD;
    use std::arch::aarch64::*;

    /// Rounded Cb (`ROW` 1) or Cr (2) minus 128 of four samples, from their b, g, r sums.
    #[target_feature(enable = "neon")]
    fn plane<const ROW: usize>([b, g, r]: [int16x4_t; 3]) -> int16x4_t {
        let w = FWD[ROW].map(|v| v as i16);
        let acc = vmlal_n_s16(vmlal_n_s16(vmull_n_s16(r, w[0]), g, w[1]), b, w[2]);
        // (x + 2^18) >> 19, as in the portable row.
        vmovn_s32(vrshrq_n_s32::<19>(acc))
    }

    pub fn chroma(a: &[u8], b: &[u8], first: usize, out: &mut [u8], sums: &mut [u32]) {
        // SAFETY: NEON is part of the aarch64 baseline.
        let done = unsafe { chroma_neon(a, b, first, out) };
        super::finish(done, a, b, first, out, sums);
    }

    /// Converts the leading whole groups of 8 pixels (4 samples) of a row pair and returns how many pixels it did.
    #[target_feature(enable = "neon")]
    fn chroma_neon(a: &[u8], b: &[u8], first: usize, out: &mut [u8]) -> usize {
        let (ca, cb) = (a[first..].as_chunks::<32>().0, b[first..].as_chunks::<32>().0);
        let groups = (out.len() / 8).min(ca.len()).min(cb.len());
        if groups == 0 {
            return 0;
        }
        // The pixel left of the first column (that column itself when `first` is 0), as lane 3 of the odd pixels before.
        let mut odd = [0, 1, 2].map(|c| vdup_n_u16(u16::from(a[c]) + u16::from(b[c])));
        for ((ca, cb), out) in ca.iter().zip(cb).zip(out.as_chunks_mut::<8>().0).take(groups) {
            // SAFETY: each chunk is 32 readable bytes, 8 pixels of b, g, r, a.
            let (pa, pb) = unsafe { (vld4_u8(ca.as_ptr()), vld4_u8(cb.as_ptr())) };
            let (pa, pb) = ([pa.0, pa.1, pa.2], [pb.0, pb.1, pb.2]);
            let mut sum = [vdup_n_s16(0); 3];
            for c in 0..3 {
                let v = vaddl_u8(pa[c], pb[c]);
                let (even, new) = (vget_low_u16(vuzp1q_u16(v, v)), vget_low_u16(vuzp2q_u16(v, v)));
                let left = vext_u16::<3>(odd[c], new);
                odd[c] = new;
                // Sample k: twice its own column, plus the columns either side.
                sum[c] = vreinterpret_s16_u16(vadd_u16(vadd_u16(even, even), vadd_u16(new, left)));
            }
            let (cb, cr) = (plane::<1>(sum), plane::<2>(sum));
            let packed = vqmovun_s16(vaddq_s16(vcombine_s16(vzip1_s16(cb, cr), vzip2_s16(cb, cr)), vdupq_n_s16(128)));
            // SAFETY: `out` is 8 writable bytes.
            unsafe { vst1_u8(out.as_mut_ptr(), packed) };
        }
        8 * groups
    }
}

/// Inverse weights, 16-bit fixed point, for converting YUV to RGB.
pub struct Inverse {
    /// The luma value that is black.
    black: i32,
    ys: i32,
    rv: i32,
    gu: i32,
    gv: i32,
    bu: i32,
}

impl Matrix {
    pub const fn inverse(self, full_range: bool) -> Inverse {
        let (kr, kb) = (self.kr, self.kb);
        let kg = 1.0 - kr - kb;
        let c = if full_range { 2.0 } else { 255.0 / 224.0 * 2.0 };
        Inverse {
            black: if full_range { 0 } else { 16 },
            ys: fx(if full_range { 1.0 } else { 255.0 / 219.0 }),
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
        let (ys, u, v) = ((y as i32 - self.black) * self.ys, u as i32 - 128, v as i32 - 128);
        let q = |x: i32| ((x + 32768) >> 16).clamp(0, 255) as u8;
        [q(ys + self.bu * u), q(ys - self.gu * u - self.gv * v), q(ys + self.rv * v)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bt601_to_709_keeps_grey_and_luma_scale() {
        let m = to_bt709(BT601, false);
        assert_eq!((m[0][0], m[1][0], m[2][0]), (65536, 0, 0));
    }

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
        let inv = BT709.inverse(false);
        for (b, g, r) in [(255, 255, 255), (0, 0, 0), (200, 40, 90), (10, 220, 30)] {
            let [y, u, v] = convert(b, g, r);
            let got = inv.bgr(y, u, v);
            for (a, e) in got.iter().zip([b, g, r]) {
                assert!(a.abs_diff(e) <= 3, "{got:?} vs {:?}", [b, g, r]);
            }
        }
    }

    /// The dispatched row (SIMD where there is one) must equal the portable one for every width, tail and edge.
    #[test]
    fn chroma_row_matches_the_portable_row() {
        let mut s = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s >> 24) as u8
        };
        for w in (1..=70).chain([1920, 1366]) {
            for first in [0, 4] {
                for fill in [None, Some(0u8), Some(255), Some(0x80)] {
                    let mut row = || {
                        (0..first + 4 * w)
                            .map(|i| match fill {
                                None => next(),
                                Some(v) => {
                                    if i % 8 < 4 {
                                        v
                                    } else {
                                        !v
                                    }
                                }
                            })
                            .collect::<Vec<u8>>()
                    };
                    let (a, b) = (row(), row());
                    let mut sums = vec![0u32; 2 * (w + 2)];
                    let (mut want, mut got) = (vec![0xA5; w], vec![0xA5; w]);
                    chroma_swar(&a, &b, first, &mut want, &mut sums);
                    chroma_row(&a, &b, first, &mut got, &mut sums, has_avx2());
                    assert_eq!(got, want, "width {w} first {first} fill {fill:?}");
                    #[cfg(target_arch = "x86_64")]
                    for avx2 in [false, true].into_iter().filter(|&v| !v || is_x86_feature_detected!("avx2")) {
                        got.fill(0xA5);
                        x86::chroma(&a, &b, first, &mut got, &mut sums, avx2);
                        assert_eq!(got, want, "width {w} first {first} fill {fill:?} avx2 {avx2}");
                    }
                }
            }
        }
    }

    /// Every row kernel (portable, SSE2, AVX2 here; NEON on aarch64) against the BT.709 definition in f64,
    /// for even widths that are and are not whole SIMD groups (2..=70, and 1366 and 1922 with a ragged tail), rows
    /// longer than a band, padded strides, and inputs of 0 and 255. Luma comes from the `yuv` crate, whose
    /// fixed-point approximation can be 1.12 steps off the exact value (tolerance 1.25); chroma has 16-bit weights and one rounding,
    /// so it stays within half a step plus the weight error. Measured worst: luma 1.12, chroma 0.50. The kernels also match each other bit for bit
    /// (`chroma_row_matches_the_portable_row`), so a difference here is a wrong formula, not a lane bug.
    #[test]
    fn nv12_rows_match_the_bt709_formula_for_any_width_and_extreme_input() {
        type Row = fn(&[u8], &[u8], usize, &mut [u8], &mut [u32]);
        let mut kernels: Vec<(&str, Row)> = vec![("portable", chroma_swar)];
        #[cfg(target_arch = "x86_64")]
        {
            kernels.push(("sse2", |a, b, f, o, s| x86::chroma(a, b, f, o, s, false)));
            if is_x86_feature_detected!("avx2") {
                kernels.push(("avx2", |a, b, f, o, s| x86::chroma(a, b, f, o, s, true)));
            }
        }
        #[cfg(target_arch = "aarch64")]
        kernels.push(("neon", |a, b, f, o, s| arm::chroma(a, b, f, o, s)));
        let mut s = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = move || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s >> 24) as u8
        };
        let (kr, kb) = (BT709.kr, BT709.kb);
        for w in (2..=70).step_by(2).chain([1366, 1922]) {
            for h in if w > 70 { vec![34] } else { vec![2, 4, 34] } {
                for left in [false, true] {
                    for fill in 0..4 {
                        let first = 4 * usize::from(left);
                        let stride = first + w * 4 + 2 * usize::from(next() % 4);
                        let src: Vec<u8> = (0..stride * h)
                            .map(|_| match fill {
                                0 => next(),
                                1 => [0, 255][usize::from(next() & 1)],
                                2 => 0,
                                _ => 255,
                            })
                            .collect();
                        // Channels of the pixel at `col` of source row `row`; column -1 is the real left neighbour or, at the picture's edge, column 0.
                        let px = |row: usize, col: isize| {
                            let col = (col.max(if left { -1 } else { 0 }) + isize::from(left)) as usize;
                            let p = &src[row * stride + col * 4..];
                            [f64::from(p[2]), f64::from(p[1]), f64::from(p[0])]
                        };
                        let luma = |[r, g, b]: [f64; 3]| kr * r + (1.0 - kr - kb) * g + kb * b;
                        let (mut y, mut uv) = (vec![0; w * h], vec![0; w * h / 2]);
                        bgra_to_nv12(&src, stride, (w, h), Planes { y: &mut y, uv: &mut uv, stride: w }, left);
                        let mut planes = vec![("dispatched", y.clone(), uv.clone())];
                        for &(name, kernel) in &kernels {
                            let mut kuv = vec![0; w * h / 2];
                            let mut sums = vec![0u32; 2 * (w + 2)];
                            for (r, out) in kuv.chunks_mut(w).enumerate() {
                                kernel(&src[2 * r * stride..], &src[(2 * r + 1) * stride..], first, out, &mut sums);
                            }
                            planes.push((name, y.clone(), kuv));
                        }
                        for (name, y, uv) in planes {
                            for row in 0..h {
                                for col in 0..w {
                                    let l = luma(px(row, col as isize));
                                    let want = 16.0 + 219.0 / 255.0 * l;
                                    let err = (f64::from(y[row * w + col]) - want).abs();
                                    assert!(
                                        err <= 1.25,
                                        "{name} w {w} h {h} left {left} fill {fill}: luma ({col},{row}) {} vs {want}",
                                        y[row * w + col]
                                    );
                                }
                            }
                            for r in 0..h / 2 {
                                for k in 0..w / 2 {
                                    let mut avg = [0.0; 3];
                                    for (dc, wt) in [(-1, 1.0), (0, 2.0), (1, 1.0)] {
                                        for row in [2 * r, 2 * r + 1] {
                                            let p = px(row, 2 * k as isize + dc);
                                            (0..3).for_each(|c| avg[c] += wt * p[c] / 8.0);
                                        }
                                    }
                                    let l = luma(avg);
                                    let want = [
                                        128.0 + 224.0 / 255.0 * (avg[2] - l) / (2.0 * (1.0 - kb)),
                                        128.0 + 224.0 / 255.0 * (avg[0] - l) / (2.0 * (1.0 - kr)),
                                    ];
                                    for (i, want) in want.into_iter().enumerate() {
                                        let got = f64::from(uv[r * w + 2 * k + i]);
                                        assert!(
                                            (got - want).abs() <= 0.52,
                                            "{name} w {w} h {h} left {left} fill {fill}: chroma ({k},{r}) plane {i} {got} vs {want}"
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
