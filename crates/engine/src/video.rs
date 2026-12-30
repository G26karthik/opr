//! Contracts between the session's video thread and the capture/compose/encode backends.

use crate::{
    Result,
    frame::{FrameView, Layer, Nv12, PixelFormat, Rect, Yuv},
    platform::{Quality, Resolution},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

/// Output size for a source: never enlarged, capped by the resolution choice (Automatic: by quality),
/// at most [`VideoCodec::max_side`] on the long side, even in both dimensions.
pub fn output_size(
    source: (u32, u32),
    quality: Quality,
    resolution: Resolution,
    software: bool,
    codec: VideoCodec,
) -> (u32, u32) {
    // Lines, for a landscape picture; the long side may be up to twice that (21:9 and wider fit).
    let cap = match resolution {
        Resolution::Automatic => match quality {
            Quality::Compact => 1080.0,
            // The software encoder keeps real time at 1080 lines (docs/dev/research/windows.md H); High asks for more.
            Quality::Automatic if software => 1080.0,
            Quality::High | Quality::Custom(_) if software => 2160.0,
            // Hardware: the screen's own pixels, so 4K and Retina text is not blurred by scaling.
            Quality::Automatic | Quality::High | Quality::Custom(_) | Quality::Maximum => f32::INFINITY,
        },
        Resolution::Native => f32::INFINITY,
        Resolution::P2160 => 2160.0,
        Resolution::P1440 => 1440.0,
        Resolution::P1080 => 1080.0,
        Resolution::P720 => 720.0,
    };
    let (short, long) = (source.0.min(source.1) as f32, source.0.max(source.1) as f32);
    let scale = (cap / short).min((cap * 2.0).min(codec.max_side()) / long).min(1.0);
    let even = |v: u32| ((v as f32 * scale / 2.0).round() as u32 * 2).max(2);
    (even(source.0), even(source.1))
}

/// The video format of the recording. H.264 plays everywhere; AV1 makes smaller files and needs a
/// hardware encoder, and a player that can decode it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoCodec {
    #[default]
    H264,
    Av1,
}

impl VideoCodec {
    /// The longest side the encoders take. H.264: 4096 (an AMD encoder refused 5120 x 1440 and took
    /// 4096 x 2304). AV1: 8192 in the vendors' specifications; 7680 x 2160 was measured on an AMD encoder.
    pub fn max_side(self) -> f32 {
        match self {
            VideoCodec::H264 => 4096.0,
            VideoCodec::Av1 => 8192.0,
        }
    }
}

/// What the scheduler wants from one encoded frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameHint {
    /// Start a new independently decodable group of pictures.
    pub key: bool,
    /// H.264 quantiser for this frame, 0..=51, lower is better. The AV1 encoders take the same number.
    pub qp: u8,
    /// Quantiser change over the camera rectangle, relative to `qp`; 0 where the camera is coded like the rest.
    /// Only encoders that take a region quantiser use it.
    pub camera: i8,
}

/// One encoded video access unit, in decode order. No backend emits B-frames, so pts == dts.
pub struct VideoPacket {
    /// Media time in nanoseconds.
    pub pts: i64,
    pub key: bool,
    /// H.264: Annex B, key frames carry SPS and PPS in band. AV1: low-overhead OBUs of one temporal unit.
    pub data: Vec<u8>,
}

pub type PacketSink<'a> = &'a mut dyn FnMut(VideoPacket) -> Result<()>;

/// What a new screen picture changed. A capture that reports no damage changes the whole picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Change {
    /// Share of the picture inside the changed rectangles: above 0, at most 1.
    pub area: f32,
}

impl Change {
    pub const WHOLE: Self = Self { area: 1.0 };

    /// The change of a `w` x `h` picture whose `dirty` rectangles changed; none means all of it.
    pub fn of(w: u32, h: u32, dirty: &[Rect]) -> Self {
        if dirty.is_empty() {
            return Self::WHOLE;
        }
        let whole = Rect { x: 0, y: 0, w, h };
        let pixels: u64 =
            dirty.iter().filter_map(|r| r.intersect(whole)).map(|r| u64::from(r.w) * u64::from(r.h)).sum();
        Self { area: (pixels as f64 / (f64::from(w) * f64::from(h)).max(1.0)).clamp(1e-9, 1.0) as f32 }
    }
}

/// The display's scale for a picture recorded at the source's own pixels, else 1.0: a reduced picture has already
/// lost the doubled detail that lets a scaled display's picture take a coarser quantiser.
pub fn seen_scale(source: (u32, u32), output: (u32, u32), scale: f32) -> f32 {
    if source == output { scale } else { 1.0 }
}

/// Two changes as one. Overlaps count twice, so the result errs on the large side.
pub fn merge(a: Option<Change>, b: Option<Change>) -> Option<Change> {
    match (a, b) {
        (Some(a), Some(b)) => Some(Change { area: (a.area + b.area).min(1.0) }),
        (a, b) => a.or(b),
    }
}

/// The complete route from the screen to the bitstream, owned by the video thread.
///
/// It retains the newest screen picture, because the camera or a layer can change while the
/// screen does not. Backends keep every resource bounded: when the encoder falls behind,
/// `encode` blocks and the session skips ticks; nothing queues up.
pub trait VideoPath {
    /// Adopts the newest captured picture and says what it changed; `None` when there was none. Never blocks.
    /// `Error::SourceClosed` ends the recording normally.
    fn update(&mut self) -> Result<Option<Change>>;

    /// Waits before the next `update`: for `poll`, or on a path that is told of new pictures until one comes, but no
    /// longer than `still`.
    fn wait(&mut self, poll: Duration, _still: Duration) {
        std::thread::sleep(poll);
    }

    /// Composes the retained picture with `layers` and encodes the result at media time `pts`
    /// (nanoseconds, strictly increasing). Finished packets may belong to earlier calls.
    fn encode(&mut self, layers: &[Layer], pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()>;

    /// Hands over the packets that are finished by now. Never blocks.
    fn collect(&mut self, _sink: PacketSink) -> Result<()> {
        Ok(())
    }

    /// Flushes the remaining packets.
    fn finish(&mut self, sink: PacketSink) -> Result<()>;

    /// Output size in pixels; constant for the lifetime of the path.
    fn size(&self) -> (u32, u32);

    /// What the packets are; a path that fell back to software says H.264 whatever was asked.
    fn codec(&self) -> VideoCodec {
        VideoCodec::H264
    }

    /// For diagnostics, e.g. "WGC, D3D11, AMD H.264".
    fn name(&self) -> String;

    /// The display's scale (2.0 for 200 %) when the picture is shown at that size; 1.0 where unknown.
    fn display_scale(&self) -> f32 {
        1.0
    }

    /// Something about the picture that the person recording should know; asked after every `update`.
    fn warning(&self) -> Option<&'static str> {
        None
    }

    /// Shows only `view` of the screen from the next picture; true if this path can.
    // shortcut: only the Windows GPU path crops; add a crop to the CPU, Linux and macOS paths when wanted.
    fn set_view(&mut self, _view: crate::zoom::View) -> bool {
        false
    }
}

/// An open webcam. The preview and the recording share it, so starting a recording does not
/// interrupt the picture.
pub trait Camera: Send + Sync {
    /// The newest picture with a number that changes with every picture.
    fn latest(&self) -> Option<(u64, Arc<CameraFrame>)>;
    /// How long after they are taken its pictures arrive, in nanoseconds; `None` until that is known.
    fn delay(&self) -> Option<i64> {
        None
    }
}

pub struct CameraFrame {
    /// When the picture was taken, on `platform::now`'s clock; see [`capture_time`].
    pub at: i64,
    pub format: PixelFormat,
    pub color: Yuv,
    pub w: u32,
    pub h: u32,
    pub stride: usize,
    pub data: Vec<u8>,
}

impl CameraFrame {
    pub fn view(&self) -> FrameView<'_> {
        FrameView {
            format: self.format,
            color: self.color,
            w: self.w,
            h: self.h,
            stride: self.stride,
            data: &self.data,
            dirty: &[],
        }
    }
}

/// The capture time of a camera picture: the device's stamp, already on `platform::now`'s clock, if it is not in
/// the future, at most a second old and after the previous one that was used (`last`); else the arrival.
pub(crate) fn capture_time(device: Option<i64>, arrival: i64, last: &mut i64) -> i64 {
    let used = device.filter(|&d| d <= arrival && arrival - d <= 1_000_000_000 && d > *last);
    *last = used.unwrap_or(*last);
    used.unwrap_or(arrival)
}

/// A frame of this shape that no consumer holds any more, or a new one. Consumers keep a couple of
/// frames, so the pool stays at a handful and a steady stream allocates nothing.
#[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]
pub(crate) fn free_frame(
    pool: &mut Vec<Arc<CameraFrame>>,
    format: PixelFormat,
    w: u32,
    h: u32,
    stride: usize,
) -> &mut Arc<CameraFrame> {
    pool.retain(|f| (f.format, f.w, f.h, f.stride) == (format, w, h, stride));
    let i = pool.iter_mut().position(|f| Arc::get_mut(f).is_some()).unwrap_or_else(|| {
        pool.push(Arc::new(CameraFrame { at: 0, format, color: Default::default(), w, h, stride, data: Vec::new() }));
        pool.len() - 1
    });
    &mut pool[i]
}

/// The newest picture of a webcam, shared by its capture thread and every reader.
#[derive(Default)]
pub struct Latest(Mutex<Slot>);

#[derive(Default)]
struct Slot {
    /// Counts pictures for good, also across a `clear`.
    number: u64,
    frame: Option<(Arc<CameraFrame>, Instant)>,
    /// How long after it was taken each of the latest pictures arrived.
    delays: VecDeque<i64>,
}

impl Latest {
    /// A picture older than this is not shown: the device stalled without reporting an error.
    const STALE: Duration = Duration::from_secs(2);

    /// The pictures [`Latest::delay`] looks at, a second of most cameras.
    const DELAYS: usize = 31;

    pub fn publish(&self, frame: Arc<CameraFrame>) {
        let mut slot = self.lock();
        if slot.delays.len() == Self::DELAYS {
            slot.delays.pop_front();
        }
        slot.delays.push_back(crate::platform::now() - frame.at);
        slot.number += 1;
        slot.frame = Some((frame, Instant::now()));
    }

    /// [`Camera::delay`]: the median over the latest pictures, once there are five.
    pub fn delay(&self) -> Option<i64> {
        let mut delays: Vec<i64> = self.lock().delays.iter().copied().collect();
        delays.sort_unstable();
        delays.get(delays.len() / 2).copied().filter(|_| delays.len() >= 5)
    }

    /// Hides the overlay instead of freezing it, e.g. when the device is gone.
    pub fn clear(&self) {
        self.lock().frame = None;
    }

    /// The newest picture and its number; `None` when there is none or it is stale.
    pub fn get(&self) -> Option<(u64, Arc<CameraFrame>)> {
        let slot = self.lock();
        slot.frame.as_ref().filter(|(_, at)| at.elapsed() < Self::STALE).map(|(frame, _)| (slot.number, frame.clone()))
    }

    fn lock(&self) -> MutexGuard<'_, Slot> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A screen source that delivers CPU-readable frames, for `SoftwarePath`.
pub trait CpuCapture {
    /// Lends the newest frame, if there is one since the last call. Never blocks.
    fn latest(&mut self, lend: &mut dyn FnMut(FrameView)) -> Result<bool>;
    /// As [`VideoPath::wait`].
    fn wait(&mut self, poll: Duration, _still: Duration) {
        std::thread::sleep(poll);
    }
    fn name(&self) -> String;
    /// As [`VideoPath::warning`].
    fn warning(&self) -> Option<&'static str> {
        None
    }
}

/// An encoder fed from system memory, for `SoftwarePath`.
pub trait Nv12Encoder {
    fn encode(&mut self, frame: &Nv12, pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()>;
    /// As [`VideoPath::collect`].
    fn collect(&mut self, _sink: PacketSink) -> Result<()> {
        Ok(())
    }
    fn finish(&mut self, sink: PacketSink) -> Result<()>;
    fn name(&self) -> String;
    /// What the next `encode` shows beyond the picture: how much of the screen changed since the last
    /// encoded frame, and the rectangle of the camera if it is on. Encoders that use neither ignore it.
    fn scene(&mut self, _change: Option<Change>, _camera: Option<Rect>) {}
}

impl<E: Nv12Encoder + ?Sized> Nv12Encoder for Box<E> {
    fn encode(&mut self, frame: &Nv12, pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        (**self).encode(frame, pts, hint, sink)
    }
    fn collect(&mut self, sink: PacketSink) -> Result<()> {
        (**self).collect(sink)
    }
    fn finish(&mut self, sink: PacketSink) -> Result<()> {
        (**self).finish(sink)
    }
    fn name(&self) -> String {
        (**self).name()
    }
    fn scene(&mut self, change: Option<Change>, camera: Option<Rect>) {
        (**self).scene(change, camera)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_picture_at_the_sources_pixels_keeps_the_display_scale() {
        assert_eq!(seen_scale((3840, 2160), (3840, 2160), 2.0), 2.0);
        assert_eq!(seen_scale((3840, 2160), (1920, 1080), 2.0), 1.0);
    }

    /// The delay is the middle one of the latest pictures, and unknown until a few have come.
    #[test]
    fn the_delay_of_the_latest_pictures_is_their_median() {
        const MS: i64 = 1_000_000;
        let latest = Latest::default();
        let publish = |late: i64| {
            let at = crate::platform::now() - late * MS;
            let (format, color) = (PixelFormat::Bgra, Default::default());
            latest.publish(Arc::new(CameraFrame { at, format, color, w: 2, h: 2, stride: 8, data: vec![0; 16] }));
        };
        for late in [100, 900, 100, 100] {
            publish(late);
        }
        assert_eq!(latest.delay(), None);
        publish(100);
        assert!(latest.delay().is_some_and(|d| (100 * MS..120 * MS).contains(&d)), "{:?}", latest.delay());
        // Old pictures no longer count.
        for _ in 0..31 {
            publish(200);
        }
        assert!(latest.delay().is_some_and(|d| (200 * MS..220 * MS).contains(&d)), "{:?}", latest.delay());
    }

    #[test]
    fn a_camera_stamp_is_used_only_when_it_is_plausible() {
        const MS: i64 = 1_000_000;
        let mut last = 0;
        let mut at =
            |device: Option<i64>, arrival: i64| capture_time(device.map(|d| d * MS), arrival * MS, &mut last) / MS;
        assert_eq!(at(Some(900), 1000), 900);
        assert_eq!(at(None, 1033), 1033, "no stamp");
        assert_eq!(at(Some(1100), 1066), 1066, "from the future");
        assert_eq!(at(Some(950), 1099), 950, "one unstamped picture must not disqualify the next");
        assert_eq!(at(Some(950), 1900), 1900, "not after the last stamp used");
        assert_eq!(at(Some(5), 2000), 2000, "another clock: more than a second old");
        assert_eq!(at(Some(2040), 2070), 2040);
    }

    /// Prints how old each picture of the real camera is when it shows up. Ages of a few milliseconds mean the
    /// device's stamp was not usable and the arrival stands in (docs/dev/research/av-sync.md).
    #[test]
    #[ignore = "switches the real camera on"]
    fn a_real_camera_stamps_its_pictures() {
        let camera = crate::platform::open_camera("").unwrap();
        let (mut seen, mut ages) = (0, Vec::new());
        while ages.len() < 90 {
            std::thread::sleep(Duration::from_millis(1));
            if let Some((version, frame)) = camera.latest().filter(|l| l.0 != seen) {
                seen = version;
                ages.push((crate::platform::now() - frame.at) / 1_000_000);
            }
        }
        println!("age of each picture on arrival, ms: {ages:?}");
    }

    #[test]
    fn a_stale_or_cleared_picture_is_not_shown_and_numbers_keep_growing() {
        let frame = || {
            Arc::new(CameraFrame {
                at: 0,
                format: PixelFormat::Nv12,
                color: Default::default(),
                w: 2,
                h: 2,
                stride: 2,
                data: vec![0; 6],
            })
        };
        let latest = Latest::default();
        assert!(latest.get().is_none());
        latest.publish(frame());
        assert_eq!(latest.get().map(|l| l.0), Some(1));
        latest.clear();
        assert!(latest.get().is_none());
        latest.publish(frame());
        assert_eq!(latest.get().map(|l| l.0), Some(2));
        latest.lock().frame.as_mut().unwrap().1 -= Latest::STALE;
        assert!(latest.get().is_none());
    }

    #[test]
    fn a_frame_nobody_holds_is_reused_and_a_new_shape_starts_over() {
        let mut pool = Vec::new();
        let first = free_frame(&mut pool, PixelFormat::Bgra, 2, 2, 8).clone();
        let kept = Arc::as_ptr(&first);
        // A frame a reader still holds is not handed out again.
        let second = Arc::as_ptr(free_frame(&mut pool, PixelFormat::Bgra, 2, 2, 8));
        assert_eq!((second != kept, pool.len()), (true, 2));
        drop(first);
        assert_eq!(Arc::as_ptr(free_frame(&mut pool, PixelFormat::Bgra, 2, 2, 8)), kept);
        free_frame(&mut pool, PixelFormat::Bgra, 4, 2, 16);
        assert_eq!(pool.len(), 1);
    }

    #[test]
    fn output_is_even_capped_and_never_enlarged() {
        use Quality::*;
        let size = |s, q, soft| output_size(s, q, Resolution::Automatic, soft, VideoCodec::H264);
        assert_eq!(size((1920, 1080), Automatic, false), (1920, 1080));
        assert_eq!(size((1001, 701), High, false), (1002, 702)); // half rounds away from zero
        // Hardware keeps the screen's own pixels (text stays sharp); software stops at 1080 lines.
        assert_eq!(size((3840, 2160), Automatic, false), (3840, 2160));
        assert_eq!(size((5120, 2880), Automatic, false), (4096, 2304));
        assert_eq!(size((3840, 2160), Automatic, true), (1920, 1080));
        // High and Custom are never blurrier than Automatic on a large screen.
        assert_eq!(size((3840, 2160), High, false), (3840, 2160));
        assert_eq!(size((5120, 2880), High, false), (4096, 2304));
        assert_eq!(size((3840, 2160), High, true), (3840, 2160));
        assert_eq!(size((5120, 2880), Custom(50), true), (3840, 2160));
        assert_eq!(size((1080, 1920), Compact, false), (1080, 1920));
        assert_eq!(size((5120, 1440), High, false), (4096, 1152));
        assert_eq!(size((1, 1), High, false), (2, 2));
        assert_eq!(size((3840, 2160), Custom(50), false), (3840, 2160));
    }

    #[test]
    fn av1_keeps_screens_larger_than_the_h264_limit() {
        let size = |s, c| output_size(s, Quality::High, Resolution::Automatic, false, c);
        assert_eq!(size((5120, 1440), VideoCodec::Av1), (5120, 1440));
        assert_eq!(size((7680, 4320), VideoCodec::Av1), (7680, 4320));
        assert_eq!(size((10240, 4320), VideoCodec::Av1), (8192, 3456));
        assert_eq!(size((5120, 1440), VideoCodec::H264), (4096, 1152));
    }

    #[test]
    fn the_resolution_choice_overrides_the_quality_but_never_enlarges() {
        let size = |s, q, r| output_size(s, q, r, false, VideoCodec::H264);
        // A fixed choice applies to every quality, Compact and Maximum included.
        assert_eq!(size((3840, 2160), Quality::Compact, Resolution::P2160), (3840, 2160));
        assert_eq!(size((3840, 2160), Quality::Maximum, Resolution::P720), (1280, 720));
        assert_eq!(size((3840, 2160), Quality::Automatic, Resolution::Native), (3840, 2160));
        // Larger than the source: the source's size, whatever the choice.
        for r in [Resolution::Native, Resolution::P2160, Resolution::P1440, Resolution::P1080] {
            assert_eq!(size((1280, 720), Quality::Maximum, r), (1280, 720), "{r:?}");
        }
        assert_eq!(size((1920, 1080), Quality::Compact, Resolution::P2160), (1920, 1080));
        // Maximum is the source's size; only the 4096 limit of the H.264 encoders reduces it, keeping the shape.
        assert_eq!(size((3840, 2160), Quality::Maximum, Resolution::Automatic), (3840, 2160));
        assert_eq!(size((7680, 4320), Quality::Maximum, Resolution::Native), (4096, 2304));
        assert_eq!(size((1080, 1920), Quality::Maximum, Resolution::Native), (1080, 1920));
    }
}

/// Bounded model checks, run with `cargo kani -p opr-engine` (docs/dev/PROGRESS.md, "Formal checks").
#[cfg(kani)]
mod proofs {
    use super::*;

    /// The change of any picture and up to two rectangles is a number in (0, 1], so the scheduler's
    /// `area < SMALL` and `merge` never see NaN, zero or more than the whole picture.
    #[kani::proof]
    #[kani::unwind(4)]
    fn change_area_is_finite_and_within_the_picture() {
        let any = || Rect { x: kani::any(), y: kani::any(), w: kani::any(), h: kani::any() };
        let all = [any(), any()];
        let n: usize = kani::any();
        kani::assume(n <= 2);
        let area = Change::of(kani::any(), kani::any(), &all[..n]).area;
        assert!(area.is_finite() && area > 0.0 && area <= 1.0);
        kani::cover!(n > 0 && area < 1.0, "a partial change is reachable");
    }

    #[kani::proof]
    fn merge_keeps_the_area_in_range() {
        let valid = || {
            let area: f32 = kani::any();
            kani::assume(area.is_finite() && area > 0.0 && area <= 1.0);
            Change { area }
        };
        let both = merge(Some(valid()), Some(valid())).unwrap();
        assert!(both.area > 0.0 && both.area <= 1.0);
    }

    /// Both sides even and at least 2 (the encoders refuse odd sizes), never above the source rounded up
    /// to even (nothing is enlarged), and the long side within the codec's limit.
    #[kani::proof]
    fn output_size_is_even_never_enlarged_and_within_the_codec_limit() {
        let source: (u32, u32) = (kani::any(), kani::any());
        kani::assume(source.0 >= 1 && source.1 >= 1 && source.0 <= 16384 && source.1 <= 16384);
        let quality = match kani::any::<u8>() % 5 {
            0 => Quality::Automatic,
            1 => Quality::Compact,
            2 => Quality::High,
            3 => Quality::Maximum,
            _ => Quality::Custom(kani::any()),
        };
        let resolution = match kani::any::<u8>() % 6 {
            0 => Resolution::Automatic,
            1 => Resolution::Native,
            2 => Resolution::P2160,
            3 => Resolution::P1440,
            4 => Resolution::P1080,
            _ => Resolution::P720,
        };
        let codec = if kani::any() { VideoCodec::H264 } else { VideoCodec::Av1 };
        let (w, h) = output_size(source, quality, resolution, kani::any(), codec);
        assert!(w % 2 == 0 && h % 2 == 0 && w >= 2 && h >= 2);
        assert!(w <= (source.0 + 1) & !1 && h <= (source.1 + 1) & !1);
        assert!(w.max(h) as f32 <= codec.max_side());
    }
}
