//! The geometry of marking an area: what a press grabs, and the rectangle after a drag.
//! Everything is in physical pixels of one display.

use opr_engine::frame::Rect;

/// What the pointer holds. `Edge(dx, dy)` names the side or corner: -1 is left or top, 1 right or bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grab {
    Create,
    Move,
    Edge(i8, i8),
}

/// Smallest area that can be confirmed.
pub const MIN: u32 = 16;

pub fn hit(selection: Option<Rect>, p: (f32, f32), slack: f32) -> Grab {
    let Some(r) = selection else { return Grab::Create };
    let (left, top, right, bottom) = (r.x as f32, r.y as f32, (r.x + r.w as i32) as f32, (r.y + r.h as i32) as f32);
    if p.0 < left - slack || p.0 > right + slack || p.1 < top - slack || p.1 > bottom + slack {
        return Grab::Create;
    }
    let side = |v: f32, lo: f32, hi: f32| match () {
        _ if (v - lo).abs() <= slack => -1,
        _ if (v - hi).abs() <= slack => 1,
        _ => 0,
    };
    match (side(p.0, left, right), side(p.1, top, bottom)) {
        (0, 0) => Grab::Move,
        (dx, dy) => Grab::Edge(dx, dy),
    }
}

/// The selection while the pointer moves from `start` to `now`; `origin` is the selection at the press.
pub fn drag(grab: Grab, origin: Option<Rect>, start: (f32, f32), now: (f32, f32), bounds: (u32, u32)) -> Rect {
    let (bw, bh) = (bounds.0 as f32, bounds.1 as f32);
    let (dx, dy) = (now.0 - start.0, now.1 - start.1);
    let o = origin.unwrap_or(Rect { x: 0, y: 0, w: 0, h: 0 });
    let (ox, oy, or, ob) = (o.x as f32, o.y as f32, (o.x + o.w as i32) as f32, (o.y + o.h as i32) as f32);
    let (x0, y0, x1, y1) = match grab {
        Grab::Create => (start.0, start.1, now.0, now.1),
        Grab::Move => {
            let (mx, my) = (dx.clamp(-ox, bw - or), dy.clamp(-oy, bh - ob));
            (ox + mx, oy + my, or + mx, ob + my)
        }
        Grab::Edge(ex, ey) => (
            if ex < 0 { ox + dx } else { ox },
            if ey < 0 { oy + dy } else { oy },
            if ex > 0 { or + dx } else { or },
            if ey > 0 { ob + dy } else { ob },
        ),
    };
    let (left, right) = (x0.min(x1).clamp(0.0, bw), x0.max(x1).clamp(0.0, bw));
    let (top, bottom) = (y0.min(y1).clamp(0.0, bh), y0.max(y1).clamp(0.0, bh));
    Rect {
        x: left.round() as i32,
        y: top.round() as i32,
        w: (right - left).round() as u32,
        h: (bottom - top).round() as u32,
    }
}

/// The area to record: at least `MIN` in both directions and even, as video needs.
pub fn confirm(selection: Rect) -> Option<Rect> {
    (selection.w >= MIN && selection.h >= MIN).then_some(Rect { w: selection.w & !1, h: selection.h & !1, ..selection })
}

pub fn size_text(r: Rect) -> String {
    format!("{} \u{d7} {}", r.w, r.h)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: (u32, u32) = (1920, 1080);
    const SEL: Rect = Rect { x: 100, y: 100, w: 400, h: 300 };

    #[test]
    fn a_press_grabs_what_is_under_it() {
        assert_eq!(hit(None, (5.0, 5.0), 8.0), Grab::Create);
        assert_eq!(hit(Some(SEL), (300.0, 250.0), 8.0), Grab::Move);
        assert_eq!(hit(Some(SEL), (503.0, 250.0), 8.0), Grab::Edge(1, 0));
        assert_eq!(hit(Some(SEL), (98.0, 102.0), 8.0), Grab::Edge(-1, -1));
        assert_eq!(hit(Some(SEL), (300.0, 405.0), 8.0), Grab::Edge(0, 1));
        assert_eq!(hit(Some(SEL), (700.0, 250.0), 8.0), Grab::Create);
    }

    #[test]
    fn a_new_area_follows_the_pointer_in_any_direction_and_stays_on_screen() {
        let r = drag(Grab::Create, None, (400.0, 300.0), (200.0, 100.0), SCREEN);
        assert_eq!(r, Rect { x: 200, y: 100, w: 200, h: 200 });
        let r = drag(Grab::Create, None, (1800.0, 1000.0), (2500.0, 1500.0), SCREEN);
        assert_eq!(r, Rect { x: 1800, y: 1000, w: 120, h: 80 });
    }

    #[test]
    fn moving_keeps_the_size_and_stops_at_the_edges() {
        let r = drag(Grab::Move, Some(SEL), (300.0, 200.0), (350.0, 180.0), SCREEN);
        assert_eq!(r, Rect { x: 150, y: 80, ..SEL });
        let r = drag(Grab::Move, Some(SEL), (300.0, 200.0), (-900.0, 5000.0), SCREEN);
        assert_eq!(r, Rect { x: 0, y: 780, ..SEL });
    }

    #[test]
    fn an_edge_resizes_and_can_cross_the_opposite_one() {
        let r = drag(Grab::Edge(1, 1), Some(SEL), (500.0, 400.0), (600.0, 450.0), SCREEN);
        assert_eq!(r, Rect { w: 500, h: 350, ..SEL });
        let r = drag(Grab::Edge(-1, 0), Some(SEL), (100.0, 250.0), (600.0, 250.0), SCREEN);
        assert_eq!(r, Rect { x: 500, w: 100, ..SEL });
    }

    #[test]
    fn confirming_needs_a_usable_even_area() {
        assert_eq!(confirm(Rect { x: 3, y: 4, w: 15, h: 100 }), None);
        assert_eq!(confirm(Rect { x: 3, y: 4, w: 101, h: 99 }), Some(Rect { x: 3, y: 4, w: 100, h: 98 }));
        assert_eq!(size_text(SEL), "400 \u{d7} 300");
    }
}
