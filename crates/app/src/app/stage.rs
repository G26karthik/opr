//! The stage: a miniature of what will be recorded, with the live camera bubble where it will be.

use super::{App, devices::WindowState, native_id, on_ui, rgba, strings};
use crate::{controller::Phase, selector, settings::SourceKind};
use opr_engine::{
    camera::CameraRenderer,
    frame::{Image, Rect},
    platform::{self, Display, Source},
    preview,
};
use slint::{ComponentHandle, Rgba8Pixel, SharedPixelBuffer, Timer, TimerMode};
use std::{rc::Rc, thread, time::Duration};

/// The stage's size in logical pixels; the picture is fitted into it.
const STAGE: (f32, f32) = (400.0, 225.0);
const FINDING_WINDOWS: &str = "Finding windows\u{2026}";
const STARTING_CAMERA: &str = "Starting the camera\u{2026}";
/// Camera pictures are drawn this often while the bubble is on show.
const FRAME: Duration = Duration::from_millis(33);

pub struct Stage {
    /// Draws the bubble for `source`, at the window's pixel density.
    renderer: CameraRenderer,
    /// The renderer's picture size in pixels.
    output: (u32, u32),
    sprite: (u32, u32),
    /// The newest camera picture that was drawn.
    seen: u64,
    dirty: bool,
    /// Only the newest answer of the worker thread is shown.
    generation: u64,
    timer: Timer,
}

impl Default for Stage {
    fn default() -> Self {
        Self {
            renderer: CameraRenderer::new((16, 9)),
            output: (16, 9),
            sprite: (0, 0),
            seen: 0,
            dirty: true,
            generation: 0,
            timer: Timer::default(),
        }
    }
}

/// Averages the `crop` of `image` down to fit `max`; opaque RGBA, never enlarged.
pub(super) fn shrink(image: &Image, crop: Rect, max: (u32, u32)) -> SharedPixelBuffer<Rgba8Pixel> {
    let scale = (max.0 as f32 / crop.w as f32).min(max.1 as f32 / crop.h as f32).min(1.0);
    let (w, h) = (((crop.w as f32 * scale) as u32).max(1), ((crop.h as f32 * scale) as u32).max(1));
    let mut out = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
    let stride = image.w as usize * 4;
    for (i, px) in out.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = ((i as u32 % w), (i as u32 / w));
        let (x0, x1) = (crop.x as u32 + x * crop.w / w, crop.x as u32 + ((x + 1) * crop.w / w).max(x * crop.w / w + 1));
        let (y0, y1) = (crop.y as u32 + y * crop.h / h, crop.y as u32 + ((y + 1) * crop.h / h).max(y * crop.h / h + 1));
        let mut sum = [0u32; 3];
        for sy in y0..y1 {
            for sx in x0..x1 {
                let p = &image.data[sy as usize * stride + sx as usize * 4..][..4];
                sum.iter_mut().zip([p[2], p[1], p[0]]).for_each(|(s, c)| *s += u32::from(c));
            }
        }
        let n = (x1 - x0) * (y1 - y0);
        *px = Rgba8Pixel::new((sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8, 255);
    }
    out
}

/// The display that holds most of `rect`.
fn display_of(displays: &[Display], rect: Rect) -> Option<&Display> {
    let overlap = |d: &Display| {
        let w = (rect.x + rect.w as i32).min(d.rect.x + d.rect.w as i32) - rect.x.max(d.rect.x);
        let h = (rect.y + rect.h as i32).min(d.rect.y + d.rect.h as i32) - rect.y.max(d.rect.y);
        i64::from(w.max(0)) * i64::from(h.max(0))
    };
    displays.iter().max_by_key(|d| overlap(d))
}

/// `rect` kept inside a picture of `w` by `h` pixels, at least one pixel large. A saved area may be larger
/// than what the display shows now.
fn inside(rect: Rect, w: u32, h: u32) -> Rect {
    let (x0, y0) = (rect.x.clamp(0, w as i32 - 1), rect.y.clamp(0, h as i32 - 1));
    let (x1, y1) = ((rect.x + rect.w as i32).clamp(x0 + 1, w as i32), (rect.y + rect.h as i32).clamp(y0 + 1, h as i32));
    Rect { x: x0, y: y0, w: (x1 - x0) as u32, h: (y1 - y0) as u32 }
}

/// What Record waits for, shown on it instead of its name; empty when it can be pressed. A camera that is switched
/// on is waited for rather than left out of the recording.
fn record_wait(listing_windows: bool, camera_missing: bool) -> &'static str {
    if listing_windows {
        FINDING_WINDOWS
    } else if camera_missing {
        STARTING_CAMERA
    } else {
        ""
    }
}

impl App {
    /// Shows on Record whether it waits for the window list or the camera.
    pub(super) fn sync_record_wait(&self) {
        let (kind, camera_on) = {
            let s = self.settings.borrow();
            (s.source, s.camera_on)
        };
        let d = self.devices.borrow();
        let wait = record_wait(
            kind == SourceKind::Window && d.window_state() == WindowState::Listing,
            d.camera_missing(camera_on),
        );
        self.state().set_record_wait(wait.into());
    }

    /// Shows what the source choice is, and takes a new picture of it.
    pub(super) fn push_source(self: &Rc<Self>) {
        let st = self.state();
        let (kind, area, display) = {
            let s = self.settings.borrow();
            (s.source, s.area.clone(), s.display.clone())
        };
        let d = self.devices.borrow();
        let size = |r: Option<Rect>| r.filter(|r| r.w > 0).map(selector::size_text).unwrap_or_default();
        match kind {
            SourceKind::Screen => {
                let at = d.displays.iter().position(|x| x.id == display).unwrap_or(0);
                st.set_source_items(strings(d.displays.iter().map(|x| x.name.clone())));
                st.set_source_current(at as i32);
                st.set_source_name(d.displays.get(at).map(|x| x.name.clone()).unwrap_or_default().into());
                st.set_source_info(size(d.displays.get(at).map(|x| x.rect)).into());
            }
            SourceKind::Window => {
                let at = d.window_pick;
                let state = d.window_state();
                st.set_windows_note(
                    if state == WindowState::Listing {
                        FINDING_WINDOWS
                    } else {
                        "No open window was found. Open one, then look again."
                    }
                    .into(),
                );
                // -1: none is chosen.
                st.set_source_current(match state {
                    WindowState::Chosen => at as i32,
                    WindowState::Unchosen => -1,
                    WindowState::Listing | WindowState::NoneFound => 0,
                });
                let name = match state {
                    WindowState::Listing => FINDING_WINDOWS.to_string(),
                    WindowState::NoneFound => "No windows found".into(),
                    WindowState::Unchosen => "Choose a window".into(),
                    WindowState::Chosen => d.windows[at].title.clone(),
                };
                st.set_source_name(name.into());
                let rect = d.windows.get(at).and_then(|w| platform::source_rect(&Source::Window(w.id)));
                st.set_source_info(size(rect).into());
            }
            SourceKind::Area => {
                let text = area.map(|a| selector::size_text(Rect { x: a.x, y: a.y, w: a.w, h: a.h }));
                st.set_source_name(text.clone().unwrap_or_else(|| "No area chosen yet".into()).into());
                st.set_source_info(text.unwrap_or_default().into());
            }
        }
        drop(d);
        self.sync_record_wait();
        self.refresh_stage();
    }

    /// Photographs the source on a worker thread; our own window is left out of the picture.
    pub(super) fn refresh_stage(self: &Rc<Self>) {
        let Some(source) = self.source() else {
            let devices = self.devices.borrow();
            return self.stage_failed(match self.settings.borrow().source {
                _ if devices.displays.is_empty() => &devices.no_displays,
                SourceKind::Area => "Choose the area to record.",
                _ => match devices.window_state() {
                    WindowState::Listing => FINDING_WINDOWS,
                    WindowState::NoneFound => "There is no window to show.",
                    _ => "Choose a window to record.",
                },
            });
        };
        let displays = self.devices.borrow().displays.clone();
        let scale = self.ui.window().scale_factor();
        let max = ((STAGE.0 * scale) as u32, (STAGE.1 * scale) as u32);
        let generation = {
            let mut stage = self.stage.borrow_mut();
            stage.generation += 1;
            stage.generation
        };
        let ours = native_id(self.ui.window());
        let _ = platform::set_capturable(ours, false);
        thread::spawn(move || {
            let target = match &source {
                Source::Display(id) => displays.iter().find(|d| d.id == *id).map(|d| (d.clone(), None)),
                Source::Region(id, r) => displays.iter().find(|d| d.id == *id).map(|d| (d.clone(), Some(*r))),
                Source::Window(_) => platform::source_rect(&source).and_then(|r| {
                    display_of(&displays, r)
                        .map(|d| (d.clone(), Some(Rect { x: r.x - d.rect.x, y: r.y - d.rect.y, ..r })))
                }),
            };
            let desktop = || target.and_then(|(display, crop)| Some((platform::screenshot(&display.id).ok()?, crop)));
            let shot = match &source {
                // The window alone: a crop of the desktop would show whatever covers it.
                Source::Window(id) => {
                    let alone = platform::window_picture(*id).ok().map(|shot| (shot, None));
                    // shortcut: X11 without a compositing manager has no such picture, so the preview still shows what
                    // covers the window there; the recording does not.
                    if cfg!(target_os = "linux") { alone.or_else(desktop) } else { alone }
                }
                _ => desktop(),
            };
            let picture = shot.map(|(shot, crop)| {
                let crop = inside(crop.unwrap_or(Rect { x: 0, y: 0, w: shot.w, h: shot.h }), shot.w, shot.h);
                (shrink(&shot, crop, max), (crop.w, crop.h))
            });
            on_ui(move |app| {
                if app.stage.borrow().generation == generation {
                    // Only the newest: a later refresh may still be taking its picture without this window.
                    let _ = platform::set_capturable(native_id(app.ui.window()), true);
                    match picture {
                        Some((pixels, size)) => app.stage_ready(slint::Image::from_rgba8(pixels), size),
                        None if app.state().get_portal() => {
                            app.stage_failed(
                                "Your desktop asks what to record when you press Record. To stop, open OPR again or \
                                 end the screen sharing in your desktop's panel.",
                            );
                        }
                        None => app.stage_failed("A preview is not available."),
                    }
                }
            });
        });
    }

    fn stage_failed(&self, note: &str) {
        let st = self.state();
        st.set_stage(slint::Image::default());
        st.set_stage_note(note.into());
        self.fit_picture((16, 9));
    }

    fn stage_ready(&self, image: slint::Image, size: (u32, u32)) {
        let st = self.state();
        st.set_stage(image);
        st.set_stage_note("".into());
        self.fit_picture(size);
    }

    /// Places the picture inside the stage and gives the bubble's renderer that picture's size.
    fn fit_picture(&self, size: (u32, u32)) {
        let st = self.state();
        let scale = self.ui.window().scale_factor();
        let fit = (STAGE.0 / size.0 as f32).min(STAGE.1 / size.1 as f32);
        let (w, h) = (size.0 as f32 * fit, size.1 as f32 * fit);
        st.set_pic_w(w);
        st.set_pic_h(h);
        st.set_pic_x((STAGE.0 - w) / 2.0);
        st.set_pic_y((STAGE.1 - h) / 2.0);
        let mut stage = self.stage.borrow_mut();
        stage.output = ((w * scale) as u32, (h * scale) as u32);
        stage.renderer = CameraRenderer::new(stage.output);
        stage.dirty = true;
        drop(stage);
        self.tick_bubble();
    }

    /// Draws the bubble while the camera runs and the main window is on show.
    pub(super) fn sync_bubble(self: &Rc<Self>) {
        let on = self.settings.borrow().camera_on
            && self.devices.borrow().camera().is_some()
            && self.flow.borrow().phase() == Phase::Idle
            && self.ui.window().is_visible()
            && !self.ui.window().is_minimized();
        let stage = self.stage.borrow();
        if on {
            stage.timer.start(TimerMode::Repeated, FRAME, || super::with_app(|app| app.tick_bubble()));
        } else {
            stage.timer.stop();
            self.state().set_bubble_visible(false);
        }
    }

    pub(super) fn tick_bubble(&self) {
        let st = self.state();
        let Some(camera) = self.devices.borrow().camera().filter(|_| self.settings.borrow().camera_on) else {
            return st.set_bubble_visible(false);
        };
        let layout = self.settings.borrow().layout.clone();
        let mut stage = self.stage.borrow_mut();
        let frame = camera.latest();
        let fresh = frame.as_ref().is_some_and(|(version, _)| *version != stage.seen);
        if !fresh && !stage.dirty {
            return;
        }
        stage.dirty = false;
        let Some((version, frame)) = frame.filter(|_| layout.visible) else {
            return st.set_bubble_visible(false);
        };
        stage.seen = version;
        let scale = self.ui.window().scale_factor();
        let layer = stage.renderer.set_layout(&layout).ok().and_then(|()| stage.renderer.render(&frame.view()));
        let Some(layer) = layer else { return st.set_bubble_visible(false) };
        let (w, h) = (layer.image.w, layer.image.h);
        stage.sprite = (w, h);
        st.set_bubble(slint::Image::from_rgba8_premultiplied(rgba(&layer.image)));
        st.set_bubble_x(st.get_pic_x() + layer.x as f32 / scale);
        st.set_bubble_y(st.get_pic_y() + layer.y as f32 / scale);
        st.set_bubble_w(w as f32 / scale);
        st.set_bubble_h(h as f32 / scale);
        st.set_bubble_visible(true);
    }

    /// The bubble was dragged: `(x, y)` is where its centre should be, in stage pixels.
    pub(super) fn bubble_dragged(&self, (x, y): (f32, f32)) {
        let st = self.state();
        let scale = self.ui.window().scale_factor();
        let (area, sprite) = {
            let stage = self.stage.borrow();
            (stage.output, stage.sprite)
        };
        let center = ((x - st.get_pic_x()) * scale, (y - st.get_pic_y()) * scale);
        self.restyle(|l| preview::drag(l, area, sprite, center, true));
    }

    pub(super) fn bubble_scrolled(&self, notches: f32) {
        self.restyle(|l| preview::zoom(l, notches));
    }

    /// The layout changed somewhere: draw the bubble again.
    pub(super) fn mark_stage_dirty(&self) {
        self.stage.borrow_mut().dirty = true;
        self.tick_bubble();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_says_what_it_waits_for() {
        assert_eq!(record_wait(false, false), "", "nothing to wait for");
        assert_eq!(record_wait(true, false), FINDING_WINDOWS);
        assert_eq!(record_wait(false, true), STARTING_CAMERA, "a camera that is switched on is waited for");
        assert_eq!(record_wait(true, true), FINDING_WINDOWS, "the source comes first");
    }

    fn image(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 3]) -> Image {
        let mut data = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let c = f(x, y);
                data.extend([c[2], c[1], c[0], 255]);
            }
        }
        Image { w, h, data }
    }

    #[test]
    fn shrinking_averages_the_pixels_and_keeps_the_shape() {
        let picture = image(4, 4, |x, _| if x < 2 { [200, 0, 0] } else { [0, 100, 0] });
        let small = shrink(&picture, Rect { x: 0, y: 0, w: 4, h: 4 }, (2, 2));
        assert_eq!((small.width(), small.height()), (2, 2));
        assert_eq!(small.as_slice()[0], Rgba8Pixel::new(200, 0, 0, 255));
        assert_eq!(small.as_slice()[3], Rgba8Pixel::new(0, 100, 0, 255));
        // A crop is averaged from its own pixels only, and nothing is enlarged.
        let part = shrink(&picture, Rect { x: 2, y: 0, w: 2, h: 4 }, (100, 100));
        assert_eq!((part.width(), part.height(), part.as_slice()[0]), (2, 4, Rgba8Pixel::new(0, 100, 0, 255)));
    }

    #[test]
    fn a_window_belongs_to_the_display_that_shows_most_of_it() {
        let display = |id: &str, x: i32| Display {
            id: id.into(),
            name: id.into(),
            rect: Rect { x, y: 0, w: 1000, h: 800 },
            scale: 1.0,
            primary: x == 0,
        };
        let displays = [display("a", 0), display("b", 1000)];
        let window = Rect { x: 900, y: 100, w: 600, h: 300 };
        assert_eq!(display_of(&displays, window).unwrap().id, "b");
    }

    #[test]
    fn a_crop_is_kept_inside_the_picture_whatever_the_display_looks_like_now() {
        let at = |x, y, w, h| Rect { x, y, w, h };
        assert_eq!(inside(at(-100, 100, 600, 300), 1000, 800), at(0, 100, 500, 300));
        // A saved area from a bigger display, and one that lies wholly outside.
        assert_eq!(inside(at(1500, 900, 800, 600), 1000, 800), at(999, 799, 1, 1));
        assert_eq!(inside(at(100, 100, 5000, 5000), 1000, 800), at(100, 100, 900, 700));
        let picture = image(10, 10, |_, _| [9, 9, 9]);
        let crop = inside(at(5, 5, 100, 100), 10, 10);
        assert_eq!(shrink(&picture, crop, (10, 10)).width(), 5);
    }
}
