//! Marking the area to record: one borderless window per display over a dimmed picture of it.

use super::{App, on_ui, rgba, with_app};
use crate::{
    Selector,
    controller::Event,
    selector::{self, Grab},
    settings::Area,
};
use opr_engine::{
    frame::{Image, Rect},
    platform::{self, Display},
};
use slint::{CloseRequestResponse, ComponentHandle, PhysicalPosition, PhysicalSize};
use std::{rc::Rc, thread, time::Duration};

/// How close to an edge, in physical pixels, a press still grabs it.
const SLACK: f32 = 14.0;
/// Lets the main window disappear before the screen is photographed.
const SETTLE: Duration = Duration::from_millis(150);

#[derive(Default)]
pub struct Pick {
    windows: Vec<(Selector, Display)>,
    /// The display index and the rectangle on it.
    selection: Option<(usize, Rect)>,
    drag: Option<Drag>,
    /// Whether a recording starts once the area is confirmed.
    for_record: bool,
    /// The screenshots for the selectors are on their way.
    pending: bool,
    /// Counts picks, so that screenshots which arrive for a cancelled one are ignored.
    generation: u64,
}

impl Pick {
    /// Returns what `takes` must be asked with once the screenshots are there.
    fn begin(&mut self) -> u64 {
        self.generation += 1;
        self.pending = true;
        self.generation
    }

    fn end(&mut self) {
        self.generation += 1;
        self.pending = false;
    }

    fn takes(&self, generation: u64) -> bool {
        self.generation == generation
    }
}

struct Drag {
    window: usize,
    grab: Grab,
    origin: Option<Rect>,
    start: (f32, f32),
}

fn cursor(grab: Grab) -> i32 {
    match grab {
        Grab::Create => 0,
        Grab::Move => 1,
        Grab::Edge(0, _) => 2,
        Grab::Edge(_, 0) => 3,
        Grab::Edge(dx, dy) if dx == dy => 4,
        Grab::Edge(..) => 5,
    }
}

impl App {
    pub(super) fn pick_area(self: &Rc<Self>, for_record: bool) {
        let generation = {
            let mut pick = self.area.borrow_mut();
            pick.for_record = for_record;
            pick.begin()
        };
        self.hide_main();
        self.refresh_displays();
        let displays = self.devices.borrow().displays.clone();
        thread::spawn(move || {
            thread::sleep(SETTLE);
            let shots: Vec<_> =
                displays.into_iter().filter_map(|d| platform::screenshot(&d.id).ok().map(|s| (d, s))).collect();
            on_ui(move |app| {
                if app.area.borrow().takes(generation) {
                    app.open_selectors(shots);
                }
            });
        });
    }

    fn open_selectors(self: &Rc<Self>, shots: Vec<(Display, Image)>) {
        if shots.is_empty() {
            self.notice("The screen could not be captured. Choose Screen or Window instead.");
            return self.finish_pick(false);
        }
        let mut windows = Vec::new();
        for (display, shot) in shots {
            let Ok(window) = Selector::new() else { continue };
            let i = windows.len(); // not the position among the shots: a window that failed to open leaves no gap
            window.set_shot(slint::Image::from_rgba8(rgba(&shot)));
            window.on_pressed(move |x, y| with_app(|app| app.pressed(i, (x, y))));
            window.on_moved(move |x, y| with_app(|app| app.dragged(i, (x, y))));
            window.on_released(|| with_app(|app| app.released()));
            window.on_confirm(|| with_app(|app| app.confirmed()));
            window.on_cancel(|| with_app(|app| app.finish_pick(false)));
            // Alt+F4 and the like are a cancel too; otherwise the application stays hidden.
            window.window().on_close_requested(|| {
                with_app(|app| app.finish_pick(false));
                CloseRequestResponse::KeepWindowShown
            });
            window.window().set_position(PhysicalPosition::new(display.rect.x, display.rect.y));
            window.window().set_size(PhysicalSize::new(display.rect.w, display.rect.h));
            let _ = window.show();
            windows.push((window, display));
        }
        let mut pick = self.area.borrow_mut();
        (pick.windows, pick.selection, pick.drag) = (windows, None, None);
        pick.pending = false;
    }

    fn pressed(&self, i: usize, at: (f32, f32)) {
        let mut pick = self.area.borrow_mut();
        let current = pick.selection.filter(|(window, _)| *window == i).map(|(_, r)| r);
        let grab = selector::hit(current, at, SLACK);
        if let Some((old, _)) = pick.selection.filter(|(window, _)| *window != i) {
            pick.windows[old].0.set_has_selection(false);
            pick.selection = None;
        }
        pick.drag = Some(Drag { window: i, grab, origin: current, start: at });
        if grab == Grab::Create {
            let start = Rect { x: at.0 as i32, y: at.1 as i32, w: 0, h: 0 };
            pick.selection = Some((i, start));
        }
    }

    fn dragged(&self, i: usize, at: (f32, f32)) {
        let mut pick = self.area.borrow_mut();
        let Some((window, display)) = pick.windows.get(i) else { return };
        let bounds = (display.rect.w, display.rect.h);
        match &pick.drag {
            Some(d) if d.window == i => {
                let rect = selector::drag(d.grab, d.origin, d.start, at, bounds);
                window.set_has_selection(rect.w > 0 && rect.h > 0);
                window.set_sel_x(rect.x);
                window.set_sel_y(rect.y);
                window.set_sel_w(rect.w as i32);
                window.set_sel_h(rect.h as i32);
                window.set_size_text(selector::size_text(rect).into());
                pick.selection = Some((i, rect));
            }
            _ => {
                let current = pick.selection.filter(|(w, _)| *w == i).map(|(_, r)| r);
                window.set_cursor(cursor(selector::hit(current, at, SLACK)));
            }
        }
    }

    fn released(&self) {
        let mut pick = self.area.borrow_mut();
        pick.drag = None;
        if let Some((i, r)) = pick.selection
            && (r.w < selector::MIN || r.h < selector::MIN)
        {
            pick.windows[i].0.set_has_selection(false);
            pick.selection = None;
        }
    }

    fn confirmed(self: &Rc<Self>) {
        let chosen = {
            let pick = self.area.borrow();
            pick.selection.and_then(|(i, r)| Some((pick.windows.get(i)?.1.id.clone(), selector::confirm(r)?)))
        };
        let Some((display, r)) = chosen else { return };
        self.update(|s| s.area = Some(Area { display, x: r.x, y: r.y, w: r.w, h: r.h }));
        self.finish_pick(true);
    }

    pub(super) fn picking(&self) -> bool {
        let pick = self.area.borrow();
        pick.pending || !pick.windows.is_empty()
    }

    /// Closes the selector windows and goes on with what the user was doing.
    pub(super) fn finish_pick(self: &Rc<Self>, confirmed: bool) {
        let (windows, for_record) = {
            let mut pick = self.area.borrow_mut();
            pick.end();
            (std::mem::take(&mut pick.windows), std::mem::take(&mut pick.for_record))
        };
        for (window, _) in windows {
            let _ = window.hide();
        }
        if for_record {
            self.dispatch(Event::Picked(confirmed));
        } else {
            self.show_main();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cancelled_pick_ignores_its_screenshots() {
        let mut pick = Pick::default();
        let first = pick.begin();
        assert!(pick.pending && pick.takes(first), "a press during the pause must find a pick to cancel");
        pick.end();
        assert!(!pick.pending && !pick.takes(first), "cancelled, and the selectors would open anyway");
        let (old, new) = (pick.begin(), pick.begin());
        assert!(!pick.takes(old) && pick.takes(new));
    }
}
