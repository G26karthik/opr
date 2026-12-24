//! Pointer interaction with the floating camera bubble, shared by every platform's preview window.
//!
//! Coordinates are pixels of the recorded area; `area` is its size. The functions edit the layout
//! the recording follows, so the window and the file never disagree.

use crate::{
    Result,
    camera::{CameraLayout, CameraRenderer, inside},
    frame::Layer,
    video::{Camera, CameraFrame},
};
use std::sync::Arc;

/// Distance from a margin, in pixels, within which a dragged bubble clings to it.
const SNAP: f32 = 24.0;
/// Space between a bubble in a corner and the edges of the area, as a fraction of the area's height: the same in the
/// small preview, on the screen and in the file.
pub const MARGIN: f32 = 0.03;
const SMALLEST: f32 = 0.06;
const LARGEST: f32 = 1.0;
/// Height of the enlarged bubble, as a fraction of the area height.
const LARGE: f32 = 0.6;
/// Size change per wheel notch.
const STEP: f32 = 1.1;

/// Moves the bubble's centre to `center`. The bubble stays inside the area; with `snap` the
/// sprite's edges cling to the margins of the area when they come close.
pub fn drag(layout: &mut CameraLayout, area: (u32, u32), sprite: (u32, u32), center: (f32, f32), snap: bool) {
    let (w, h) = (area.0 as f32, area.1 as f32);
    let cling = |c: f32, len: u32, extent: f32| {
        let (lo, hi) = (MARGIN * h + len as f32 / 2.0, extent - MARGIN * h - len as f32 / 2.0);
        let c = if !snap || (c - lo).abs() >= SNAP && (c - hi).abs() >= SNAP {
            c
        } else if (c - lo).abs() < (c - hi).abs() {
            lo
        } else {
            hi
        };
        inside(c, len as f32, extent)
    };
    layout.center = (cling(center.0, sprite.0, w) / w, cling(center.1, sprite.1, h) / h);
}

/// Resizes around the centre by `notches` wheel clicks, positive for larger.
pub fn zoom(layout: &mut CameraLayout, notches: f32) {
    layout.size = (layout.size * STEP.powf(notches)).clamp(SMALLEST, LARGEST);
}

/// Switches between the current size and a large one. `restore` remembers the size and centre to return to.
/// The large bubble is shifted to lie inside the area.
fn toggle_large(layout: &mut CameraLayout, area: (u32, u32), restore: &mut Option<(f32, (f32, f32))>) {
    if let Some((size, center)) = restore.take() {
        layout.size = size;
        layout.center = center;
        return;
    }
    *restore = Some((layout.size, layout.center));
    layout.size = LARGE;
    let width = layout.size * layout.aspect * area.1 as f32 / area.0 as f32;
    layout.center = (inside(layout.center.0, width, 1.0), inside(layout.center.1, layout.size, 1.0));
}

/// What the bubble shows and what the mouse does to it. The window around it is the platform's; Linux has none.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub(crate) struct Bubble {
    camera: Arc<dyn Camera>,
    /// Hears of every change made with the mouse.
    changed: Box<dyn Fn(CameraLayout) + Send>,
    pub layout: CameraLayout,
    /// Size of the recorded area; `None` while there is none.
    area: Option<(u32, u32)>,
    renderer: CameraRenderer,
    frame: Option<(u64, Arc<CameraFrame>)>,
    /// The layout or the area changed since the sprite was drawn.
    stale: bool,
    /// The size to return to after a double click enlarged the bubble.
    restore: Option<(f32, (f32, f32))>,
}

#[cfg_attr(target_os = "linux", allow(dead_code))]
impl Bubble {
    pub fn new(
        camera: Arc<dyn Camera>,
        layout: CameraLayout,
        changed: Box<dyn Fn(CameraLayout) + Send>,
    ) -> Result<Self> {
        let mut renderer = CameraRenderer::new((1, 1));
        renderer.set_layout(&layout)?;
        Ok(Self { camera, changed, layout, area: None, renderer, frame: None, stale: true, restore: None })
    }

    /// Adopts a layout chosen elsewhere. A bad one leaves the previous in force, as in the recorder.
    pub fn set_layout(&mut self, layout: CameraLayout) {
        if self.renderer.set_layout(&layout).is_ok() {
            self.layout = layout;
            self.stale = true;
        }
    }

    /// The recorded area moved, changed its size or is gone.
    pub fn set_area(&mut self, area: Option<(u32, u32)>) {
        if let Some(size) = area.filter(|_| area != self.area) {
            self.renderer = CameraRenderer::new(size);
            let _ = self.renderer.set_layout(&self.layout);
        }
        self.area = area;
        self.stale = true;
    }

    /// `None` if the window already shows the newest picture, `Some(None)` if there is nothing to show.
    pub fn redraw(&mut self) -> Option<Option<Layer>> {
        let latest = self.camera.latest();
        let fresh = latest.as_ref().map(|l| l.0) != self.frame.as_ref().map(|f| f.0);
        if !fresh && !self.stale {
            return None;
        }
        self.frame = latest;
        self.stale = false;
        Some(self.area.and(self.frame.as_ref()).and_then(|(_, f)| self.renderer.render(&f.view())))
    }

    /// Moves the centre to `center` within the area; see [`drag`].
    pub fn drag(&mut self, sprite: (u32, u32), center: (f32, f32), snap: bool) {
        self.edit(|layout, area, _| drag(layout, area, sprite, center, snap));
    }

    pub fn zoom(&mut self, notches: f32) {
        self.edit(|layout, _, _| zoom(layout, notches));
    }

    pub fn toggle_large(&mut self) {
        self.edit(toggle_large);
    }

    fn edit(&mut self, change: impl FnOnce(&mut CameraLayout, (u32, u32), &mut Option<(f32, (f32, f32))>)) {
        let Some(area) = self.area else { return };
        change(&mut self.layout, area, &mut self.restore);
        // Moving only shifts the cached sprite; resizing redraws it.
        let _ = self.renderer.set_layout(&self.layout);
        self.stale = true;
        (self.changed)(self.layout.clone());
    }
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
    fn the_bubble_never_leaves_the_area() {
        assert_eq!(dragged((-50.0, 900.0), false), (50.0, 450.0));
    }

    #[test]
    fn edges_cling_to_the_margins_unless_snapping_is_off() {
        // The margin is 15. Sprite 100 wide: its right edge at 985 puts the centre at 935; the top edge, at 65.
        assert_eq!(dragged((920.0, 80.0), true), (935.0, 65.0));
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
        assert_eq!(layout.center, (0.95, 0.95));
        assert_eq!(restore, None);
    }
}
