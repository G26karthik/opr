//! Decides at every tick whether a frame has to be encoded, and at which quality.
//!
//! Screens are mostly static. Encoding only what changed makes static time almost free on every
//! encoder. Two exceptions keep the result good: a settled picture is encoded once more at higher
//! quality, so that text is sharp when there is time to read it, and a repeat is written
//! regularly so that players can seek and a crash loses little.
//!
//! The quantiser is chosen here rather than by the encoder: hardware encoders differ widely in
//! how they treat bitrate targets, but all of them honour a QP per frame.

use crate::{platform::Quality, video::FrameHint};

const MS: i64 = 1_000_000;
/// Quiet time after which the picture counts as settled.
const SETTLE: i64 = 200 * MS;
/// Longest gap between two encoded frames.
const MAX_GAP: i64 = 1000 * MS;
/// A key frame follows after this much continuous motion. Seeking decodes from the last key frame,
/// so what counts is the number of frames, and a static screen needs far fewer key frames.
const GOP_SECONDS: u32 = 10;
/// ... but never later than this, for players that only jump to key frames.
const MAX_GOP: i64 = 30_000 * MS;
/// How far the quantiser may rise to respect the bitrate cap; 6 steps halve the bitrate.
const MAX_PENALTY: f64 = 18.0;

pub struct Scheduler {
    /// QP while the picture changes, and for the one frame after it settled.
    motion_qp: u8,
    settled_qp: u8,
    /// Bits per second that may be exceeded only briefly.
    cap: f64,
    /// Bits spent above the cap so far, drained at the rate of the cap.
    debt: f64,
    now: i64,
    last_change: i64,
    last_frame: Option<i64>,
    last_key: i64,
    /// Frames since the last key frame, and how many there may be.
    gop: u32,
    max_gop: u32,
    settled: bool,
}

impl Scheduler {
    pub fn new(quality: Quality, (w, h): (u32, u32), fps: u32) -> Self {
        let (motion_qp, settled_qp, bits_per_pixel) = match quality {
            Quality::Compact => (30, 24, 0.06),
            Quality::Automatic => (26, 20, 0.12),
            Quality::High => (21, 16, 0.3),
        };
        let cap = bits_per_pixel * (w * h * fps) as f64;
        Self {
            motion_qp,
            settled_qp,
            cap,
            debt: 0.0,
            now: 0,
            last_change: 0,
            last_frame: None,
            last_key: 0,
            gop: 0,
            max_gop: GOP_SECONDS * fps,
            settled: false,
        }
    }

    /// `now` is media time. Returns `None` when the tick needs no frame.
    pub fn tick(&mut self, now: i64, changed: bool) -> Option<FrameHint> {
        self.debt = (self.debt - self.cap * (now - self.now) as f64 / 1e9).max(0.0);
        self.now = now;
        if changed {
            self.last_change = now;
            self.settled = false;
        }
        let key = self.last_frame.is_none() || self.gop >= self.max_gop || now - self.last_key >= MAX_GOP;
        let settle = !changed && !self.settled && now - self.last_change >= SETTLE;
        let due = self.last_frame.is_none_or(|t| now - t >= MAX_GAP);
        if !(changed || settle || due) {
            return None;
        }
        self.last_frame = Some(now);
        self.gop += 1;
        if key {
            self.last_key = now;
            self.gop = 1;
        }
        self.settled |= settle;
        // A repeat of a settled picture must not be coarser than what it repeats.
        let qp = if self.settled {
            self.settled_qp
        } else {
            // One second at the cap is free; every further third of a second costs one step.
            let penalty = (self.debt / self.cap - 1.0).max(0.0) * 3.0;
            self.motion_qp + penalty.min(MAX_PENALTY) as u8
        };
        Some(FrameHint { key, qp })
    }

    /// Reports the size of every encoded packet.
    pub fn spent(&mut self, bytes: usize) {
        self.debt += bytes as f64 * 8.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scheduler() -> Scheduler {
        Scheduler::new(Quality::Automatic, (1920, 1080), 30)
    }

    #[test]
    fn static_screen_costs_one_refinement_and_a_repeat_per_second() {
        let mut s = scheduler();
        let hints: Vec<_> = (0..300).filter_map(|i| s.tick(i * 33 * MS, i == 0).map(|h| (i * 33, h))).collect();
        assert_eq!(hints[0], (0, FrameHint { key: true, qp: s.motion_qp }));
        assert!((200..240).contains(&hints[1].0));
        assert!(hints[1..].iter().all(|h| h.1.qp == s.settled_qp));
        assert!(hints.windows(2).all(|w| w[1].0 - w[0].0 <= 1033));
        assert!(hints.len() <= 12);
        assert!(
            (300..1000)
                .all(|i| s.tick(i * 33 * MS, false).is_none_or(|h| h.key == (i * 33 >= 30_000 && i * 33 < 31_000)))
        );
    }

    #[test]
    fn continuous_change_encodes_every_tick_with_periodic_keys() {
        let mut s = scheduler();
        let hints: Vec<_> = (0..600).map(|i| s.tick(i * 33_333_333, true).unwrap()).collect();
        assert!(hints.iter().all(|h| h.qp == s.motion_qp));
        assert_eq!(hints.iter().filter(|h| h.key).count(), 2); // at 0 s and 10 s
    }

    #[test]
    fn demanding_content_settles_near_the_bitrate_cap() {
        let mut s = scheduler();
        // An encoder that would need four times the cap at the normal QP.
        let (mut total, mut late) = (0.0, 0.0);
        for i in 0..1800 {
            let hint = s.tick(i * 33_333_333, true).unwrap();
            let bits = 4.0 * s.cap / 30.0 * 2f64.powf((s.motion_qp as f64 - hint.qp as f64) / 6.0);
            s.spent((bits / 8.0) as usize);
            total += bits;
            if i >= 900 {
                late += bits;
            }
        }
        assert!((0.9..1.1).contains(&(late / 30.0 / s.cap)), "{}", late / 30.0 / s.cap);
        assert!(total / 60.0 / s.cap < 1.2);
    }
}
