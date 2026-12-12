//! Audio/video sync scene: a full white flash for 1/15 s at the start of every second (the player
//! plays a beep at the same instant), and a bar that grows through the rest of the second so that
//! every frame differs from the one before.
use crate::gfx::{Canvas, Rect};
use crate::scenes::SceneImpl;

const DARK: [u8; 3] = [24, 24, 24];
const WHITE: [u8; 3] = [255, 255, 255];
const BAR: [u8; 3] = [90, 160, 255];

pub struct AvSync {
    pub w: i32,
    pub h: i32,
}

impl AvSync {
    fn band(&self) -> Rect {
        Rect::new(0, self.h * 3 / 4, self.w, self.h / 8)
    }
}

/// Frames of the flash, and the position within the second.
fn phase(f: u64, fps: f64) -> (u64, u64) {
    let n = fps.round() as u64;
    (f % n, (n / 15).max(1))
}

impl SceneImpl for AvSync {
    fn render(&self, f: u64, fps: f64, cv: &mut Canvas) {
        let (at, flash) = phase(f, fps);
        if at < flash {
            return cv.fill(Rect::new(0, 0, self.w, self.h), WHITE);
        }
        cv.fill(Rect::new(0, 0, self.w, self.h), DARK);
        let band = self.band();
        cv.fill(Rect::new(0, band.y, self.w * (at as i32 + 1) / fps.round() as i32, band.h), BAR);
    }

    fn dirty(&self, f: u64, fps: f64) -> Vec<Rect> {
        let (at, flash) = phase(f, fps);
        match at {
            0 => vec![Rect::new(0, 0, self.w, self.h)],
            _ if at < flash => vec![],
            _ if at == flash => vec![Rect::new(0, 0, self.w, self.h)],
            _ => vec![self.band()],
        }
    }
}
