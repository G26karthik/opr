//! Temporal noise reduction for the camera sprite.
//!
//! Webcam noise is new in every picture, so the encoder spends bits on it and re-codes it each frame.
//! Each pixel is blended with the same pixel of the previous filtered picture; the weight of the old
//! picture falls to zero as the difference approaches [`THRESHOLD`], so anything that moves is shown
//! as it is, with no trail. Integer math, one pass, and only the small sprite is touched.

/// The per-channel difference that still counts as noise. Edges and faces that move differ by more.
const THRESHOLD: u16 = 16;
/// Weight of the old picture, out of 256, where nothing changed. 3/4 leaves about 0.38 of the noise amplitude.
const KEEP: u16 = 192;

/// Blends the opaque BGRA picture `cur` with `prev` in place and stores the result in `prev`.
/// A `prev` of another size (first picture, new sprite size) is replaced by `cur`.
pub(super) fn filter(cur: &mut [u8], prev: &mut Vec<u8>) {
    if prev.len() != cur.len() {
        prev.clear();
        prev.extend_from_slice(cur);
        return;
    }
    // Per byte, with no cross-channel step, so the compiler turns this into 16 bytes at a time. Alpha is
    // 255 in both pictures and stays 255. A channel that differs by 16 or more is left alone, so a
    // moving edge cannot tint by more than the threshold.
    for (c, p) in cur.iter_mut().zip(prev.iter_mut()) {
        let keep = THRESHOLD.saturating_sub(c.abs_diff(*p) as u16) * (KEEP / THRESHOLD);
        let v = ((*c as u16 * (256 - keep) + *p as u16 * keep + 128) >> 8) as u8;
        (*c, *p) = (v, v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic noise of about +-`amp`.
    fn noisy(clean: &[u8], seed: &mut u32, amp: i32) -> Vec<u8> {
        clean
            .iter()
            .enumerate()
            .map(|(i, &v)| {
                *seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                if i % 4 == 3 { v } else { (v as i32 + (*seed >> 24) as i32 % (2 * amp + 1) - amp).clamp(0, 255) as u8 }
            })
            .collect()
    }

    fn error(a: &[u8], b: &[u8]) -> f64 {
        let n = a.chunks(4).count() * 3;
        a.chunks(4).zip(b.chunks(4)).map(|(a, b)| (0..3).map(|i| a[i].abs_diff(b[i]) as f64).sum::<f64>()).sum::<f64>()
            / n as f64
    }

    #[test]
    fn static_noisy_input_converges_toward_the_clean_picture() {
        let clean: Vec<u8> = (0..64 * 64).flat_map(|i| [(i % 64 * 3) as u8, 100, (i / 64 * 3) as u8, 255]).collect();
        let (mut seed, mut prev) = (7, Vec::new());
        let mut last = (0.0, 0.0);
        for _ in 0..30 {
            let mut cur = noisy(&clean, &mut seed, 6);
            let raw = error(&cur, &clean);
            filter(&mut cur, &mut prev);
            last = (raw, error(&cur, &clean));
        }
        assert!(last.1 < last.0 * 0.6, "noise {} -> {}", last.0, last.1);
    }

    #[test]
    fn a_moving_edge_is_not_smeared() {
        // A step of 60 levels moves right by 4 pixels per picture.
        let picture = |edge: usize| -> Vec<u8> {
            (0..32 * 8).flat_map(|i| [if i % 32 < edge { 200 } else { 140 }; 3].into_iter().chain([255])).collect()
        };
        let mut prev = Vec::new();
        for edge in [8, 12, 16] {
            let mut cur = picture(edge);
            filter(&mut cur, &mut prev);
            // Pixels the edge just crossed, and the whole picture, are exactly what the camera showed.
            assert_eq!(cur, picture(edge), "edge at {edge}");
        }
    }
}
