//! The camera bubble choices of the main window, expressed as edits of a `CameraLayout`.

use opr_engine::camera::{CameraLayout, Shape};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Circle,
    Rounded,
    Square,
    Rectangle,
    Oval,
    Drawn,
    Svg,
    Frame,
}

/// Tiles of the picker, in display order; the index is what the user interface sends.
pub const CHOICES: [Choice; 8] = [
    Choice::Circle,
    Choice::Rounded,
    Choice::Square,
    Choice::Rectangle,
    Choice::Oval,
    Choice::Drawn,
    Choice::Svg,
    Choice::Frame,
];

/// A freehand outline keeps this many points at most, which is plenty for a smooth curve.
const MAX_POINTS: usize = 96;

/// Applies a built-in shape. The drawn, SVG and frame choices come with their own data and use
/// `outline`, `svg` and `frame`.
pub fn set(layout: &mut CameraLayout, choice: Choice) {
    let (shape, aspect) = match choice {
        Choice::Circle => (Shape::Ellipse, 1.0),
        Choice::Rounded => (Shape::Rect { radius: 0.25 }, 1.0),
        Choice::Square => (Shape::Rect { radius: 0.0 }, 1.0),
        Choice::Rectangle => (Shape::Rect { radius: 0.06 }, 16.0 / 9.0),
        Choice::Oval => (Shape::Ellipse, 1.4),
        Choice::Drawn | Choice::Svg | Choice::Frame => return,
    };
    (layout.shape, layout.aspect, layout.frame) = (shape, aspect, None);
}

pub fn svg(layout: &mut CameraLayout, source: String) {
    layout.aspect = svg_aspect(&source);
    (layout.shape, layout.frame) = (Shape::Svg(source), None);
}

/// The PNG covers the camera, so the shape under it is the plain rectangle of the PNG.
pub fn frame(layout: &mut CameraLayout, png: std::path::PathBuf, aspect: f32) {
    (layout.shape, layout.aspect, layout.frame) = (Shape::Rect { radius: 0.0 }, aspect.clamp(0.2, 5.0), Some(png));
}

/// Which tile shows as selected.
pub fn choice(layout: &CameraLayout) -> Option<Choice> {
    let wide = |a: f32, b: f32| (a - b).abs() < 0.01;
    Some(match (&layout.shape, layout.frame.is_some()) {
        (_, true) => Choice::Frame,
        (Shape::Ellipse, _) if wide(layout.aspect, 1.0) => Choice::Circle,
        (Shape::Ellipse, _) => Choice::Oval,
        (Shape::Rect { radius }, _) if wide(layout.aspect, 1.0) => {
            if *radius > 0.01 {
                Choice::Rounded
            } else {
                Choice::Square
            }
        }
        (Shape::Rect { .. }, _) => Choice::Rectangle,
        (Shape::Outline(_), _) => Choice::Drawn,
        (Shape::Svg(_), _) => Choice::Svg,
    })
}

/// Turns a stroke of the pointer into an outline that fills the unit square, and its aspect.
/// Needs three distinct points that enclose some area.
pub fn outline(stroke: &[(f32, f32)]) -> Option<(Vec<(f32, f32)>, f32)> {
    let (min, max) = stroke.iter().fold(((f32::MAX, f32::MAX), (f32::MIN, f32::MIN)), |(lo, hi), p| {
        ((lo.0.min(p.0), lo.1.min(p.1)), (hi.0.max(p.0), hi.1.max(p.1)))
    });
    let (w, h) = (max.0 - min.0, max.1 - min.1);
    if stroke.len() < 3 || w < 8.0 || h < 8.0 {
        return None;
    }
    let step = stroke.len().div_ceil(MAX_POINTS);
    let points = stroke.iter().step_by(step).map(|p| ((p.0 - min.0) / w, (p.1 - min.1) / h)).collect();
    Some((points, (w / h).clamp(0.2, 5.0)))
}

pub fn drawn(layout: &mut CameraLayout, outline: Vec<(f32, f32)>, aspect: f32) {
    (layout.shape, layout.aspect, layout.frame) = (Shape::Outline(outline), aspect, None);
}

/// The width to height ratio of an SVG from its `viewBox`, else from `width` and `height`, else 1.
fn svg_aspect(source: &str) -> f32 {
    let attr = |name: &str| {
        let at = source.find(&format!("{name}=\""))? + name.len() + 2;
        source[at..].split('"').next().map(str::to_owned)
    };
    let from_view_box = || {
        let view: Vec<f32> = attr("viewBox")?.split([' ', ',']).filter_map(|n| n.parse().ok()).collect();
        if let [_, _, w, h] = view[..] { Some(w / h) } else { None }
    };
    let from_size = || {
        let number = |s: String| s.trim_end_matches(char::is_alphabetic).parse::<f32>().ok();
        Some(number(attr("width")?)? / number(attr("height")?)?)
    };
    from_view_box().or_else(from_size).filter(|r| r.is_finite()).map_or(1.0, |r| r.clamp(0.2, 5.0))
}

/// Width and height from the first 24 bytes of a PNG file.
pub fn png_size(header: &[u8]) -> Option<(u32, u32)> {
    let (signature, ihdr) = (header.get(..8)?, header.get(12..16)?);
    if signature != b"\x89PNG\r\n\x1a\n" || ihdr != b"IHDR" {
        return None;
    }
    let number = |at: usize| Some(u32::from_be_bytes(header.get(at..at + 4)?.try_into().ok()?));
    Some((number(16)?, number(20)?))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

pub const CORNERS: [Corner; 4] = [Corner::TopLeft, Corner::TopRight, Corner::BottomLeft, Corner::BottomRight];

/// Space between the bubble and the edge of the picture, as a fraction of the picture height.
const MARGIN: f32 = 0.03;
/// Corner placement assumes a widescreen picture; in a narrower one the renderer moves the bubble inside.
const PICTURE_ASPECT: f32 = 16.0 / 9.0;

pub fn place(layout: &mut CameraLayout, corner: Corner) {
    let (w, h) = (layout.size * layout.aspect / PICTURE_ASPECT, layout.size);
    let (mx, my) = (MARGIN / PICTURE_ASPECT, MARGIN);
    let (left, top) =
        (matches!(corner, Corner::TopLeft | Corner::BottomLeft), matches!(corner, Corner::TopLeft | Corner::TopRight));
    layout.center =
        (if left { mx + w / 2.0 } else { 1.0 - mx - w / 2.0 }, if top { my + h / 2.0 } else { 1.0 - my - h / 2.0 });
}

/// The corner nearest to the bubble's centre.
pub fn corner(layout: &CameraLayout) -> Corner {
    match (layout.center.0 < 0.5, layout.center.1 < 0.5) {
        (true, true) => Corner::TopLeft,
        (false, true) => Corner::TopRight,
        (true, false) => Corner::BottomLeft,
        (false, false) => Corner::BottomRight,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_tile_is_recognised_again() {
        for choice in [Choice::Circle, Choice::Rounded, Choice::Square, Choice::Rectangle, Choice::Oval] {
            let mut layout = CameraLayout::default();
            set(&mut layout, choice);
            assert_eq!(super::choice(&layout), Some(choice));
        }
    }

    #[test]
    fn a_frame_wins_over_the_shape_and_is_dropped_by_the_next_choice() {
        let mut layout = CameraLayout::default();
        frame(&mut layout, "frame.png".into(), 9.0);
        assert_eq!((choice(&layout), layout.aspect), (Some(Choice::Frame), 5.0));
        set(&mut layout, Choice::Circle);
        assert_eq!((choice(&layout), layout.frame), (Some(Choice::Circle), None));
    }

    #[test]
    fn svg_aspect_comes_from_the_view_box_or_the_size() {
        assert_eq!(svg_aspect(r#"<svg viewBox="0 0 200 100"></svg>"#), 2.0);
        assert_eq!(svg_aspect(r#"<svg width="300px" height="100px">"#), 3.0);
        assert_eq!(svg_aspect("<svg/>"), 1.0);
        assert_eq!(svg_aspect(r#"<svg viewBox="0 0 0 0">"#), 1.0);
    }

    #[test]
    fn a_stroke_becomes_a_small_unit_outline() {
        assert!(outline(&[(0.0, 0.0), (100.0, 0.0)]).is_none());
        assert!(outline(&[(0.0, 0.0), (100.0, 0.0), (200.0, 0.0)]).is_none()); // no area
        let stroke: Vec<_> = (0..1000).map(|i| (i as f32 % 200.0, (i / 5) as f32)).collect();
        let (points, aspect) = outline(&stroke).unwrap();
        assert!(
            points.len() <= MAX_POINTS
                && points.iter().all(|p| (0.0..=1.0).contains(&p.0) && (0.0..=1.0).contains(&p.1))
        );
        assert!((aspect - 199.0 / 199.0).abs() < 0.01);
    }

    #[test]
    fn a_png_header_gives_the_picture_size() {
        let mut header = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        header.extend([0, 0, 1, 0x2c, 0, 0, 0, 0x64]);
        assert_eq!(png_size(&header), Some((300, 100)));
        assert_eq!(png_size(&header[..20]), None);
        assert_eq!(png_size(b"GIF89a..............................."), None);
    }

    #[test]
    fn corners_place_the_bubble_inside_and_are_read_back() {
        for corner_choice in CORNERS {
            let mut layout = CameraLayout { size: 0.3, ..Default::default() };
            place(&mut layout, corner_choice);
            assert!((0.0..=1.0).contains(&layout.center.0) && (0.0..=1.0).contains(&layout.center.1));
            assert_eq!(corner(&layout), corner_choice);
        }
    }
}
