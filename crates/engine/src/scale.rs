//! Separable resampling with 8.8 fixed-point weights: area average when shrinking, bilinear
//! when growing. The vertical pass runs first on whole rows, which the compiler vectorises,
//! so the horizontal pass only sees one row per output row.

use std::ops::Range;

/// For every output sample the run of source samples it blends, and their weights (sum 256).
pub struct Taps {
    /// Weights per output sample; shorter runs are padded with zeros so that loops have fixed length.
    n: usize,
    /// First and end source sample of each output sample.
    spans: Vec<(u32, u32)>,
    weights: Vec<u16>,
}

impl Taps {
    /// Maps the source interval `lo..lo + len` onto `dst` samples, clamped to `0..max`.
    /// `flip` mirrors the result.
    pub fn new(lo: f64, len: f64, dst: usize, max: usize, flip: bool) -> Self {
        let scale = len / dst as f64;
        let last = max as i64 - 1;
        // The longest run, so that exact ratios such as 2:1 do not carry a zero tap.
        let n = if scale > 1.0 {
            (0..dst)
                .map(|i| ((lo + (i + 1) as f64 * scale).ceil() - (lo + i as f64 * scale).floor()) as usize)
                .max()
                .unwrap_or(2)
        } else {
            2
        };
        let mut taps = Self { n, spans: Vec::with_capacity(dst), weights: Vec::with_capacity(dst * n) };
        let mut run: Vec<(i64, f64)> = Vec::with_capacity(n);
        for out in 0..dst {
            let i = if flip { dst - 1 - out } else { out };
            run.clear();
            if scale > 1.0 {
                let (a, b) = (lo + i as f64 * scale, lo + (i + 1) as f64 * scale);
                for j in a.floor() as i64..b.ceil() as i64 {
                    run.push((j, b.min(j as f64 + 1.0) - a.max(j as f64)));
                }
            } else {
                let c = lo + (i as f64 + 0.5) * scale - 0.5;
                let j = c.floor();
                run.extend([(j as i64, 1.0 - (c - j)), (j as i64 + 1, c - j)]);
            }
            run.iter_mut().for_each(|r| r.0 = r.0.clamp(0, last));
            taps.push(&run);
        }
        taps
    }

    fn push(&mut self, run: &[(i64, f64)]) {
        let first = run.iter().map(|r| r.0).min().unwrap();
        let end = run.iter().map(|r| r.0).max().unwrap() + 1;
        let total: f64 = run.iter().map(|r| r.1).sum();
        let at = self.weights.len();
        self.weights.resize(at + self.n, 0);
        let w = &mut self.weights[at..];
        for &(j, c) in run {
            w[(j - first) as usize] += (c / total * 256.0).round() as u16;
        }
        // The weights must add up to exactly 256 so that flat colours stay flat.
        let sum: i32 = w.iter().map(|&v| v as i32).sum();
        let heaviest = (0..w.len()).max_by_key(|&k| w[k]).unwrap();
        w[heaviest] = (w[heaviest] as i32 + 256 - sum) as u16;
        self.spans.push((first as u32, end as u32));
    }

    fn weights(&self, i: usize) -> &[u16] {
        &self.weights[i * self.n..][..self.n]
    }

    /// The source samples that the output samples `out` read.
    pub fn footprint(&self, out: Range<usize>) -> Range<usize> {
        let spans = &self.spans[out];
        let lo = spans.iter().map(|s| s.0).min().unwrap_or(0);
        lo as usize..spans.iter().map(|s| s.1).max().unwrap_or(0) as usize
    }

    /// The output samples that read any source sample in `src`. Needs taps that are not flipped.
    pub fn influenced(&self, src: Range<usize>) -> Range<usize> {
        let (s, e) = (src.start as u32, src.end as u32);
        let a = self.spans.partition_point(|t| t.1 <= s);
        let b = self.spans.partition_point(|t| t.0 < e);
        a..b.max(a)
    }
}

/// Reusable working memory of [`resample`].
#[derive(Default)]
pub struct Scratch {
    acc: Vec<u16>,
    row: Vec<u8>,
}

/// Resamples the output samples `cols` x `rows` of the `C`-channel image `src` into `out`, whose
/// rows hold `cols.len() * C` bytes.
pub fn resample<const C: usize>(
    src: &[u8],
    stride: usize,
    (tx, ty): (&Taps, &Taps),
    cols: Range<usize>,
    rows: Range<usize>,
    out: &mut [u8],
    scratch: &mut Scratch,
) {
    let foot = tx.footprint(cols.clone());
    let n = foot.len() * C;
    scratch.acc.resize(n, 0);
    // The zero tail lets padded taps read past the last real sample.
    scratch.row.resize(n + (tx.n - 1) * C, 0);
    let Scratch { acc, row } = scratch;
    for (oy, dst) in rows.zip(out.chunks_exact_mut(cols.len() * C)) {
        vertical(src, stride, foot.start * C, ty, oy, acc);
        for (r, &a) in row.iter_mut().zip(acc.iter()) {
            *r = ((a + 128) >> 8) as u8;
        }
        horizontal::<C>(tx, cols.clone(), foot.start, row, dst);
    }
}

/// Blends the source rows of output row `oy`, starting at byte `from` of each, into `acc`.
fn vertical(src: &[u8], stride: usize, from: usize, ty: &Taps, oy: usize, acc: &mut [u16]) {
    acc.fill(0);
    let (first, end) = ty.spans[oy];
    for (j, &w) in (first as usize..end as usize).zip(ty.weights(oy)) {
        let line = &src[j * stride + from..][..acc.len()];
        for (a, &p) in acc.iter_mut().zip(line) {
            *a += w * p as u16;
        }
    }
}

/// Blends the samples of one row, already reduced to bytes, into the output samples `cols`.
fn horizontal<const C: usize>(tx: &Taps, cols: Range<usize>, base: usize, row: &[u8], dst: &mut [u8]) {
    let spans = &tx.spans[cols.clone()];
    let weights = tx.weights[cols.start * tx.n..cols.end * tx.n].chunks_exact(tx.n);
    for ((&(first, _), ws), px) in spans.iter().zip(weights).zip(dst.as_chunks_mut::<C>().0) {
        let at = (first as usize - base) * C;
        let mut sum = [0u16; C];
        for (&w, p) in ws.iter().zip(row[at..][..tx.n * C].as_chunks::<C>().0) {
            for c in 0..C {
                sum[c] += w * p[c] as u16;
            }
        }
        *px = sum.map(|s| ((s + 128) >> 8) as u8);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(src: &[u8], (sw, sh): (usize, usize), (dw, dh): (usize, usize), flip: bool) -> Vec<u8> {
        let (tx, ty) = (Taps::new(0.0, sw as f64, dw, sw, flip), Taps::new(0.0, sh as f64, dh, sh, false));
        let mut out = vec![0; dw * dh];
        resample::<1>(src, sw, (&tx, &ty), 0..dw, 0..dh, &mut out, &mut Scratch::default());
        out
    }

    #[test]
    fn flat_stays_flat_and_two_to_one_averages() {
        for (s, d) in [((7, 5), (3, 2)), ((3, 2), (9, 7)), ((8, 8), (3, 5))] {
            assert!(run(&vec![255; s.0 * s.1], s, d, false).iter().all(|&v| v == 255), "{s:?} -> {d:?}");
        }
        assert_eq!(run(&[0, 100, 200, 100], (4, 1), (2, 1), false), [50, 150]);
        assert_eq!(run(&[0, 100, 200, 100], (4, 1), (2, 1), true), [150, 50]);
    }

    #[test]
    fn influenced_outputs_are_exactly_those_that_read_the_source() {
        for (s, d) in [(100, 37), (37, 100), (64, 64)] {
            let t = Taps::new(0.0, s as f64, d, s, false);
            for src in [0..1, 10..20, s - 1..s, 0..s] {
                let want: Vec<usize> = (0..d).filter(|&i| t.footprint(i..i + 1).any(|j| src.contains(&j))).collect();
                let got = t.influenced(src.clone());
                assert_eq!((want[0], want[want.len() - 1] + 1), (got.start, got.end), "{s}->{d} {src:?}");
            }
        }
    }
}
