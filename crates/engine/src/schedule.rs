//! Decides at every tick whether a frame has to be encoded, and at which quality.
//!
//! Screens are mostly static, so unchanged ticks are not encoded: that alone halves typical files.
//! A repeat is still written regularly, so that a crash loses little.
//!
//! Sustained heavy change (video, transitions) raises the quantiser until the bitrate respects the
//! cap. Automatic starts earlier and goes less far: text that stands still costs tens of kbit/s at
//! High's quantiser, so only while a lot keeps changing does it give up four steps. When the picture
//! comes to rest after that, it is encoded once more at the normal quality, so that text is sharp when
//! there is time to read it. After light change this would only cost bytes (measured:
//! docs/dev/research/compression.md), so it does not happen.
//!
//! A small change (typing, a caret, a cursor) is encoded at the normal quality even during heavy change:
//! it costs little, and the text being typed stays readable. The rest of the picture keeps its blur
//! until the sharp pass at rest.
//!
//! Maximum and Custom do none of this: their quantiser is fixed (`Quality::fixed_qp`), so neither the cap nor
//! motion lowers the quality. They still skip unchanged frames, which loses nothing.
//!
//! The quantiser is chosen here rather than by the encoder: hardware encoders differ widely in
//! how they treat bitrate targets, but all of them honour a QP per frame.

use crate::{
    platform::Quality,
    video::{Change, FrameHint},
};

const MS: i64 = 1_000_000;
/// Quiet time after which the picture counts as settled.
const SETTLE: i64 = 200 * MS;
/// Longest gap between two encoded frames.
const MAX_GAP: i64 = 1000 * MS;
/// Longest distance between two key frames on a static screen, for players that only jump to
/// key frames.
const MAX_GOP: i64 = 30_000 * MS;
/// Seconds of bitrate at the cap that a burst may spend before the quality drops.
const BURST: f64 = 0.5;
/// How far the quantiser may rise to respect the bitrate cap; 6 steps halve the bitrate.
const MAX_PENALTY: f64 = 18.0;
/// The rate, as a share of the cap, above which Automatic starts to give up its steps.
const EASY: f64 = 0.125;
/// The camera is coded this many quantiser steps above the base: its noise is not worth the base quality. 2 is
/// the knee of bytes against camera VMAF (docs/dev/research/compression.md section 9.4). A frame that only the camera
/// changed gets them whole; on the others the encoders that can set a region's quantiser get the difference
/// (`FrameHint::camera`), so that the face does not change quality with the screen (section 9.3).
const CAMERA_QP: u8 = 2;
/// How many steps finer than the rest of the picture the camera may be.
const CAMERA_FINER: i16 = 6;
/// A change below this share of the picture counts as small; above it, a new picture (see `refs`).
pub(crate) const SMALL: f32 = 1.0 / 64.0;

pub struct Scheduler {
    /// Shortest average distance between two frames.
    step: i64,
    /// When the next frame is due at the full frame rate.
    next: i64,
    base_qp: u8,
    /// Steps added to changing frames of a screen viewed below its size (`viewed_at`).
    view_steps: f64,
    /// Whether sustained heavy change may raise the quantiser; false for a fixed quantiser.
    adaptive: bool,
    /// Whether raised quantisers left blur that no frame at the base quantiser has replaced yet.
    blurred: bool,
    /// Bits per second that may be exceeded only briefly.
    cap: f64,
    /// Bits spent above the cap so far, drained at the rate of the cap.
    debt: f64,
    /// The same for the lower rate at which `easy_steps` are given up.
    easy_debt: f64,
    /// The same as `debt` for the frames that only the camera changed: they are not the screen's load, and a
    /// large noisy bubble alone can exceed the cap (measured: twice the cap at 1080p60).
    camera_debt: f64,
    /// Steps that sustained heavy change may cost before the cap itself matters.
    easy_steps: f64,
    now: i64,
    last_change: i64,
    /// Whether the last two screen changes followed each other within a frame and a half: a video at the recording's
    /// rate, or close to it.
    moving: bool,
    /// Whether the newest frame's bits count toward the debts.
    counted: bool,
    last_frame: Option<i64>,
    last_key: i64,
    /// Frames since the last key frame, and how many there may be: seeking decodes all of them, so
    /// a static screen, which has few, needs far fewer key frames.
    gop: u32,
    max_gop: u32,
}

impl Scheduler {
    pub fn new(quality: Quality, (w, h): (u32, u32), fps: u32) -> Self {
        // Text as sharp as x264 veryfast at CRF 30, 26 and 22 (Automatic only at rest: in heavy change it is
        // as sharp as CRF 26); caps of 3, 6 and 12 Mbit/s at 1080p30.
        let (base_qp, bits_per_pixel, gop_seconds, easy_steps) = match quality {
            Quality::Compact => (32, 0.05, 20, 0.0),
            Quality::Automatic => (24, 0.1, 10, 4.0),
            Quality::High => (24, 0.2, 5, 0.0),
            // The cap is never used (not adaptive); the key frame distance is High's.
            Quality::Maximum | Quality::Custom(_) => (quality.fixed_qp().unwrap_or(24), 0.2, 5, 0.0),
        };
        let cap = bits_per_pixel * (w * h * fps) as f64;
        Self {
            step: 1000 * MS / fps as i64,
            next: 0,
            base_qp,
            view_steps: 0.0,
            adaptive: quality.fixed_qp().is_none(),
            blurred: false,
            cap,
            debt: 0.0,
            easy_debt: 0.0,
            camera_debt: 0.0,
            easy_steps,
            now: 0,
            last_change: 0,
            moving: false,
            counted: true,
            last_frame: None,
            last_key: 0,
            gop: 0,
            max_gop: gop_seconds * fps,
        }
    }

    /// The scheduler of the separate camera file. Its cap is a webcam's, whatever the recording rate: at 60 the
    /// cap doubled while the camera still delivers 30 a second, which kept the quantiser low and the file twice
    /// as big (synthetic, docs/dev/PROGRESS.md).
    // shortcut: a 60 fps camera is thinned to 30 in its own file, give the camera's rate to the scheduler if that matters.
    pub fn camera_file(quality: Quality, size: (u32, u32), fps: u32) -> Self {
        Self::new(quality, size, fps.min(30))
    }

    /// For a screen viewed at `scale` (the display's, 2.0 for 200 %): from 2x up the video is looked at
    /// at half its size, where QP +6 on Automatic costs no sharpness against a 1080p encode of the same
    /// screen (docs/dev/research/compression.md section 11). Measured on Automatic at 2160 only. Only frames
    /// in change get it: the picture at rest is refined at the base quantiser, for playback at full size.
    pub fn viewed_at(mut self, scale: f32) -> Self {
        if self.adaptive && self.easy_steps > 0.0 && scale >= 2.0 {
            self.view_steps = 6.0;
        }
        self
    }

    /// How long from `now` no new frame is needed. A frame may come up to half a step early: content
    /// with the same frame rate as the recording arrives with jitter, and a strict clock would then
    /// record some of its frames twice and miss others.
    pub fn rest(&self, now: i64) -> i64 {
        (self.next - self.step / 2 - now).max(0)
    }

    /// `now` is media time. Returns `None` when the tick needs no frame.
    pub fn tick(&mut self, now: i64, screen: Option<Change>, camera: bool) -> Option<FrameHint> {
        let seconds = (now - self.now) as f64 / 1e9;
        self.debt = (self.debt - self.cap * seconds).max(0.0);
        self.easy_debt = (self.easy_debt - self.cap * EASY * seconds).max(0.0);
        self.camera_debt = (self.camera_debt - self.cap * seconds).max(0.0);
        self.now = now;
        if screen.is_some() {
            self.moving = self.last_frame.is_some() && now - self.last_change < self.step * 3 / 2;
            self.last_change = now;
        }
        // Encoded alone, a camera picture would take the frame of the screen picture that is on its way, and that
        // one would then share the next frame with its successor. It goes along instead, unless the screen has
        // missed two frames.
        let camera = camera && !(screen.is_none() && self.moving && now - self.last_change < 2 * self.step);
        let small = screen.is_some_and(|c| c.area < SMALL);
        let key = self.last_frame.is_none() || self.gop >= self.max_gop || now - self.last_key >= MAX_GOP;
        let settled = now - self.last_change >= SETTLE;
        let refine = settled && self.blurred;
        let due = self.last_frame.is_none_or(|t| now - t >= MAX_GAP);
        if !(screen.is_some() || camera || refine || due) {
            return None;
        }
        self.last_frame = Some(now);
        self.next = self.next.max(now) + self.step;
        self.gop += 1;
        if key {
            self.last_key = now;
            self.gop = 1;
        }
        // Every further third of a second at a limit costs one step.
        let steps = |debt: f64, limit: f64| (debt / limit - BURST).max(0.0) * 3.0;
        let penalty = if settled || small || !self.adaptive {
            0.0
        } else {
            self.view_steps
                + steps(self.debt, self.cap).min(MAX_PENALTY)
                + steps(self.easy_debt, self.cap * EASY).min(self.easy_steps)
        };
        // H.264 ends at 51.
        let qp = (self.base_qp + penalty as u8).min(51);
        let camera_steps =
            if self.adaptive { CAMERA_QP + steps(self.camera_debt, self.cap).min(MAX_PENALTY) as u8 } else { 0 };
        // Key and refine frames re-code the whole picture and stay sharp; `blurred` ignores the offset.
        let coarse = if screen.is_none() && camera && !key && !refine { camera_steps } else { 0 };
        let hint_qp = (qp + coarse).min(51);
        // A fixed quantiser stays fixed over the camera too.
        let delta = if self.adaptive {
            (i16::from((self.base_qp + camera_steps).min(51)) - i16::from(hint_qp)).max(-CAMERA_FINER) as i8
        } else {
            0
        };
        if qp > self.base_qp {
            self.blurred = true;
        } else if !small {
            self.blurred = false;
        }
        // A camera-only frame is the camera's cost, not a sign of heavy screen change.
        self.counted = screen.is_some() || !camera;
        Some(FrameHint { key, qp: hint_qp, camera: delta })
    }

    /// Reports the size of every encoded packet.
    pub fn spent(&mut self, bytes: usize) {
        // A debt beyond the last step would only keep the quality down long after the heavy change has ended.
        let most = |limit: f64, steps: f64| limit * (BURST + (steps + 1.0) / 3.0);
        let (bits, easy) = (bytes as f64 * 8.0, self.cap * EASY);
        if !self.counted {
            self.camera_debt = (self.camera_debt + bits).min(most(self.cap, MAX_PENALTY));
            return;
        }
        self.debt = (self.debt + bits).min(most(self.cap, MAX_PENALTY));
        self.easy_debt = (self.easy_debt + bits).min(most(easy, self.easy_steps));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs 30 ticks per second for `seconds`; `size` gives each frame's bits from its time and hint.
    fn run(
        quality: Quality,
        seconds: i64,
        changed: impl Fn(i64) -> bool,
        size: impl Fn(&Scheduler, FrameHint) -> f64,
    ) -> Vec<(i64, FrameHint, f64)> {
        let mut s = Scheduler::new(quality, (1920, 1080), 30);
        let mut frames = Vec::new();
        for i in 0..seconds * 30 {
            let now = i * 33_333_333;
            if let Some(hint) = s.tick(now, changed(now).then_some(Change::WHOLE), false) {
                let bits = size(&s, hint);
                s.spent((bits / 8.0) as usize);
                frames.push((now / MS, hint, bits / s.cap));
            }
        }
        frames
    }

    #[test]
    fn the_camera_file_is_budgeted_for_a_webcam_not_for_the_screen_rate() {
        // Webcam pictures at 30 a second, each 1.5 times the share of the cap a frame has at 30 fps. At the
        // recording rate of 60 the cap doubles, and the quantiser would stay low: 3.3 KB a frame instead of 1.6
        // at 720p (synthetic, docs/dev/PROGRESS.md).
        let mean = |mut s: Scheduler| {
            let mut qps = Vec::new();
            for i in 0..300 {
                if let Some(hint) = s.tick(i * 33_333_333, Some(Change::WHOLE), false) {
                    s.spent((1280.0 * 720.0 * 0.1 * 1.5 / 8.0) as usize);
                    qps.push(hint.qp as f64);
                }
            }
            qps.iter().sum::<f64>() / qps.len() as f64
        };
        let size = (1280, 720);
        let (at_60, at_30) =
            (mean(Scheduler::new(Quality::Automatic, size, 60)), mean(Scheduler::new(Quality::Automatic, size, 30)));
        assert!(at_60 < at_30, "{at_60} {at_30}");
        assert_eq!(mean(Scheduler::camera_file(Quality::Automatic, size, 60)), at_30);
    }

    #[test]
    fn a_camera_neither_holds_back_the_sharp_pass_nor_lowers_the_screen_quality() {
        // Heavy screen change for 2 s raises the QP; then only the camera changes, at every tick,
        // with big frames. The screen must still settle and be refined at the base QP, and stay there.
        let mut s = Scheduler::new(Quality::Automatic, (1920, 1080), 30);
        let mut after = Vec::new();
        for i in 0..450 {
            let now = i * 33_333_333;
            let screen = i < 60;
            if let Some(hint) = s.tick(now, screen.then_some(Change::WHOLE), !screen) {
                s.spent((s.cap / 30.0 * 4.0 / 8.0) as usize);
                if !screen && !hint.key {
                    after.push((now / MS - 2000, hint.qp));
                }
            }
        }
        assert!(after.iter().any(|&(_, qp)| qp > s.base_qp), "the heavy change raised the QP first");
        assert!(after.iter().any(|&(_, qp)| qp == s.base_qp), "the refine frame is sharp: {after:?}");
        // Above the cap the camera's own frames get coarser (never finer than its usual quantiser) ...
        assert!(
            after.iter().filter(|&&(t, _)| t >= SETTLE / MS + 40).all(|&(_, qp)| qp >= s.base_qp + CAMERA_QP),
            "{after:?}"
        );
        // ... and the screen's next change does not pay for them.
        assert_eq!(s.tick(450 * 33_333_333, Some(Change::WHOLE), true).unwrap().qp, s.base_qp);
    }

    #[test]
    fn a_camera_only_frame_is_coarser_but_never_a_key_or_refine_frame_or_a_fixed_quantiser() {
        let hints = |quality| {
            let mut s = Scheduler::new(quality, (1920, 1080), 30);
            let first = s.tick(0, Some(Change::WHOLE), false).unwrap();
            let camera = s.tick(33_333_333, None, true).unwrap();
            (s.base_qp, first, camera)
        };
        let (base, first, camera) = hints(Quality::Automatic);
        assert!(first.key && first.qp == base, "the key frame stays at the base QP");
        assert_eq!(camera.qp, base + 2, "the measured offset (docs/dev/research/compression.md section 9.4)");
        let (base, _, camera) = hints(Quality::Maximum);
        assert_eq!(camera.qp, base, "a fixed quantiser stays fixed");
    }

    #[test]
    fn the_camera_keeps_one_quality_whatever_the_screen_does() {
        // The region delta brings the camera to base + CAMERA_QP, at most 6 steps finer than the screen.
        let mut s = Scheduler::new(Quality::Automatic, (1920, 1080), 30);
        let target = i32::from(s.base_qp + CAMERA_QP);
        for i in 0..150 {
            let screen = (i < 90).then_some(Change::WHOLE);
            if let Some(hint) = s.tick(i * 33_333_333, screen, true) {
                s.spent((s.cap / 30.0 * if i < 90 { 4.0 } else { 0.1 } / 8.0) as usize);
                let want = (target - i32::from(hint.qp)).max(-6);
                assert_eq!(i32::from(hint.camera), want, "frame {i}: {hint:?}");
            }
        }
        // A fixed quantiser stays fixed, over the camera too.
        let mut s = Scheduler::new(Quality::Maximum, (1920, 1080), 30);
        assert_eq!(s.tick(0, Some(Change::WHOLE), true).unwrap().camera, 0);
        assert_eq!(s.tick(33_333_333, None, true).unwrap().camera, 0);
    }

    #[test]
    fn a_camera_above_the_cap_is_coded_coarser_without_touching_the_screen() {
        // A large noisy bubble: every camera-only frame takes `load` times a frame's share of the cap at the
        // camera's quantiser, and halves every 6 steps.
        let run = |load: f64| {
            let mut s = Scheduler::new(Quality::Automatic, (1920, 1080), 60);
            s.tick(0, Some(Change::WHOLE), false);
            let (mut bits, mut last) = (0.0, None);
            for i in 1..3600 {
                let hint = s.tick(i * 16_666_667, None, true).unwrap();
                let size =
                    load * s.cap / 60.0 * 2f64.powf((f64::from(s.base_qp + CAMERA_QP) - f64::from(hint.qp)) / 6.0);
                s.spent((size / 8.0) as usize);
                if i >= 1800 && !hint.key {
                    bits += size / (s.cap / 60.0);
                    last = Some(hint);
                }
            }
            let screen = s.tick(3600 * 16_666_667, Some(Change::WHOLE), true).unwrap();
            (bits / 1800.0, last.unwrap(), screen, s.base_qp)
        };
        let (rate, camera, screen, base) = run(3.0);
        assert!((0.8..1.15).contains(&rate), "{rate} of the cap");
        assert!(camera.qp > base + CAMERA_QP && camera.camera == 0, "{camera:?}");
        assert_eq!(screen.qp, base, "the camera's bytes are no sign of screen change");
        let (rate, camera, ..) = run(0.8);
        assert!(rate > 0.79 && camera.qp == base + CAMERA_QP, "under the cap nothing changes: {rate} {camera:?}");
    }

    #[test]
    fn typing_during_heavy_change_is_sharp_at_once_and_the_rest_is_refined_at_rest() {
        let mut s = Scheduler::new(Quality::Automatic, (1920, 1080), 30);
        let typing = Change::of(1920, 1080, &[crate::frame::Rect { x: 100, y: 100, w: 40, h: 30 }]);
        let mut qps = Vec::new();
        for i in 0..150 {
            let screen = if i < 90 {
                Some(Change::WHOLE)
            } else if i < 120 {
                Some(typing)
            } else {
                None
            };
            if let Some(hint) = s.tick(i * 33_333_333, screen, false) {
                s.spent((if i < 90 { s.cap / 30.0 * 4.0 } else { s.cap / 300.0 } / 8.0) as usize);
                qps.push((i, hint.qp));
            }
        }
        assert!(qps.iter().any(|&(i, qp)| i < 90 && qp > 24), "{qps:?}");
        assert!(qps.iter().filter(|(i, _)| (90..120).contains(i)).all(|&(_, qp)| qp == 24), "{qps:?}");
        assert!(qps.iter().any(|&(i, qp)| (120..130).contains(&i) && qp == 24), "refined at rest: {qps:?}");
    }

    #[test]
    fn change_area_counts_the_clipped_rectangles() {
        use crate::frame::Rect;
        assert_eq!(Change::of(100, 100, &[]), Change::WHOLE);
        assert_eq!(Change::of(100, 100, &[Rect { x: 90, y: 90, w: 20, h: 20 }]).area, 0.01);
        assert!(Change::of(100, 100, &[Rect { x: 200, y: 0, w: 5, h: 5 }]).area > 0.0);
        let half = Some(Change { area: 0.6 });
        assert_eq!(crate::video::merge(half, half), Some(Change::WHOLE));
        assert_eq!(crate::video::merge(None, half), half);
    }

    #[test]
    fn content_at_the_recording_rate_is_kept_whole_and_faster_content_is_thinned_evenly() {
        // (distance of the content's frames in us, jitter in us, share of them that is recorded)
        for (distance, jitter, share) in [(33_333, 8_000, 1.0), (16_667, 3_000, 0.5), (6_944, 500, 0.208)] {
            let mut s = Scheduler::new(Quality::Automatic, (1920, 1080), 30);
            let (mut recorded, mut now) = (Vec::new(), 0);
            for i in 0..3000 {
                let arrival = (i * distance + (i * 7919) % jitter) * 1000;
                if arrival >= now + s.rest(now) {
                    now = arrival;
                    s.tick(now, Some(Change::WHOLE), false).unwrap();
                    recorded.push(now / 1000);
                }
            }
            let part = recorded.len() as f64 / 3000.0;
            assert!((part - share).abs() < 0.01, "{distance}: {part}");
            let gaps: Vec<_> = recorded.windows(2).map(|w| w[1] - w[0]).collect();
            assert!(gaps.iter().all(|g| (15_000..50_000).contains(g)), "{distance}: {:?}", gaps.iter().max());
        }
    }

    #[test]
    fn a_camera_picture_does_not_take_the_frame_of_a_screen_picture_on_its_way() {
        // A 60 fps video in a 60 fps recording. Its next picture is a few ms late and the camera's arrives first:
        // encoded alone, it would take that frame, and the next two screen pictures would share one.
        let mut s = Scheduler::new(Quality::Automatic, (1920, 1080), 60);
        for i in 0..3 {
            assert!(s.tick(i * 16_666_667, Some(Change::WHOLE), false).is_some());
        }
        assert!(s.tick(52 * MS, None, true).is_none(), "the screen is in motion: its picture is waited for");
        assert!(s.tick(55 * MS, Some(Change::WHOLE), true).is_some(), "both go together");
        // The video stops: the camera goes on alone two frames later.
        assert!(s.tick(89 * MS, None, true).is_some());
        assert!(s.tick(106 * MS, None, true).is_some());
    }

    #[test]
    fn a_camera_still_gets_its_frames_between_those_of_a_slower_screen() {
        // A 30 fps video and a camera half a picture apart on a 60 fps output: both at every picture.
        let mut s = Scheduler::new(Quality::Automatic, (1920, 1080), 60);
        for i in 0..60 {
            let screen = (i % 2 == 0).then_some(Change::WHOLE);
            assert!(s.tick(i * 16_666_667, screen, i % 2 == 1).is_some(), "{i}");
        }
    }

    #[test]
    fn a_static_screen_costs_one_small_repeat_per_second() {
        let frames = run(Quality::Automatic, 60, |now| now == 0, |_, _| 1000.0);
        assert!((58..=60).contains(&frames.len()), "{}", frames.len());
        assert!(frames.iter().all(|f| f.1.qp == 24));
        let keys: Vec<_> = frames.iter().filter(|f| f.1.key).map(|f| f.0 / 1000).collect();
        assert!(keys.len() == 2 && keys[0] == 0 && (30..32).contains(&keys[1]), "{keys:?}");
    }

    #[test]
    fn key_frames_are_5_10_or_20_s_apart_in_change_and_31_s_apart_on_a_static_screen() {
        let keys = |quality: Quality, changed: fn(i64) -> bool| -> Vec<i64> {
            run(quality, 61, changed, |_, _| 1000.0).iter().filter(|f| f.1.key).map(|f| (f.0 + 500) / 1000).collect()
        };
        for (quality, gop) in [
            (Quality::Compact, 20),
            (Quality::Automatic, 10),
            (Quality::High, 5),
            (Quality::Maximum, 5),
            (Quality::Custom(50), 5),
        ] {
            assert_eq!(keys(quality, |_| true), (0..=60).step_by(gop).collect::<Vec<_>>(), "{quality:?}");
            // One repeat every 31 ticks (1.03 s) would need minutes to count up a key frame distance; the 30 s
            // cap comes first.
            assert_eq!(keys(quality, |now| now == 0), [0, 31], "{quality:?}");
        }
    }

    #[test]
    fn light_change_is_encoded_at_every_tick_and_never_refined() {
        let frames = run(Quality::Automatic, 21, |now| now < 20_000 * MS, |_, _| 20_000.0);
        assert!(frames.iter().all(|f| f.1.qp == 24));
        assert_eq!(frames.iter().filter(|f| f.1.key).count(), 3); // at 0, 10 and 20 s
        assert_eq!(frames.len(), 601); // one repeat after the last change
    }

    #[test]
    fn heavy_change_respects_the_cap_and_ends_with_one_sharp_frame() {
        // An encoder that needs four times the cap at the base QP.
        let heavy = |s: &Scheduler, hint: FrameHint| 4.0 * s.cap / 30.0 * 2f64.powf((24.0 - hint.qp as f64) / 6.0);
        let frames = run(Quality::Automatic, 62, |now| now < 60_000 * MS, heavy);
        let spent = |from: i64, to: i64| frames.iter().filter(|f| (from..to).contains(&f.0)).map(|f| f.2).sum::<f64>();
        assert!((0.9..1.1).contains(&(spent(30_000, 60_000) / 30.0)), "{}", spent(30_000, 60_000) / 30.0);
        assert!(spent(0, 60_000) / 60.0 < 1.2);
        let rest: Vec<_> = frames.iter().filter(|f| f.0 >= 60_000).collect();
        assert!(rest[0].0 < 60_240 && rest[0].1.qp == 24, "{:?}", rest[0]);
        assert_eq!(rest.len(), 2); // then one repeat
    }

    #[test]
    fn text_is_sharp_again_within_seconds_however_long_the_video_before_it_was() {
        // Five minutes at four times the cap or just above the easy rate, then typing.
        for rate in [24e6, 4e6] {
            let end = 300_000 * MS;
            let size = |s: &Scheduler, hint: FrameHint| {
                if s.now < end { rate / 30.0 * 2f64.powf((24.0 - hint.qp as f64) / 6.0) } else { 3000.0 }
            };
            let frames = run(Quality::Automatic, 306, |_| true, size);
            let blurred = frames.iter().filter(|f| f.0 >= 300_000 && f.1.qp > 24).map(|f| f.0 - 300_000).max();
            assert!(blurred.is_none_or(|ms| ms < 3_000), "{rate}: {blurred:?} ms");
        }
    }

    #[test]
    fn sustained_heavy_change_costs_four_steps_and_a_hard_cut_costs_none() {
        // A page of text arrives as one large frame every 5 s: 50 KB at the base quantiser.
        let cut = |now: i64| now % (5_000 * MS) < 33 * MS;
        let page = |s: &Scheduler, _| if cut(s.now) { 400_000.0 } else { 1000.0 };
        let slides = run(Quality::Automatic, 20, cut, page);
        assert!(slides.iter().all(|f| f.1.qp == 24), "{:?}", slides.iter().map(|f| f.1.qp).max());
        // Video of 4 Mbit/s at the base quantiser, well below the cap, changes every tick for 20 s.
        let video = |_: &Scheduler, hint: FrameHint| 4e6 / 30.0 * 2f64.powf((24.0 - hint.qp as f64) / 6.0);
        let frames = run(Quality::Automatic, 21, |now| now < 20_000 * MS, video);
        assert!(frames.iter().all(|f| (24..=28).contains(&f.1.qp)), "{:?}", frames.iter().map(|f| f.1.qp).max());
        assert!(
            frames.iter().filter(|f| (2_000..20_000).contains(&f.0)).all(|f| f.1.qp == 28),
            "28 within two seconds"
        );
        assert_eq!(frames.last().unwrap().1.qp, 24, "sharp again at rest");
        // Compact and High have the quantiser they name, until the cap is near.
        for (quality, qp) in [(Quality::Compact, 32), (Quality::High, 24)] {
            let frames = run(quality, 20, |_| true, |_, _| 1e6 / 30.0);
            assert!(frames.iter().all(|f| f.1.qp == qp), "{quality:?}");
        }
    }

    #[test]
    fn maximum_and_custom_keep_their_quantiser_in_the_heaviest_motion() {
        // Video at ten times what the High cap allows, every tick, for a minute.
        let heavy = |s: &Scheduler, _: FrameHint| 10.0 * s.cap / 30.0;
        for (quality, qp) in
            [(Quality::Maximum, 16), (Quality::Custom(0), 16), (Quality::Custom(50), 28), (Quality::Custom(100), 40)]
        {
            let frames = run(quality, 60, |_| true, heavy);
            assert_eq!(frames.len(), 1800, "{quality:?}: no frame is dropped");
            assert!(frames.iter().all(|f| f.1.qp == qp), "{quality:?}");
        }
        // Automatic on the same content does give up quality.
        assert!(run(Quality::Automatic, 60, |_| true, heavy).iter().any(|f| f.1.qp > 24));
        // Unchanged frames are still skipped: one repeat per second.
        let frames = run(Quality::Maximum, 60, |now| now == 0, |_, _| 1000.0);
        assert!((58..=60).contains(&frames.len()), "{}", frames.len());
    }

    #[test]
    fn a_high_dpi_screen_never_exceeds_qp_51_and_is_sharp_at_full_size_at_rest() {
        // Far over the cap for 20 s on a 200 % 4K screen, then still: H.264 has no QP above 51, and the
        // picture at rest is the one played back at full size, so it gets the base quantiser.
        let mut s = Scheduler::new(Quality::Automatic, (3840, 2160), 30).viewed_at(2.0);
        let mut frames = Vec::new();
        for i in 0..22 * 30 {
            let now = i * 33_333_333;
            if let Some(hint) = s.tick(now, (i < 20 * 30).then_some(Change::WHOLE), false) {
                s.spent((s.cap / 30.0 * 64.0 / 8.0) as usize);
                frames.push((now / MS, hint.qp));
            }
        }
        assert_eq!(frames.iter().map(|f| f.1).max(), Some(51), "{frames:?}");
        let rest = frames.iter().find(|f| f.0 >= 20_000).unwrap();
        assert!(rest.0 < 20_240 && rest.1 == 24, "{rest:?}");
    }

    #[test]
    fn automatic_on_a_screen_viewed_at_half_size_spends_six_steps_less() {
        let first = |quality, scale| {
            let mut s = Scheduler::new(quality, (3840, 2160), 30).viewed_at(scale);
            s.tick(0, Some(Change::WHOLE), false).unwrap().qp
        };
        assert_eq!((first(Quality::Automatic, 1.0), first(Quality::Automatic, 1.5)), (24, 24));
        assert_eq!((first(Quality::Automatic, 2.0), first(Quality::Automatic, 3.0)), (30, 30));
        // Only Automatic was measured; the others keep their quantiser.
        assert_eq!(
            (first(Quality::High, 2.0), first(Quality::Compact, 2.0), first(Quality::Custom(50), 2.0)),
            (24, 32, 28)
        );
    }

    #[test]
    fn custom_strength_maps_linearly_onto_the_quantiser_range() {
        let qps: Vec<_> = (0..=100).map(Quality::custom_qp).collect();
        assert_eq!((qps[0], qps[50], qps[100]), (16, 28, 40));
        assert!(qps.windows(2).all(|w| w[0] <= w[1] && w[1] - w[0] <= 1), "monotonic, no jumps");
        assert_eq!(Quality::custom_qp(255), 40, "clamped");
        assert_eq!(Quality::Maximum.fixed_qp(), Some(16));
        assert_eq!(Quality::High.fixed_qp(), None);
    }
}

/// Bounded model checks, run with `cargo kani -p opr-engine` (docs/dev/PROGRESS.md, "Formal checks").
#[cfg(kani)]
mod proofs {
    use super::*;

    /// Whatever debts have built up, the quantiser handed to the encoder is at most 51, where H.264 ends.
    #[kani::proof]
    fn quantiser_never_exceeds_51() {
        let quality = match kani::any::<u8>() % 5 {
            0 => Quality::Automatic,
            1 => Quality::Compact,
            2 => Quality::High,
            3 => Quality::Maximum,
            _ => Quality::Custom(kani::any()),
        };
        let mut s = Scheduler::new(quality, (1920, 1080), 30).viewed_at(if kani::any() { 2.0 } else { 1.0 });
        (s.debt, s.easy_debt) = (kani::any(), kani::any());
        let now: i64 = kani::any();
        kani::assume((0..1 << 40).contains(&now));
        let screen = kani::any::<bool>().then(|| Change { area: kani::any() });
        if let Some(hint) = s.tick(now, screen, kani::any()) {
            assert!(hint.qp <= 51);
            kani::cover!(hint.qp > s.base_qp, "a raised quantiser is reachable");
        }
    }
}
