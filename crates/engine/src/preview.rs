//! Pointer interaction with the floating camera bubble, shared by every platform's preview window.
//!
//! Coordinates are pixels of the recorded area; `area` is its size. The functions edit the layout
//! the recording follows, so the window and the file never disagree.

use crate::camera::CameraLayout;

/// Distance from a margin, in pixels, within which a dragged bubble clings to it.
const SNAP: f32 = 24.0;
const MARGIN: f32 = 16.0;
const SMALLEST: f32 = 0.06;
const LARGEST: f32 = 1.0;
/// Height of the enlarged bubble, as a fraction of the area height.
const LARGE: f32 = 0.6;
/// Size change per wheel notch.
const STEP: f32 = 1.1;

/// Moves the bubble's centre to `center`. The centre stays inside the area; with `snap` the
/// sprite's edges cling to the margins of the area when they come close.
pub fn drag(layout: &mut CameraLayout, area: (u32, u32), sprite: (u32, u32), center: (f32, f32), snap: bool) {
    let (w, h) = (area.0 as f32, area.1 as f32);
    let cling = |c: f32, len: u32, extent: f32| {
        let (lo, hi) = (MARGIN + len as f32 / 2.0, extent - MARGIN - len as f32 / 2.0);
        let c = if !snap || (c - lo).abs() >= SNAP && (c - hi).abs() >= SNAP {
            c
        } else if (c - lo).abs() < (c - hi).abs() {
            lo
        } else {
            hi
        };
        c.clamp(0.0, extent)
    };
    layout.center = (cling(center.0, sprite.0, w) / w, cling(center.1, sprite.1, h) / h);
}

/// Resizes around the centre by `notches` wheel clicks, positive for larger.
pub fn zoom(layout: &mut CameraLayout, notches: f32) {
    layout.size = (layout.size * STEP.powf(notches)).clamp(SMALLEST, LARGEST);
}

/// Switches between the current size and a large one. `restore` remembers the size to return to.
/// The large bubble is shifted to lie inside the area.
pub fn toggle_large(layout: &mut CameraLayout, area: (u32, u32), restore: &mut Option<f32>) {
    if let Some(size) = restore.take() {
        layout.size = size;
        return;
    }
    *restore = Some(layout.size);
    layout.size = LARGE;
    let half = (layout.size * layout.aspect * area.1 as f32 / area.0 as f32 / 2.0, layout.size / 2.0);
    let inside = |c: f32, half: f32| c.clamp(half.min(0.5), (1.0 - half).max(0.5));
    layout.center = (inside(layout.center.0, half.0), inside(layout.center.1, half.1));
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: (u32, u32) = (1000, 500);
    const SPRITE: (u32, u32) = (100, 100);

    fn dragged(center: (f32, f32), snap: bool) -> (f32, f32) {
        let mut layout = CameraLayout::default();
        drag(&mut layout, AREA, SPRITE, center, snap);
        (layout.center.0 * AREA.0 as f32, layout.center.1 * AREA.1 as f32)
    }

    #[test]
    fn the_centre_never_leaves_the_area() {
        assert_eq!(dragged((-50.0, 900.0), false), (0.0, 500.0));
    }

    #[test]
    fn edges_cling_to_the_margins_unless_snapping_is_off() {
        // Sprite 100 wide: its right edge at 1000 - 16 puts the centre at 934; the top edge, at 66.
        assert_eq!(dragged((920.0, 80.0), true), (934.0, 66.0));
        assert_eq!(dragged((920.0, 80.0), false), (920.0, 80.0));
        assert_eq!(dragged((500.0, 250.0), true), (500.0, 250.0)); // far from every margin
    }

    #[test]
    fn zoom_stays_within_limits() {
        let mut layout = CameraLayout { size: 0.3, ..Default::default() };
        zoom(&mut layout, 1.0);
        assert!((layout.size - 0.33).abs() < 1e-6);
        zoom(&mut layout, 100.0);
        assert_eq!(layout.size, LARGEST);
        zoom(&mut layout, -1000.0);
        assert_eq!(layout.size, SMALLEST);
    }

    #[test]
    fn a_double_click_enlarges_inside_the_area_and_restores() {
        let mut layout = CameraLayout { size: 0.2, center: (0.95, 0.95), ..Default::default() };
        let mut restore = None;
        toggle_large(&mut layout, AREA, &mut restore);
        assert_eq!(layout.size, LARGE);
        // Height 300 of 500, width 300 of 1000: the centre moves in by half of each.
        assert!((layout.center.0 - 0.85).abs() < 1e-6 && (layout.center.1 - 0.7).abs() < 1e-6, "{:?}", layout.center);
        toggle_large(&mut layout, AREA, &mut restore);
        assert_eq!(layout.size, 0.2);
        assert_eq!(restore, None);
    }
}
