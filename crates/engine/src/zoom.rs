//! Click zoom: a left click enlarges the area around the pointer, the view follows the pointer, and after a few
//! seconds without a click or a move it returns to the whole picture. Pure state; the video path draws the view.

use crate::pointer::LEFT;

/// The part of the picture shown, in fractions of its width and height: `x`, `y` the top-left corner, `w` the
/// width and the height (the aspect is kept). [`View::WHOLE`] shows everything.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub x: f32,
    pub y: f32,
    pub w: f32,
}

impl View {
    pub const WHOLE: Self = Self { x: 0.0, y: 0.0, w: 1.0 };

    pub fn zoomed(self) -> bool {
        self.w < 1.0
    }
}

/// The share of the picture a click shows: twice enlarged.
const SCALE: f32 = 0.5;
/// Without a click or a move for this long (media time), the view returns to the whole picture.
const IDLE_MS: i64 = 3000;
/// How fast the view eases toward its goal: about 63% of the way in this time.
const EASE_MS: f32 = 150.0;
/// The view follows once the pointer comes closer than this share of the view to its edge.
const MARGIN: f32 = 0.2;
/// Closer than this to the goal, the view jumps there, so a still pointer ends in a still picture.
const SNAP: f32 = 0.001;

#[derive(Debug)]
pub struct Zoom {
    goal: View,
    view: View,
    last_t: Option<i64>,
    active_t: i64,
    at: (f32, f32),
    buttons: u8,
}

impl Default for Zoom {
    fn default() -> Self {
        Self { goal: View::WHOLE, view: View::WHOLE, last_t: None, active_t: 0, at: (-1.0, -1.0), buttons: 0 }
    }
}

impl Zoom {
    pub fn view(&self) -> View {
        self.view
    }

    /// Takes the pointer at media time `t_ms`, as a fraction of the picture, and the buttons held
    /// ([`crate::pointer`]). Returns the view when it changed. A pointer outside the picture is ignored.
    pub fn update(&mut self, t_ms: i64, at: (f32, f32), buttons: u8) -> Option<View> {
        let inside = (0.0..=1.0).contains(&at.0) && (0.0..=1.0).contains(&at.1);
        let pressed = buttons & LEFT != 0 && self.buttons & LEFT == 0;
        self.buttons = buttons;
        if inside && pressed {
            self.active_t = t_ms;
            let w = SCALE;
            self.goal = View { x: (at.0 - w / 2.0).clamp(0.0, 1.0 - w), y: (at.1 - w / 2.0).clamp(0.0, 1.0 - w), w };
        } else if inside && self.goal.zoomed() && at != self.at {
            self.active_t = t_ms;
            self.goal = follow(self.goal, at);
        }
        self.at = at;
        if self.goal.zoomed() && t_ms - self.active_t >= IDLE_MS {
            self.goal = View::WHOLE;
        }
        let dt = self.last_t.map_or(0, |last| t_ms - last).max(0);
        self.last_t = Some(t_ms);
        let k = 1.0 - (-(dt as f32) / EASE_MS).exp();
        let ease = |from: f32, to: f32| from + (to - from) * k;
        let (v, g) = (self.view, self.goal);
        let mut next = View { x: ease(v.x, g.x), y: ease(v.y, g.y), w: ease(v.w, g.w) };
        if (next.x - g.x).abs().max((next.y - g.y).abs()).max((next.w - g.w).abs()) < SNAP {
            next = g;
        }
        (next != self.view).then(|| {
            self.view = next;
            next
        })
    }
}

/// Moves the view just enough to keep the pointer `MARGIN` inside it, and inside the picture.
fn follow(v: View, at: (f32, f32)) -> View {
    let m = v.w * MARGIN;
    let axis = |origin: f32, p: f32| {
        let shifted = if p < origin + m {
            p - m
        } else if p > origin + v.w - m {
            p + m - v.w
        } else {
            origin
        };
        shifted.clamp(0.0, 1.0 - v.w)
    };
    View { x: axis(v.x, at.0), y: axis(v.y, at.1), w: v.w }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `zoom` with the pointer at `at` from `from` to `to` ms in 10 ms steps; returns the last view.
    fn hold(zoom: &mut Zoom, (from, to): (i64, i64), at: (f32, f32), buttons: u8) -> View {
        (from..=to).step_by(10).for_each(|t| {
            zoom.update(t, at, buttons);
        });
        zoom.view()
    }

    #[test]
    fn a_click_zooms_toward_it_and_stays_inside_the_picture() {
        let mut zoom = Zoom::default();
        hold(&mut zoom, (0, 100), (0.5, 0.5), 0);
        assert_eq!(zoom.view(), View::WHOLE);
        hold(&mut zoom, (110, 120), (0.5, 0.5), LEFT);
        let v = hold(&mut zoom, (130, 1500), (0.5, 0.5), 0);
        assert_eq!(v, View { x: 0.25, y: 0.25, w: 0.5 });
        // A click in a corner shows that corner, not beyond it.
        hold(&mut zoom, (1510, 1520), (0.95, 0.02), LEFT);
        let v = hold(&mut zoom, (1530, 3000), (0.95, 0.02), 0);
        assert_eq!(v, View { x: 0.5, y: 0.0, w: 0.5 });
    }

    #[test]
    fn the_view_follows_the_pointer_and_returns_when_idle() {
        let mut zoom = Zoom::default();
        hold(&mut zoom, (0, 10), (0.5, 0.5), LEFT);
        hold(&mut zoom, (20, 1000), (0.5, 0.5), 0);
        // Near the right edge of the view (0.25..0.75, margin 0.1) it moves just enough.
        let v = hold(&mut zoom, (1010, 2000), (0.7, 0.5), 0);
        assert!((v.x - 0.3).abs() < 1e-6 && v.y == 0.25, "{v:?}");
        // Within the margin nothing moves.
        assert_eq!(hold(&mut zoom, (2010, 2500), (0.5, 0.5), 0), v);
        // Three seconds after the last move, the whole picture again, and then nothing changes.
        assert_eq!(hold(&mut zoom, (2510, 6000), (0.5, 0.5), 0), View::WHOLE);
        assert_eq!(zoom.update(6010, (0.5, 0.5), 0), None);
    }

    #[test]
    fn the_view_eases_and_ignores_a_pointer_outside() {
        let mut zoom = Zoom::default();
        assert_eq!(zoom.update(0, (1.5, 0.5), LEFT), None);
        hold(&mut zoom, (10, 20), (1.5, 0.5), 0);
        let first = zoom.update(30, (0.5, 0.5), LEFT).unwrap();
        assert!(first.w < 1.0 && first.w > 0.9, "one step goes part of the way: {first:?}");
    }
}
