//! Makes a smaller copy of a finished recording for sharing: the video is decoded and encoded again
//! with a quantiser steered by a byte budget, the mixed sound is copied or encoded at a lower rate.
//! The recording itself is only read. Windows only so far: elsewhere nothing is offered.

#[cfg(not(windows))]
use crate::Result;
#[cfg(not(windows))]
use std::path::Path;

/// The sizes offered, decimal megabytes: under both readings of a service's "10 MB".
pub const TARGETS: [u64; 3] = [10_000_000, 25_000_000, 50_000_000];

/// The lowest rate the Windows AAC encoder takes.
const AAC_BITRATE: u32 = 96_000;
/// Below this many video bits per second a copy is not offered.
const MIN_VIDEO_BITRATE: f64 = 50_000.0;
/// The quantiser the recordings are assumed to have (Automatic and High at rest); only the start of a pass.
const SOURCE_QP: f64 = 24.0;
/// A pass whose mean quantiser goes above this gives up for the next smaller size: text gets hard to read.
const UNREADABLE_QP: u8 = 40;
/// The same for the first pass of a smooth picture, which loses less by being smaller than by being coded this
/// coarsely (VMAF 76 at quantiser 43 and 1080p, 89 at 28 and 720p).
const COARSE_QP: u8 = 36;
/// The frame rate of the last resort.
const LAST_FPS: u32 = 10;
/// Re-encoding finer than this only copies the original's noise.
const FINEST_QP: f64 = 20.0;

/// What a recording holds, read from its index.
#[derive(Clone, Debug)]
pub struct Probe {
    pub file_bytes: u64,
    pub video_bytes: u64,
    /// The first (mixed) sound track; 0 without sound.
    pub audio_bytes: u64,
    pub size: (u32, u32),
    /// Start of every frame and the end of the last one, ns.
    pub times: Vec<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plan {
    /// Bytes the new video stream aims for.
    pub video_bytes: u64,
    /// Encode the sound again, at `AAC_BITRATE`; otherwise it is copied.
    pub recode_audio: bool,
    pub size: (u32, u32),
    /// Most frames a second; 0 keeps every frame.
    pub fps: u32,
    /// The quantiser to start from.
    pub qp: u8,
    /// Video or games rather than text: halving loses next to nothing, found by the first pass.
    pub smooth: bool,
}

/// Which frames stay at `fps` a second (0: all): one per interval, and always the one that stays on
/// screen for at least an interval, so that what is read on a still screen is the latest picture.
pub fn keep(times: &[i64], fps: u32) -> Vec<bool> {
    let frames = times.len().saturating_sub(1);
    if fps == 0 {
        return vec![true; frames];
    }
    let step = 1_000_000_000 / i64::from(fps);
    let mut due = times[0];
    (0..frames)
        .map(|i| {
            let kept = times[i] >= due - step / 4 || times[i + 1] - times[i] >= step;
            if kept {
                due = due.max(times[i]) + step;
            }
            kept
        })
        .collect()
}

impl Plan {
    /// The mean quantiser above which this plan is given up for `smaller`.
    pub fn limit(&self, source: (u32, u32)) -> u8 {
        if self.smooth && self.size == source { COARSE_QP } else { UNREADABLE_QP }
    }

    /// The next smaller way, for a pass that could not fit readably.
    ///
    /// Text and windows: half the size, then also fewer frames. Frames are dropped last: scrolling then moves
    /// further from frame to frame than the encoder searches, which made a scrolling screen four times larger,
    /// not smaller (docs/dev/research/smaller-copy.md). Halving keeps every pixel of the copy the mean of four, which
    /// motion search still follows; 2/3 does not.
    ///
    /// Smooth pictures: 2/3, then half, then a third (half where a third is under 360 rows) with fewer frames.
    pub fn smaller(self, source: (u32, u32)) -> Option<Plan> {
        let part = |n: u32, d: u32| {
            let side = |v: u32| (v * n / (d * 2) * 2).max(2);
            (side(source.0), side(source.1))
        };
        let next = |size, fps| Some(Plan { size, fps, qp: self.qp.saturating_sub(6).max(28), ..self });
        if self.fps > 0 {
            None
        } else if self.size == source {
            next(if self.smooth { part(2, 3) } else { part(1, 2) }, 0)
        } else if self.smooth && self.size == part(2, 3) {
            next(part(1, 2), 0)
        } else {
            let third = part(1, 3);
            next(if self.smooth && third.1 >= 360 { third } else { self.size }, LAST_FPS)
        }
    }
}

/// How to fit `probe` into `target` bytes: the first pass, at the recording's size with every frame; None
/// when the video would be left next to nothing or nothing would be gained.
pub fn plan(probe: &Probe, target: u64) -> Option<Plan> {
    let frames = probe.times.len().checked_sub(1).filter(|&n| n > 0)?;
    let seconds = (probe.times[frames] - probe.times[0]) as f64 / 1e9;
    if target >= probe.file_bytes || seconds <= 0.0 || probe.video_bytes == 0 {
        return None;
    }
    // Copying loses nothing: done while the sound is a small part of the target or already at the lowest rate.
    let recode_audio = probe.audio_bytes > target / 8 && probe.audio_bytes as f64 * 8.0 / seconds > 100_000.0;
    let audio = if recode_audio { f64::from(AAC_BITRATE) / 8.0 * seconds * 1.02 } else { probe.audio_bytes as f64 };
    // The index: per frame, per sound packet (47 a second) and per fragment (one a second).
    let sound = if probe.audio_bytes > 0 { 47.0 * 6.0 } else { 0.0 };
    let overhead = 4096.0 + 24.0 * frames as f64 + (sound + 200.0) * seconds;
    let video = (target as f64 - audio - overhead) * 0.95;
    if video < MIN_VIDEO_BITRATE / 8.0 * seconds {
        return None;
    }
    let qp = (SOURCE_QP + 6.0 * (probe.video_bytes as f64 / video).log2()).clamp(FINEST_QP, f64::from(UNREADABLE_QP));
    let qp = qp.round() as u8;
    Some(Plan { video_bytes: video as u64, recode_audio, size: probe.size, fps: 0, qp, smooth: false })
}

/// The quantiser of the frames, steered so that the video ends at its budget. Bytes are compared with the
/// share of the original's bytes that the same frames had, which says where the picture is busy.
pub struct Rate {
    qp: f64,
    /// Bytes and shares of the whole video, and of the frames encoded so far.
    budget: f64,
    total: f64,
    spent: f64,
    done: f64,
    /// The same over about the last 30 frames.
    recent: (f64, f64),
}

impl Rate {
    pub fn new(start: u8, budget: u64, total: f64) -> Self {
        Self { qp: f64::from(start), budget: budget as f64, total, spent: 0.0, done: 0.0, recent: (0.0, 0.0) }
    }

    pub fn qp(&self) -> u8 {
        self.qp.round() as u8
    }

    /// An encoded frame of `bytes` bytes whose share was `share`.
    pub fn packet(&mut self, bytes: usize, share: f64) {
        let bytes = bytes as f64;
        (self.spent, self.done) = (self.spent + bytes, self.done + share);
        self.recent = (self.recent.0 * (29.0 / 30.0) + bytes, self.recent.1 * (29.0 / 30.0) + share);
        if self.recent.1 <= 0.0 {
            return;
        }
        // Bytes per share lately, against what the rest of the budget allows the rest of the video.
        let left =
            (self.budget - self.spent).max(self.budget * 0.001) / (self.total - self.done).max(self.total * 0.02);
        let off = (self.recent.0 / self.recent.1 / left).log2().clamp(-3.0, 3.0);
        // It integrates, so no error stays; slow enough that the average over 30 frames can follow.
        self.qp = (self.qp + off / 20.0).clamp(FINEST_QP, 51.0);
    }
}

/// What a finished copy came out as.
#[derive(Clone, Copy, Debug)]
pub struct Made {
    pub bytes: u64,
    pub size: (u32, u32),
    /// The size is below the recording's.
    pub scaled: bool,
    /// The frame rate limit; 0 when every frame was kept.
    pub fps: u32,
    /// The sound was encoded again at a lower rate.
    pub recode_audio: bool,
    /// Mean quantiser of the frames; above about 36 small text gets hard to read.
    pub qp: u8,
}

#[cfg(windows)]
mod run;
#[cfg(windows)]
pub use run::{offers, shrink};

#[cfg(not(windows))]
pub fn offers(_: &Path) -> Vec<u64> {
    Vec::new()
}

#[cfg(not(windows))]
pub fn shrink(_: &Path, _: &Path, _: u64, _: &mut dyn FnMut(f32) -> bool) -> Result<Made> {
    Err(crate::Error::Unsupported("smaller copies are made on Windows only so far".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: i64 = 1_000_000_000;

    /// A 1080p30 recording of `seconds` with the sound at 128 kbit/s.
    fn probe(seconds: i64, video_bytes: u64) -> Probe {
        let audio_bytes = 16_000 * seconds as u64;
        Probe {
            file_bytes: video_bytes + audio_bytes + 100_000,
            video_bytes,
            audio_bytes,
            size: (1920, 1080),
            times: (0..=seconds * 30).map(|i| i * S / 30).collect(),
        }
    }

    #[test]
    fn only_a_smaller_target_that_can_be_met_is_planned() {
        let p = probe(60, 30_000_000);
        assert!(plan(&p, 50_000_000).is_none(), "nothing to gain");
        let near = plan(&p, 25_000_000).unwrap();
        assert!((near.size, near.fps, near.recode_audio) == ((1920, 1080), 0, false), "{near:?}");
        assert!(near.qp <= 28 && near.video_bytes < 25_000_000 - p.audio_bytes, "{near:?}");
        // Twenty minutes: the sound alone at the lowest rate is over 14 MB.
        let long = probe(1200, 300_000_000);
        assert!(plan(&long, 10_000_000).is_none());
        let fits = plan(&long, 50_000_000).unwrap();
        assert!(fits.recode_audio, "{fits:?}");
    }

    #[test]
    fn the_size_halves_before_frames_are_dropped() {
        let first = plan(&probe(60, 30_000_000), 10_000_000).unwrap();
        assert_eq!((first.size, first.fps), ((1920, 1080), 0));
        let half = first.smaller((1920, 1080)).unwrap();
        assert_eq!((half.size, half.fps), ((960, 540), 0));
        let last = half.smaller((1920, 1080)).unwrap();
        assert_eq!((last.size, last.fps), ((960, 540), 10));
        assert_eq!(last.smaller((1920, 1080)), None);
        // Odd halves come out even.
        assert_eq!(Plan { size: (1366, 766), ..first }.smaller((1366, 766)).unwrap().size, (682, 382));
    }

    #[test]
    fn a_smooth_picture_gets_smaller_in_more_steps() {
        let mut plan = Plan { smooth: true, ..plan(&probe(60, 30_000_000), 10_000_000).unwrap() };
        let mut steps = Vec::new();
        while let Some(next) = plan.smaller((1920, 1080)) {
            plan = next;
            steps.push((plan.size, plan.fps));
        }
        assert_eq!(steps, [((1280, 720), 0), ((960, 540), 0), ((640, 360), 10)]);
        // A third of 720p is too small to show anything.
        let small = Plan { smooth: true, size: (640, 360), fps: 0, ..plan };
        assert_eq!(small.smaller((1280, 720)).map(|p| (p.size, p.fps)), Some(((640, 360), 10)));
    }

    #[test]
    fn a_dropped_frame_never_leaves_an_old_picture_on_screen() {
        // Typing at 30 a second, then two seconds of nothing, then one more picture.
        let times: Vec<i64> = [0, 1, 2, 3, 4, 5, 6, 66, 67].iter().map(|f| f * S / 30).collect();
        let kept = keep(&times, 10);
        assert_eq!(kept, [true, false, false, true, false, false, true, true]);
        assert_eq!(keep(&times, 0), [true; 8]);
    }

    #[test]
    fn the_video_ends_at_its_budget_however_wrong_the_start_was() {
        // An encoder whose frames halve every 6 quantiser steps and need `needed` for the budget, with busy and
        // still stretches and a large frame every 300.
        for (start, needed) in [(28, 38.0), (28, 24.0), (40, 30.0), (28, 28.0)] {
            let share = |i: u32| {
                if i.is_multiple_of(300) {
                    40.0
                } else if i % 900 < 300 {
                    8.0
                } else {
                    1.0
                }
            };
            let total: f64 = (0..9000).map(share).sum();
            let budget = 9_000_000;
            let mut rate = Rate::new(start, budget, total);
            let mut spent = 0.0;
            for i in 0..9000 {
                let size = share(i) / total * budget as f64 * f64::exp2((needed - f64::from(rate.qp())) / 6.0);
                spent += size;
                rate.packet(size as usize, share(i));
            }
            let off = spent / budget as f64;
            assert!((0.9..1.05).contains(&off), "start {start}, needs {needed}: {off:.2} of the budget");
        }
    }
}
