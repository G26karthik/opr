//! The pure parts of the macOS backend. They are compiled on every host so that their tests run
//! everywhere, not only on the Mac that is missing from most developer machines.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use crate::{Error, Result, frame::Rect};

/// Rectangles beyond this many are replaced by their bounding box: converting a few large areas
/// is cheaper than keeping track of hundreds of small ones.
const MAX_DIRTY: usize = 16;

/// The size ScreenCaptureKit renders at. Its own scaler is free, so it gets the output size
/// whenever that keeps the aspect ratio (within 1 %); otherwise the compositor letterboxes.
pub fn capture_size(source: (u32, u32), output: (u32, u32)) -> (u32, u32) {
    let (a, b) = (source.0 as u64 * output.1 as u64, output.0 as u64 * source.1 as u64);
    if a.abs_diff(b) * 100 <= a { output } else { source }
}

/// A region in physical pixels as ScreenCaptureKit wants it: points, relative to the display.
pub fn region_points(r: Rect, scale: f64) -> (f64, f64, f64, f64) {
    (r.x as f64 / scale, r.y as f64 / scale, r.w as f64 / scale, r.h as f64 / scale)
}

/// A frame in points as physical pixels, at least 2 x 2.
pub fn pixels(points: (f64, f64), scale: f64) -> (u32, u32) {
    let px = |p: f64| ((p * scale).round() as u32).max(2);
    (px(points.0), px(points.1))
}

/// The part of a frame that a dirty rectangle (x, y, w, h in pixels) covers, rounded outwards.
pub fn dirty_rect(x: f64, y: f64, w: f64, h: f64, frame: (u32, u32)) -> Option<Rect> {
    let (x0, y0) = (x.floor().max(0.0), y.floor().max(0.0));
    let (x1, y1) = ((x + w).ceil().min(frame.0 as f64), (y + h).ceil().min(frame.1 as f64));
    (x1 > x0 && y1 > y0).then_some(Rect { x: x0 as i32, y: y0 as i32, w: (x1 - x0) as u32, h: (y1 - y0) as u32 })
}

/// Adds the regions of a newer frame to those of the frames the consumer has not seen yet.
/// `None` means that everything may have changed.
pub fn merge_dirty(seen: &mut Option<Vec<Rect>>, new: Option<Vec<Rect>>) {
    match (seen.as_mut(), new) {
        (Some(rects), Some(new)) => {
            rects.extend(new);
            if rects.len() > MAX_DIRTY {
                *rects = vec![bounds(rects)];
            }
        }
        _ => *seen = None,
    }
}

fn bounds(rects: &[Rect]) -> Rect {
    let x0 = rects.iter().map(|r| r.x).min().unwrap_or(0);
    let y0 = rects.iter().map(|r| r.y).min().unwrap_or(0);
    let x1 = rects.iter().map(|r| r.x + r.w as i32).max().unwrap_or(0);
    let y1 = rects.iter().map(|r| r.y + r.h as i32).max().unwrap_or(0);
    Rect { x: x0, y: y0, w: (x1 - x0) as u32, h: (y1 - y0) as u32 }
}

/// Rewrites length-prefixed NAL units (AVCC, what VideoToolbox produces) as Annex B start codes.
pub fn avcc_to_annexb(avcc: &[u8], length_size: usize, out: &mut Vec<u8>) -> Result<()> {
    let malformed = || Error::platform("Encoding video", "malformed H.264 sample");
    if !(1..=4).contains(&length_size) {
        return Err(malformed());
    }
    let mut rest = avcc;
    while !rest.is_empty() {
        let (prefix, tail) = rest.split_at_checked(length_size).ok_or_else(malformed)?;
        let len = prefix.iter().fold(0, |n, &b| n << 8 | b as usize);
        let (nal, tail) = tail.split_at_checked(len).filter(|_| len > 0).ok_or_else(malformed)?;
        out.extend([0, 0, 0, 1]);
        out.extend(nal);
        rest = tail;
    }
    Ok(())
}

/// Appends SPS and PPS as Annex B, which key frames carry in band.
pub fn push_parameter_sets(sets: &[&[u8]], out: &mut Vec<u8>) {
    for set in sets {
        out.extend([0, 0, 0, 1]);
        out.extend(*set);
    }
}

/// VideoToolbox's 0..=1 quality for an H.264 quantiser, for encoders without a per-frame quantiser.
/// The slope is what the Media Foundation encoders showed (docs/research/windows.md: quality 50 is
/// QP 30, 90 is QP 19); VideoToolbox itself has not been measured.
pub fn qp_to_quality(qp: u8) -> f32 {
    ((46.0 - qp as f32) / 32.0).clamp(0.0, 1.0)
}

/// Nanoseconds of a Core Media time.
pub fn cm_nanos(value: i64, timescale: i32) -> i64 {
    (value as i128 * 1_000_000_000 / timescale as i128) as i64
}

/// Interleaved stereo from audio buffers of `(channels, samples)`: one interleaved buffer, or
/// one buffer per channel (what ScreenCaptureKit delivers). Mono is doubled, extra channels dropped.
pub fn interleave_stereo(buffers: &[(usize, &[f32])], out: &mut Vec<f32>) {
    let mut channels = buffers.iter().flat_map(|&(n, data)| (0..n).map(move |c| (data, c, n)));
    let Some(left) = channels.next() else { return };
    let right = channels.next().unwrap_or(left);
    let frames = (left.0.len() / left.2).min(right.0.len() / right.2);
    for i in 0..frames {
        out.extend([left.0[i * left.2 + left.1], right.0[i * right.2 + right.1]]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn rect(x: i32, y: i32, w: u32, h: u32) -> Rect {
        Rect { x, y, w, h }
    }

    #[test]
    fn capture_scales_to_the_output_only_when_the_aspect_holds() {
        assert_eq!(capture_size((3024, 1964), (1512, 982)), (1512, 982));
        assert_eq!(capture_size((1001, 701), (1002, 702)), (1002, 702));
        assert_eq!(capture_size((3, 3), (4, 4)), (4, 4));
        assert_eq!(capture_size((1000, 500), (1000, 1000)), (1000, 500));
    }

    #[test]
    fn regions_and_windows_convert_between_points_and_pixels() {
        assert_eq!(region_points(rect(200, 100, 1000, 600), 2.0), (100.0, 50.0, 500.0, 300.0));
        assert_eq!(pixels((800.5, 600.0), 2.0), (1601, 1200));
        assert_eq!(pixels((0.0, 1.0), 1.0), (2, 2));
    }

    #[test]
    fn dirty_rectangles_round_outwards_and_stay_inside_the_frame() {
        assert_eq!(dirty_rect(10.4, 20.5, 5.2, 3.0, (100, 100)), Some(rect(10, 20, 6, 4)));
        assert_eq!(dirty_rect(-5.0, 90.0, 20.0, 20.0, (100, 100)), Some(rect(0, 90, 15, 10)));
        assert_eq!(dirty_rect(100.0, 0.0, 5.0, 5.0, (100, 100)), None);
        assert_eq!(dirty_rect(5.0, 5.0, 0.0, 5.0, (100, 100)), None);
    }

    #[test]
    fn dirty_rectangles_of_skipped_frames_accumulate() {
        let mut seen = Some(vec![]);
        merge_dirty(&mut seen, Some(vec![rect(0, 0, 10, 10)]));
        merge_dirty(&mut seen, Some(vec![rect(50, 50, 10, 10)]));
        assert_eq!(seen, Some(vec![rect(0, 0, 10, 10), rect(50, 50, 10, 10)]));
        merge_dirty(&mut seen, Some((0..20).map(|i| rect(i, 100 + i, 1, 1)).collect()));
        assert_eq!(seen, Some(vec![rect(0, 0, 60, 120)]));
        merge_dirty(&mut seen, None);
        assert_eq!(seen, None);
        merge_dirty(&mut seen, Some(vec![]));
        assert_eq!(seen, None, "unknown stays unknown until the consumer has seen the frame");
    }

    #[test]
    fn avcc_becomes_annex_b() {
        let mut out = vec![];
        avcc_to_annexb(&[0, 0, 0, 2, 0x65, 0x88, 0, 0, 0, 1, 0x41], 4, &mut out).unwrap();
        assert_eq!(out, [0, 0, 0, 1, 0x65, 0x88, 0, 0, 0, 1, 0x41]);
        out.clear();
        avcc_to_annexb(&[0, 1, 0x41, 0, 2, 0x42, 0x43], 2, &mut out).unwrap();
        assert_eq!(out, [0, 0, 0, 1, 0x41, 0, 0, 0, 1, 0x42, 0x43]);
    }

    #[test]
    fn damaged_avcc_is_an_error_not_a_panic() {
        for bad in [&[0, 0, 0, 5, 1, 2][..], &[0, 0, 0][..], &[0, 0, 0, 0][..]] {
            assert!(avcc_to_annexb(bad, 4, &mut vec![]).is_err(), "{bad:?}");
        }
        assert!(avcc_to_annexb(&[1, 2], 0, &mut vec![]).is_err());
        assert!(avcc_to_annexb(&[], 4, &mut vec![]).is_ok());
    }

    #[test]
    fn parameter_sets_come_first() {
        let mut out = vec![];
        push_parameter_sets(&[&[0x67, 1], &[0x68]], &mut out);
        assert_eq!(out, [0, 0, 0, 1, 0x67, 1, 0, 0, 0, 1, 0x68]);
    }

    #[test]
    fn quantiser_maps_onto_the_quality_scale() {
        assert_eq!(qp_to_quality(30), 0.5);
        assert_eq!((qp_to_quality(0), qp_to_quality(51)), (1.0, 0.0));
        assert!(qp_to_quality(20) > qp_to_quality(26));
    }

    #[test]
    fn core_media_time_is_nanoseconds() {
        assert_eq!(cm_nanos(3, 1), 3_000_000_000);
        assert_eq!(cm_nanos(48_000, 48_000), 1_000_000_000);
        assert_eq!(cm_nanos(i64::MAX / 2, 1_000_000_000), i64::MAX / 2);
    }

    #[test]
    fn audio_layouts_become_interleaved_stereo() {
        let mut out = vec![];
        interleave_stereo(&[(1, &[1.0, 2.0]), (1, &[10.0, 20.0])], &mut out);
        assert_eq!(out, [1.0, 10.0, 2.0, 20.0]);
        out.clear();
        interleave_stereo(&[(2, &[1.0, 10.0, 2.0, 20.0])], &mut out);
        assert_eq!(out, [1.0, 10.0, 2.0, 20.0]);
        out.clear();
        interleave_stereo(&[(1, &[1.0, 2.0])], &mut out);
        assert_eq!(out, [1.0, 1.0, 2.0, 2.0]);
        out.clear();
        interleave_stereo(&[(3, &[1.0, 2.0, 3.0, 4.0, 5.0, 6.0])], &mut out);
        assert_eq!(out, [1.0, 2.0, 4.0, 5.0]);
        out.clear();
        interleave_stereo(&[], &mut out);
        assert!(out.is_empty());
    }
}
