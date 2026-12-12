//! Decides at every tick whether a frame has to be encoded, and how.
//!
//! Screens are mostly static. Encoding only what changed makes static time almost free on every
//! encoder, independent of its rate control. Two exceptions keep the result good:
//! a settled picture is re-encoded once at higher quality, and a repeat is written regularly so
//! that players can seek and a crash loses little.

use crate::video::FrameHint;

const MS: i64 = 1_000_000;

pub struct Scheduler {
    /// Quiet time after which the picture counts as settled.
    pub settle: i64,
    /// Longest gap between two encoded frames.
    pub max_gap: i64,
    /// Longest distance between two key frames.
    pub max_gop: i64,
    last_change: i64,
    last_frame: Option<i64>,
    last_key: i64,
    refined: bool,
}

impl Default for Scheduler {
    fn default() -> Self {
        Self {
            settle: 200 * MS,
            max_gap: 1000 * MS,
            max_gop: 10_000 * MS,
            last_change: 0,
            last_frame: None,
            last_key: 0,
            refined: false,
        }
    }
}

impl Scheduler {
    /// `now` is media time. Returns `None` when the tick needs no frame.
    pub fn tick(&mut self, now: i64, changed: bool) -> Option<FrameHint> {
        if changed {
            self.last_change = now;
            self.refined = false;
        }
        let key = self.last_frame.is_none() || now - self.last_key >= self.max_gop;
        let refine = !changed && !self.refined && now - self.last_change >= self.settle;
        let due = self.last_frame.is_none_or(|t| now - t >= self.max_gap);
        if !(changed || refine || due) {
            return None;
        }
        self.last_frame = Some(now);
        if key {
            self.last_key = now;
        }
        self.refined |= refine;
        Some(FrameHint { key, refine })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_screen_costs_one_refinement_and_a_repeat_per_second() {
        let mut s = Scheduler::default();
        let hints: Vec<_> = (0..300).filter_map(|i| s.tick(i * 33 * MS, i == 0).map(|h| (i * 33, h))).collect();
        assert_eq!(hints[0], (0, FrameHint { key: true, refine: false }));
        assert!(hints[1].1.refine && hints[1].0 >= 200 && hints[1].0 < 240);
        assert_eq!(hints.iter().filter(|h| h.1.refine).count(), 1);
        assert!(hints.windows(2).all(|w| w[1].0 - w[0].0 <= 1033));
        assert!(hints.len() <= 12);
    }

    #[test]
    fn continuous_change_encodes_every_tick_with_periodic_keys() {
        let mut s = Scheduler::default();
        let hints: Vec<_> = (0..601).map(|i| s.tick(i * 33_333_333, true).unwrap()).collect();
        assert!(hints.iter().all(|h| !h.refine));
        assert_eq!(hints.iter().filter(|h| h.key).count(), 2); // 0 s and 10 s; 20 s is just past the end
    }
}
