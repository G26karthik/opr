//! The pure parts of the macOS backend. They are compiled on every host so that their tests run
//! everywhere, not only on the Mac that is missing from most developer machines.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use crate::{Error, Result, frame::Rect, platform::Display};

/// The size ScreenCaptureKit renders at. Its own scaler is free, so it gets the output size
/// whenever that keeps the aspect ratio (within 1 %); otherwise the compositor letterboxes.
pub fn capture_size(source: (u32, u32), output: (u32, u32)) -> (u32, u32) {
    let (a, b) = (source.0 as u64 * output.1 as u64, output.0 as u64 * source.1 as u64);
    if a.abs_diff(b) * 100 <= a { output } else { source }
}

/// Whether ScreenCaptureKit can deliver the encoder's own picture: NV12 (420v, BT.709, the format the compression
/// session is created for) at exactly the output size, so that no pass is left to convert or scale. Anything else
/// (the compositor's letterbox, odd sizes that 4:2:0 cannot hold) keeps the BGRA path.
pub fn surface_capture(capture: (u32, u32), output: (u32, u32)) -> bool {
    capture == output && output.0.is_multiple_of(2) && output.1.is_multiple_of(2)
}

/// Frames ScreenCaptureKit may keep for us in surface mode: the ones the encoder holds, the newest picture kept for
/// repeats and overlays, one being filled and one of slack; its limits are 3 and 8.
pub fn queue_depth(in_flight: usize) -> isize {
    (in_flight as isize + 3).clamp(3, 8)
}

/// What a frame needs on its way to the encoder.
#[derive(Debug, PartialEq, Eq)]
pub enum Route {
    /// The capture surface goes to the encoder as it is.
    Direct,
    /// The surface is copied into the canvas, layers are blended and the canvas is encoded.
    Overlay,
}

pub fn route(has_layers: bool) -> Route {
    if has_layers { Route::Overlay } else { Route::Direct }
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

/// Most changed rectangles kept between two reads; more count as the whole picture, as on Windows.
const MAX_DAMAGE: usize = 64;

/// A rectangle (x, y, w, h) that ScreenCaptureKit lists as changed, rounded outwards and cut to the picture. They are
/// in the picture's pixels, measured on a hosted Mac. `None` when nothing of it lies inside, or it is not a number.
pub fn damage_rect((x, y, w, h): (f64, f64, f64, f64), size: (u32, u32)) -> Option<Rect> {
    let edge = |p: f64, max: u32| p.clamp(0.0, max as f64);
    let (x0, x1) = (edge(x, size.0).floor(), edge(x + w, size.0).ceil());
    let (y0, y1) = (edge(y, size.1).floor(), edge(y + h, size.1).ceil());
    (x1 > x0 && y1 > y0).then_some(Rect { x: x0 as i32, y: y0 as i32, w: (x1 - x0) as u32, h: (y1 - y0) as u32 })
}

/// Adds one frame's changed rectangles to those that built up since the last read, so that frames which
/// ScreenCaptureKit coalesced lose none. No rectangles (a frame that lists none, or none that is readable) or more
/// than `MAX_DAMAGE` in all make the whole picture count as changed; empty `rects` then means all of it.
pub fn add_damage(rects: &mut Vec<Rect>, whole: &mut bool, new: &[Rect]) {
    *whole |= new.is_empty() || rects.len() + new.len() > MAX_DAMAGE;
    if *whole {
        rects.clear();
    } else {
        rects.extend_from_slice(new);
    }
}

/// What the floating camera bubble needs to place itself: the scale of the display that holds the middle of the
/// recorded area, and the height of the main display in points (AppKit counts up from its bottom edge).
// shortcut: displays of different scales share one pixel space in which their rectangles can overlap; the first
// that holds the centre wins. Upgrade when a desktop with mixed scales has been tried.
pub fn placement(displays: &[Display], area: Rect) -> (f64, f64) {
    let (cx, cy) = (area.x + area.w as i32 / 2, area.y + area.h as i32 / 2);
    let holds = |d: &&Display| {
        (d.rect.x..d.rect.x + d.rect.w as i32).contains(&cx) && (d.rect.y..d.rect.y + d.rect.h as i32).contains(&cy)
    };
    let main = displays.iter().find(|d| d.primary);
    let scale = displays.iter().find(holds).or(main).map_or(1.0, |d| d.scale as f64);
    (scale, main.map_or(0.0, |d| d.rect.h as f64 / d.scale as f64))
}

/// The AppKit origin, in points, of a sprite of `size` pixels whose top left corner lies at `top_left` pixels of the
/// desktop. `main` is the height of the main display in points.
pub fn to_appkit(top_left: (i32, i32), size: (u32, u32), scale: f64, main: f64) -> (f64, f64) {
    (top_left.0 as f64 / scale, main - (top_left.1 as f64 + size.1 as f64) / scale)
}

/// The inverse of [`to_appkit`]: the top left corner in desktop pixels.
pub fn from_appkit(origin: (f64, f64), size: (u32, u32), scale: f64, main: f64) -> (f64, f64) {
    (origin.0 * scale, (main - origin.1) * scale - size.1 as f64)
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
/// Measured on an M2 with scrolling text and a moving picture, which agreed (docs/dev/research/macos-linux.md).
pub fn qp_to_quality(qp: u8) -> f32 {
    const MEASURED: [(u8, f32); 10] = [
        (10, 0.9),
        (17, 0.81),
        (21, 0.75),
        (24, 0.69),
        (27, 0.62),
        (30, 0.56),
        (33, 0.5),
        (37, 0.4),
        (40, 0.3),
        (44, 0.2),
    ];
    super::setting_for(&MEASURED, qp)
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
    fn surfaces_need_the_exact_even_output_size() {
        assert!(surface_capture((1920, 1080), (1920, 1080)));
        assert!(!surface_capture((2560, 1440), (1920, 1080)), "scaling stays with the BGRA path");
        assert!(!surface_capture((1921, 1080), (1921, 1080)), "4:2:0 cannot hold an odd width");
        assert!(!surface_capture((1920, 1079), (1920, 1079)));
    }

    #[test]
    fn queue_depth_covers_the_encoder_and_stays_in_the_stream_limits() {
        assert_eq!(queue_depth(3), 6);
        assert_eq!(queue_depth(0), 3);
        assert_eq!(queue_depth(100), 8);
    }

    #[test]
    fn only_layerless_frames_are_zero_copy() {
        assert_eq!(route(false), Route::Direct);
        assert_eq!(route(true), Route::Overlay);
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
    fn damage_is_rounded_outwards_and_cut_to_the_picture() {
        assert_eq!(damage_rect((10.4, 20.5, 5.0, 2.0), (100, 50)), Some(rect(10, 20, 6, 3)));
        assert_eq!(damage_rect((-5.0, -5.0, 10.0, 10.0), (100, 50)), Some(rect(0, 0, 5, 5)));
        assert_eq!(damage_rect((90.0, 40.0, 50.0, 50.0), (100, 50)), Some(rect(90, 40, 10, 10)));
        assert_eq!(damage_rect((100.0, 0.0, 5.0, 5.0), (100, 50)), None, "outside");
        assert_eq!(damage_rect((1.0, 1.0, 0.0, 4.0), (100, 50)), None, "empty");
        assert_eq!(damage_rect((f64::NAN, 0.0, 5.0, 5.0), (100, 50)), None);
        // As listed on a hosted Mac: a window in a picture scaled to half, and the empty rectangle of the first frame.
        assert_eq!(damage_rect((16.0, 48.5, 480.0, 270.0), (512, 384)), Some(rect(16, 48, 480, 271)));
        assert_eq!(damage_rect((0.0, 0.0, 0.0, 0.0), (512, 384)), None);
    }

    #[test]
    fn damage_adds_up_between_reads_and_gives_way_to_the_whole_picture() {
        let (mut rects, mut whole) = (vec![], false);
        add_damage(&mut rects, &mut whole, &[rect(0, 0, 1, 1)]);
        add_damage(&mut rects, &mut whole, &[rect(5, 5, 1, 1), rect(7, 7, 1, 1)]);
        assert_eq!((rects.len(), whole), (3, false));
        // A frame without rectangles: all of it, and later frames do not narrow that again.
        add_damage(&mut rects, &mut whole, &[]);
        add_damage(&mut rects, &mut whole, &[rect(0, 0, 1, 1)]);
        assert_eq!((rects.len(), whole), (0, true));
        // The limit: 64 are kept, one more is all of it.
        let (mut rects, mut whole) = (vec![], false);
        add_damage(&mut rects, &mut whole, &[rect(0, 0, 1, 1); 64]);
        assert_eq!((rects.len(), whole), (64, false));
        add_damage(&mut rects, &mut whole, &[rect(0, 0, 1, 1)]);
        assert_eq!((rects.len(), whole), (0, true));
    }

    #[test]
    fn the_bubble_is_placed_from_the_top_left_of_pixels_to_the_bottom_left_of_points() {
        // A Retina display 600 points tall: the sprite's bottom edge is 200 px (100 points) from the top.
        assert_eq!(to_appkit((200, 100), (100, 100), 2.0, 600.0), (100.0, 500.0));
        assert_eq!(from_appkit((100.0, 500.0), (100, 100), 2.0, 600.0), (200.0, 100.0));
        // A display above the main one has negative pixel rows and AppKit coordinates beyond the main display's height.
        assert_eq!(to_appkit((0, -1200), (100, 100), 2.0, 600.0), (0.0, 1150.0));
    }

    #[test]
    fn the_bubble_takes_the_scale_of_the_display_with_the_area_and_the_height_of_the_main_one() {
        let display = |id: &str, x, scale, primary| Display {
            id: id.into(),
            name: id.into(),
            rect: rect(x, 0, 2000, 1200),
            scale,
            primary,
        };
        let displays = [display("a", 0, 2.0, true), display("b", 2000, 1.0, false)];
        assert_eq!(placement(&displays, rect(2100, 100, 800, 600)), (1.0, 600.0));
        assert_eq!(placement(&displays, rect(100, 100, 800, 600)), (2.0, 600.0));
        assert_eq!(placement(&displays, rect(9000, 0, 10, 10)), (2.0, 600.0), "the main display, when none holds it");
        assert_eq!(placement(&[], rect(0, 0, 10, 10)), (1.0, 0.0));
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
        assert_eq!(qp_to_quality(30), 0.56);
        assert!((qp_to_quality(28) - 0.6).abs() < 0.001, "between two measured points");
        assert_eq!((qp_to_quality(0), qp_to_quality(51)), (0.9, 0.2));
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
