//! Whole recordings through `Recorder` with scripted devices: a video path that replays an encoded
//! fixture, a tone as microphone and a fixture AAC encoder. Verifies files with ffprobe if present.

use opr_engine::{
    Error, Result,
    audio::{AacEncoder, AudioInput, CHANNELS, Codec, RATE, opus_config},
    camera::CameraLayout,
    frame::{Layer, PixelFormat},
    platform::{self, Quality, Source},
    session::{Config, LiveLayout, OpenVideo, PointerUse, Recorder},
    video::{Camera, CameraFrame, Change, FrameHint, Latest, PacketSink, VideoPacket, VideoPath},
};
use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering::Relaxed},
    },
    thread::sleep,
    time::{Duration, Instant},
};

const H264: &[u8] = include_bytes!("data/video.h264");

/// The key frame of the fixture, with its parameter sets: everything up to the second slice.
fn key_frame() -> Vec<u8> {
    let starts: Vec<usize> = (0..H264.len() - 4).filter(|&i| H264[i..i + 3] == [0, 0, 1]).collect();
    let slices: Vec<usize> = starts.into_iter().filter(|&i| matches!(H264[i + 3] & 31, 1 | 5)).collect();
    H264[..slices[1]].to_vec()
}

/// Encodes every frame as the same key frame. Fails with `Platform` after `fail_after` frames.
struct Replay {
    frame: Vec<u8>,
    encoded: u32,
    fail_after: u32,
    encode_time: Duration,
    closes: bool,
    /// Opens, but never delivers a picture.
    lost: bool,
    /// From this frame on the stream has other parameters.
    other_format_at: u32,
    /// What the path says about its picture.
    warns: Option<&'static str>,
    /// How often `finish` was called, on all paths that share it.
    finished: Arc<AtomicU32>,
    /// The number of layers in the last picture.
    layers: Arc<AtomicU32>,
    /// Host time of the first picture.
    first_encode: Arc<AtomicI64>,
}

impl VideoPath for Replay {
    fn update(&mut self) -> Result<Option<Change>> {
        if self.lost {
            return Err(Error::platform("The graphics driver", "gone"));
        }
        if self.closes && self.encoded >= 10 { Err(Error::SourceClosed) } else { Ok(Some(Change::WHOLE)) }
    }

    fn encode(&mut self, layers: &[Layer], pts: i64, _: FrameHint, sink: PacketSink) -> Result<()> {
        self.layers.store(layers.len() as u32, Relaxed);
        let _ = self.first_encode.compare_exchange(0, platform::now(), Relaxed, Relaxed);
        if self.encoded == self.fail_after {
            return Err(Error::platform("The graphics driver", "reset"));
        }
        if self.encoded == self.other_format_at {
            let sps = self.frame.windows(4).position(|w| w[..3] == [0, 0, 1] && w[3] & 31 == 7).unwrap();
            self.frame[sps + 6] += 1; // the level
        }
        self.encoded += 1;
        sleep(self.encode_time);
        sink(VideoPacket { pts, key: true, data: self.frame.clone() })
    }

    fn finish(&mut self, _: PacketSink) -> Result<()> {
        self.finished.fetch_add(1, Relaxed);
        Ok(())
    }

    fn size(&self) -> (u32, u32) {
        (64, 64)
    }

    fn warning(&self) -> Option<&'static str> {
        self.warns
    }

    fn name(&self) -> String {
        "replay".into()
    }
}

fn replay() -> Replay {
    Replay {
        frame: key_frame(),
        encoded: 0,
        fail_after: u32::MAX,
        encode_time: Duration::ZERO,
        closes: false,
        lost: false,
        other_format_at: u32::MAX,
        warns: None,
        finished: Arc::default(),
        layers: Arc::default(),
        first_encode: Arc::default(),
    }
}

/// A microphone that starts delivering when opened and fails once after `blocks` blocks.
struct Tone {
    next: i64,
    blocks: u32,
    level: f32,
}

impl AudioInput for Tone {
    fn read(&mut self, lend: &mut dyn FnMut(i64, &[f32])) -> Result<()> {
        while self.next + 10_000_000 <= platform::now() {
            if self.blocks == 0 {
                return Err(Error::DeviceLost("microphone"));
            }
            self.blocks -= 1;
            lend(self.next, &[self.level; RATE as usize / 100 * CHANNELS]);
            self.next += 10_000_000;
        }
        Ok(())
    }
}

struct FakeAac;

impl AacEncoder for FakeAac {
    fn config(&self) -> (Vec<u8>, u32) {
        (vec![0x11, 0x90], 1024)
    }

    fn encode(&mut self, _: &[f32], out: &mut Vec<Vec<u8>>) -> Result<()> {
        out.push(vec![0x21, 0x10, 0x04, 0x60, 0x8c, 0x1c]); // a silent stereo frame
        Ok(())
    }

    fn finish(&mut self, _: &mut Vec<Vec<u8>>) -> Result<()> {
        Ok(())
    }
}

/// Opus packets of 20 ms; the writer does not look inside them.
struct FakeOpus;

impl AacEncoder for FakeOpus {
    fn codec(&self) -> Codec {
        Codec::Opus
    }

    fn config(&self) -> (Vec<u8>, u32) {
        (opus_config(2, 312, RATE), 312)
    }

    fn encode(&mut self, _: &[f32], out: &mut Vec<Vec<u8>>) -> Result<()> {
        out.push(vec![0xFC, 0xFF, 0xFE]);
        Ok(())
    }

    fn finish(&mut self, _: &mut Vec<Vec<u8>>) -> Result<()> {
        Ok(())
    }
}

fn output(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("opr-session-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("out.mp4")
}

fn config(output: &Path, video: OpenVideo) -> Config {
    Config {
        output: output.to_owned(),
        fps: 30,
        quality: Quality::Automatic,
        audio_bitrate: None,
        countdown: Duration::ZERO,
        video,
        camera: None,
        layout: CameraLayout::default().into(),
        microphone: None,
        system_audio: None,
        aac: Box::new(|_| Ok(Box::new(FakeAac))),
        separate_audio: false,
        replay: Duration::ZERO,
        pointer: None,
        camera_file: false,
        cancel: Arc::default(),
    }
}

fn tone(blocks: u32) -> Option<opr_engine::session::OpenAudio> {
    level(0.25, blocks)
}

fn level(level: f32, blocks: u32) -> Option<opr_engine::session::OpenAudio> {
    Some(Box::new(move || Ok(Box::new(Tone { next: platform::now(), blocks, level }))))
}

/// (stream duration in seconds, packet count) for "v" or "a"; `None` without ffprobe.
fn probe(file: &Path, stream: &str) -> Option<(f64, usize)> {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", stream, "-count_packets", "-of", "csv=p=0"])
        .args(["-show_entries", "stream=duration,nb_read_packets"])
        .arg(file)
        .output()
        .ok()?;
    assert!(out.stderr.is_empty(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8(out.stdout).unwrap();
    let (duration, packets) = text.trim().split_once(',')?;
    Some((duration.parse().unwrap(), packets.trim_matches(',').parse().unwrap()))
}

fn close(a: f64, b: f64, tolerance: f64) -> bool {
    (a - b).abs() <= tolerance
}

/// Sends the time of every picture to the test.
struct Timed(Replay, mpsc::Sender<i64>, Duration);

impl VideoPath for Timed {
    fn update(&mut self) -> Result<Option<Change>> {
        self.0.update()
    }

    fn encode(&mut self, layers: &[Layer], pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        let _ = self.1.send(pts);
        sleep(self.2);
        self.0.encode(layers, pts, hint, sink)
    }

    fn finish(&mut self, sink: PacketSink) -> Result<()> {
        self.0.finish(sink)
    }

    fn size(&self) -> (u32, u32) {
        self.0.size()
    }

    fn name(&self) -> String {
        self.0.name()
    }
}

/// A screen that never changes, on a path that is told of new pictures. Counts how often it is looked at.
struct Still(Replay, Arc<AtomicU32>);

impl VideoPath for Still {
    fn update(&mut self) -> Result<Option<Change>> {
        Ok((self.1.fetch_add(1, Relaxed) == 0).then_some(Change::WHOLE))
    }

    fn wait(&mut self, _: Duration, still: Duration) {
        sleep(still); // no picture comes
    }

    fn encode(&mut self, layers: &[Layer], pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        self.0.encode(layers, pts, hint, sink)
    }

    fn finish(&mut self, sink: PacketSink) -> Result<()> {
        self.0.finish(sink)
    }

    fn size(&self) -> (u32, u32) {
        self.0.size()
    }

    fn name(&self) -> String {
        self.0.name()
    }
}

/// Hands every packet out later than it was made, as encoders do that work on their own.
struct Later {
    still: Still,
    made: Option<VideoPacket>,
    collected: mpsc::Sender<i64>,
}

impl VideoPath for Later {
    fn update(&mut self) -> Result<Option<Change>> {
        self.still.update()
    }

    fn wait(&mut self, poll: Duration, still: Duration) {
        self.still.wait(poll, still);
    }

    fn encode(&mut self, _: &[Layer], pts: i64, _: FrameHint, sink: PacketSink) -> Result<()> {
        self.collect(sink)?;
        self.made = Some(VideoPacket { pts, key: true, data: key_frame() });
        Ok(())
    }

    fn collect(&mut self, sink: PacketSink) -> Result<()> {
        let Some(packet) = self.made.take() else { return Ok(()) };
        let _ = self.collected.send(packet.pts);
        sink(packet)
    }

    fn finish(&mut self, sink: PacketSink) -> Result<()> {
        self.collect(sink)
    }

    fn size(&self) -> (u32, u32) {
        self.still.size()
    }

    fn name(&self) -> String {
        self.still.name()
    }
}

/// The next picture of a still screen comes a second later. Until then the last one would be missing from a replay, and
/// from the file if the application died.
#[test]
fn a_finished_picture_does_not_wait_for_the_next_one() {
    let (sent, collected) = mpsc::channel();
    let sent = Mutex::new(Some(sent));
    let video: OpenVideo = Box::new(move || {
        let still = Still(replay(), Arc::default());
        Ok(Box::new(Later { still, made: None, collected: sent.lock().unwrap().take().unwrap() }))
    });
    let recorder = Recorder::start(config(&output("collected"), video)).unwrap();
    let first = collected.recv_timeout(Duration::from_millis(700));
    recorder.stop().unwrap();
    assert!(first.is_ok(), "the first picture was still in the encoder after 0.7 s");
}

/// Looking eight times per frame keeps the processor awake for nothing.
#[test]
fn a_still_screen_is_looked_at_once_per_frame() {
    let looks = Arc::new(AtomicU32::new(0));
    let seen = looks.clone();
    let video: OpenVideo = Box::new(move || Ok(Box::new(Still(replay(), seen.clone()))));
    let recorder = Recorder::start(config(&output("still"), video)).unwrap();
    sleep(Duration::from_millis(500)); // started
    let before = looks.load(Relaxed);
    let begin = Instant::now();
    sleep(Duration::from_secs(1));
    let (count, frames) = (looks.load(Relaxed) - before, begin.elapsed().as_secs_f64() * 30.0);
    recorder.stop().unwrap();
    assert!(count > 0 && f64::from(count) <= frames + 2.0, "{count} looks in {frames:.0} frames");
}

/// A pause adds no media time, so the wait after the last frame before it must still be served after it.
#[test]
fn the_first_frame_after_a_pause_keeps_the_frame_interval() {
    let (sent, frames) = mpsc::channel();
    let sent = Mutex::new(Some(sent));
    let video: OpenVideo =
        Box::new(move || Ok(Box::new(Timed(replay(), sent.lock().unwrap().take().unwrap(), Duration::ZERO))));
    let recorder = Recorder::start(config(&output("resume"), video)).unwrap();
    let next = || frames.recv_timeout(Duration::from_secs(10)).unwrap();
    let step = 1_000_000_000 / 30;
    let mut joins = Vec::new();
    for _ in 0..5 {
        for _ in 0..5 {
            next();
        }
        // Right after a frame, so that hardly any media time passes before the pause.
        let mut last = next();
        recorder.pause();
        sleep(Duration::from_millis(100));
        while let Ok(late) = frames.try_recv() {
            last = late;
        }
        recorder.resume();
        joins.push(next() - last);
    }
    recorder.stop().unwrap();
    assert!(joins.iter().all(|&gap| gap >= step), "{joins:?}");
}

/// The same for a pause that begins and ends while a frame is encoded, so that the recorder never looks during it.
#[test]
fn a_pause_that_passes_unseen_keeps_the_frame_interval_too() {
    let (sent, frames) = mpsc::channel();
    let sent = Mutex::new(Some(sent));
    let slow = Duration::from_millis(40);
    let video: OpenVideo = Box::new(move || Ok(Box::new(Timed(replay(), sent.lock().unwrap().take().unwrap(), slow))));
    let recorder = Recorder::start(config(&output("unseen"), video)).unwrap();
    let next = || frames.recv_timeout(Duration::from_secs(10)).unwrap();
    let mut joins = Vec::new();
    for _ in 0..5 {
        next();
        let last = next();
        recorder.pause();
        sleep(Duration::from_millis(25));
        recorder.resume();
        joins.push(next() - last);
    }
    recorder.stop().unwrap();
    assert!(joins.iter().all(|&gap| gap >= 1_000_000_000 / 30), "{joins:?}");
}

#[test]
fn a_pause_is_cut_out_of_both_streams() {
    let path = output("pause");
    let recorder =
        Recorder::start(Config { microphone: tone(u32::MAX), ..config(&path, Box::new(|| Ok(Box::new(replay())))) })
            .unwrap();
    sleep(Duration::from_millis(700));
    assert!(opr_engine::mp4::recover(&path).is_err(), "a live recording is protected");
    assert!(recorder.status().level > 0.2);
    recorder.pause();
    let paused = recorder.status();
    assert!(paused.paused);
    sleep(Duration::from_millis(600));
    assert_eq!(recorder.status().duration, paused.duration);
    recorder.resume();
    sleep(Duration::from_millis(700));
    let duration = recorder.status().duration.as_secs_f64();
    let recording = recorder.stop().unwrap();
    assert_eq!((recording.files, recording.warning), (vec![path.clone()], None));
    if let (Some(video), Some(audio)) = (probe(&path, "v"), probe(&path, "a")) {
        assert!(close(video.0, duration, 0.1) && close(audio.0, video.0, 0.03), "{duration} {video:?} {audio:?}");
        let (frames, all) = (video.1 as f64, duration * 30.0);
        // The virtual Macs of GitHub wake a thread about 30 ms late, so frames are missing there.
        let hosted_mac = cfg!(target_os = "macos") && std::env::var_os("GITHUB_ACTIONS").is_some();
        assert!(close(frames, all, 8.0) || (hosted_mac && frames < all), "{video:?}");
    }
}

/// Packet count and default flag of every audio stream; `None` without ffprobe.
fn audio_streams(file: &Path) -> Option<Vec<(usize, u8)>> {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "a", "-count_packets", "-of", "csv=p=0"])
        .args(["-show_entries", "stream=nb_read_packets:stream_disposition=default"])
        .arg(file)
        .output()
        .ok()?;
    assert!(out.stderr.is_empty(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8(out.stdout).unwrap();
    Some(
        text.lines()
            .map(|l| {
                let (a, b) = l.trim_end_matches(',').split_once(',').unwrap();
                (a.parse().unwrap(), b.parse().unwrap()) // the order of the fields is ffprobe's own
            })
            .collect(),
    )
}

#[test]
fn separate_tracks_follow_the_mix_and_only_with_both_sources() {
    for (name, mic, system, separate, tracks) in
        [("mix", true, true, false, 1), ("three", true, true, true, 3), ("one", true, false, true, 1)]
    {
        let path = output(name);
        let config = Config {
            microphone: mic.then(|| tone(u32::MAX).unwrap()),
            system_audio: system.then(|| tone(u32::MAX).unwrap()),
            separate_audio: separate,
            replay: Duration::ZERO,
            pointer: None,
            ..config(&path, Box::new(|| Ok(Box::new(replay()))))
        };
        let recorder = Recorder::start(config).unwrap();
        sleep(Duration::from_millis(1200));
        recorder.stop().unwrap();
        let Some(streams) = audio_streams(&path) else { continue };
        assert_eq!(streams.len(), tracks, "{name}: {streams:?}");
        assert_eq!(
            streams.iter().map(|s| s.1).collect::<Vec<_>>(),
            (0..tracks).map(|i| u8::from(i == 0)).collect::<Vec<_>>()
        );
        let first = streams[0].0 as i64;
        assert!(first > 30 && streams.iter().all(|s| (s.0 as i64 - first).abs() <= 2), "{name}: {streams:?}");
    }
}

#[test]
fn opus_sound_is_20_ms_packets_in_step_with_the_video() {
    let path = output("opus");
    let config = Config {
        microphone: tone(u32::MAX),
        aac: Box::new(|_| Ok(Box::new(FakeOpus))),
        ..config(&path, Box::new(|| Ok(Box::new(replay()))))
    };
    let recorder = Recorder::start(config).unwrap();
    sleep(Duration::from_millis(1200));
    let duration = recorder.status().duration.as_secs_f64();
    recorder.stop().unwrap();
    if let (Some(video), Some(audio)) = (probe(&path, "v"), probe(&path, "a")) {
        assert!(close(video.0, duration, 0.1) && close(audio.0, video.0, 0.03), "{duration} {video:?} {audio:?}");
        assert!(close(audio.1 as f64, audio.0 * 50.0, 3.0), "{audio:?}");
    }
}

#[test]
fn a_missing_audio_codec_leaves_a_recording_without_sound_and_says_so() {
    let path = output("nocodec");
    let aac = Box::new(|_: u32| Err(Error::Unsupported("Opus: no libopus.so.0".into())));
    let recorder = Recorder::start(Config {
        microphone: tone(u32::MAX),
        aac,
        ..config(&path, Box::new(|| Ok(Box::new(replay()))))
    })
    .unwrap();
    sleep(Duration::from_millis(900));
    assert!(recorder.status().warning.is_some_and(|w| w.contains("no sound")));
    let recording = recorder.stop().unwrap();
    assert_eq!(recording.files, vec![path.clone()]);
    if let Some(video) = probe(&path, "v") {
        assert!(video.1 > 10, "{video:?}");
    }
    assert!(probe(&path, "a").is_none_or(|a| a.1 == 0), "no audio stream");
}

#[test]
fn a_slow_encoder_skips_frames_and_keeps_time() {
    let path = output("slow");
    let video = || Ok(Box::new(Replay { encode_time: Duration::from_millis(80), ..replay() }) as _);
    let recorder = Recorder::start(config(&path, Box::new(video))).unwrap();
    sleep(Duration::from_millis(1500));
    let status = recorder.status();
    assert!(status.dropped > status.frames, "{status:?}");
    let duration = status.duration.as_secs_f64();
    recorder.stop().unwrap();
    if let Some(video) = probe(&path, "v") {
        assert!(close(video.0, duration, 0.15), "{duration} {video:?}");
    }
}

/// Waits for what a test needs instead of for a time: a loaded machine takes longer, and a recording
/// stopped before the new file has a picture leaves no new file.
fn wait_for(done: impl Fn() -> bool) {
    let begin = Instant::now();
    while !done() && begin.elapsed() < Duration::from_secs(30) {
        sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_driver_reset_continues_in_a_second_file() {
    let path = output("reset");
    let opened = Arc::new(AtomicU32::new(0));
    let count = opened.clone();
    let video = move || {
        let fail_after = if count.fetch_add(1, Relaxed) == 0 { 15 } else { u32::MAX };
        Ok(Box::new(Replay { fail_after, ..replay() }) as _)
    };
    let recorder = Recorder::start(Config { microphone: tone(u32::MAX), ..config(&path, Box::new(video)) }).unwrap();
    wait_for(|| opened.load(Relaxed) >= 2 && recorder.status().frames >= 20); // 15, the reset, and 5 more
    let duration = recorder.status().duration.as_secs_f64();
    let recording = recorder.stop().unwrap();
    assert_eq!(opened.load(Relaxed), 2);
    assert_eq!(recording.files, [path.clone(), path.with_file_name("out (2).mp4")]);
    assert!(recording.warning.unwrap().contains("graphics driver"));
    if let (Some(first), Some(second)) = (probe(&recording.files[0], "v"), probe(&recording.files[1], "v")) {
        assert!(first.1 == 15 && close(first.0 + second.0, duration, 0.1), "{first:?} {second:?} {duration}");
        let (a, b) = (probe(&recording.files[0], "a").unwrap(), probe(&recording.files[1], "a").unwrap());
        assert!(close(a.0, first.0, 0.05) && close(b.0, second.0, 0.05), "{a:?} {first:?}, {b:?} {second:?}");
        let expected = duration * 48000.0 / 1024.0;
        assert!((a.1 + b.1) as f64 >= expected, "{a:?} {b:?}: no sound is lost between the files");
    }
}

/// A path whose driver no longer answers: its release hangs too.
#[cfg(windows)]
struct Stuck(Replay);

#[cfg(windows)]
impl Drop for Stuck {
    fn drop(&mut self) {
        if self.0.fail_after < u32::MAX {
            sleep(Duration::from_secs(60));
        }
    }
}

#[cfg(windows)]
impl VideoPath for Stuck {
    fn update(&mut self) -> Result<Option<Change>> {
        self.0.update()
    }

    fn encode(&mut self, layers: &[Layer], pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        self.0.encode(layers, pts, hint, sink)
    }

    fn finish(&mut self, sink: PacketSink) -> Result<()> {
        self.0.finish(sink)
    }

    fn size(&self) -> (u32, u32) {
        self.0.size()
    }

    fn name(&self) -> String {
        self.0.name()
    }
}

/// AMD's encoder stopped responding with the GPU busy, and then never came back from its release.
#[cfg(windows)]
#[test]
fn a_driver_that_hangs_in_its_release_does_not_end_the_video() {
    let path = output("stuck");
    let opened = Arc::new(AtomicU32::new(0));
    let count = opened.clone();
    let video = move || {
        let fail_after = if count.fetch_add(1, Relaxed) == 0 { 15 } else { u32::MAX };
        Ok(Box::new(Stuck(Replay { fail_after, ..replay() })) as _)
    };
    let recorder = Recorder::start(config(&path, Box::new(video))).unwrap();
    wait_for(|| opened.load(Relaxed) >= 2 && recorder.status().frames >= 20);
    let recording = recorder.stop().unwrap();
    assert_eq!(recording.files, [path.clone(), path.with_file_name("out (2).mp4")]);
}

/// Graphics drivers come back in stages: the device opens, then fails again before it has encoded anything.
#[test]
fn a_driver_that_fails_again_before_its_first_picture_leaves_no_empty_file() {
    for first in [15, 0] {
        let path = output("again");
        let opened = Arc::new(AtomicU32::new(0));
        let count = opened.clone();
        let video = move || {
            let (fail_after, lost) = match count.fetch_add(1, Relaxed) {
                0 => (first, false),
                1 => (0, false),
                2 => (0, true),
                _ => (u32::MAX, false),
            };
            Ok(Box::new(Replay { fail_after, lost, ..replay() }) as _)
        };
        let recorder =
            Recorder::start(Config { microphone: tone(u32::MAX), ..config(&path, Box::new(video)) }).unwrap();
        wait_for(|| opened.load(Relaxed) >= 4 && recorder.status().frames >= first as u64 + 5);
        let recording = recorder.stop().expect("what was recorded is saved");
        let second = path.with_file_name("out (2).mp4");
        let expected = if first == 0 { vec![path.clone()] } else { vec![path.clone(), second] };
        assert_eq!((opened.load(Relaxed), &recording.files), (4, &expected));
        assert!(!path.with_file_name("out (3).mp4").exists());
        for file in &recording.files {
            assert!(!opr_engine::mp4::recover(file).unwrap(), "{file:?} is complete");
            if let (Some(video), Some(audio)) = (probe(file, "v"), probe(file, "a")) {
                assert!(close(video.0, audio.0, 0.05), "{file:?}: {video:?} {audio:?}");
            }
        }
    }
}

#[test]
fn a_changed_video_format_continues_in_a_second_file() {
    let path = output("format");
    let recorder = Recorder::start(Config {
        microphone: tone(u32::MAX),
        ..config(&path, Box::new(|| Ok(Box::new(Replay { other_format_at: 8, ..replay() }))))
    })
    .unwrap();
    sleep(Duration::from_millis(1200));
    assert!(!recorder.status().finished, "the recording goes on");
    let duration = recorder.status().duration.as_secs_f64();
    let recording = recorder.stop().unwrap();
    assert_eq!(recording.files, [path.clone(), path.with_file_name("out (2).mp4")]);
    if let (Some(first), Some(second)) = (probe(&recording.files[0], "v"), probe(&recording.files[1], "v")) {
        assert!(first.1 == 8 && close(first.0 + second.0, duration, 0.1), "{first:?} {second:?} {duration}");
    }
}

#[test]
fn what_the_capture_warns_about_reaches_the_user() {
    let path = output("warns");
    let video = || Ok(Box::new(Replay { warns: Some("the display changed"), ..replay() }) as _);
    let recorder = Recorder::start(config(&path, Box::new(video))).unwrap();
    wait_for(|| recorder.status().warning.is_some());
    assert_eq!(recorder.stop().unwrap().warning.as_deref(), Some("the display changed"));
}

#[test]
fn a_closed_window_ends_the_recording_with_a_complete_file() {
    let path = output("closed");
    let finished = Arc::new(AtomicU32::new(0));
    let count = finished.clone();
    let video = move || Ok(Box::new(Replay { closes: true, finished: count.clone(), ..replay() }) as _);
    let recorder = Recorder::start(config(&path, Box::new(video))).unwrap();
    for _ in 0..100 {
        if recorder.status().finished {
            break;
        }
        sleep(Duration::from_millis(20));
    }
    assert!(recorder.status().finished);
    assert_eq!(finished.load(Relaxed), 1, "what the encoder still holds is flushed");
    let recording = recorder.stop().unwrap();
    assert_eq!(recording.files, std::slice::from_ref(&path));
    let why = recording.warning.unwrap_or_default();
    assert!(why.contains("was closed") && why.contains("is saved"), "{why}");
    assert!(!opr_engine::mp4::recover(&path).unwrap(), "the file is already complete");
}

struct Webcam(Latest);

impl Camera for Webcam {
    fn latest(&self) -> Option<(u64, Arc<CameraFrame>)> {
        self.0.get()
    }
}

#[test]
fn an_unplugged_camera_disappears_from_the_picture_and_returns() {
    let path = output("camera");
    let picture = || {
        Arc::new(CameraFrame {
            at: platform::now(),
            format: PixelFormat::Bgra,
            color: Default::default(),
            w: 16,
            h: 16,
            stride: 64,
            data: vec![200; 16 * 64],
        })
    };
    let (camera, layers) = (Arc::new(Webcam(Latest::default())), Arc::new(AtomicU32::new(0)));
    camera.0.publish(picture());
    let (counter, webcam) = (layers.clone(), camera.clone());
    let video = move || Ok(Box::new(Replay { layers: counter.clone(), ..replay() }) as _);
    // The microphone is lost over and over: its warning and the camera's must not hide each other for good.
    let config = Config { camera: Some(webcam), microphone: tone(10), ..config(&path, Box::new(video)) };
    let recorder = Recorder::start(config).unwrap();
    let warned = |part: &str| recorder.status().warning.is_some_and(|w| w.contains(part));
    sleep(Duration::from_millis(300));
    assert_eq!(layers.load(Relaxed), 1);
    assert!(warned("microphone"));
    camera.0.clear();
    sleep(Duration::from_millis(300));
    assert_eq!(layers.load(Relaxed), 0, "no frozen picture stays behind");
    assert!(!warned("camera"), "a short gap is not worth a warning");
    wait_for(|| warned("The camera stopped; the recording continues without it."));
    for _ in 0..60 {
        assert!(warned("The camera stopped"), "the repeating microphone warning does not take its place");
        sleep(Duration::from_millis(20));
    }
    camera.0.publish(picture());
    wait_for(|| warned("microphone"));
    assert!(warned("microphone"), "the camera is back and its warning gone");
    wait_for(|| layers.load(Relaxed) == 1); // the warning goes when the picture arrives, just before it is drawn
    assert_eq!(layers.load(Relaxed), 1);
    recorder.stop().unwrap();
}

/// The user hides the camera while the recording counts down.
#[test]
fn a_camera_hidden_during_the_countdown_is_in_no_picture() {
    let path = output("camera_countdown");
    let camera = Arc::new(Webcam(Latest::default()));
    camera.0.publish(Arc::new(CameraFrame {
        at: 0,
        format: PixelFormat::Bgra,
        color: Default::default(),
        w: 16,
        h: 16,
        stride: 64,
        data: vec![200; 16 * 64],
    }));
    let (layers, layout) = (Arc::new(AtomicU32::new(0)), LiveLayout::default());
    let counter = layers.clone();
    let video = move || Ok(Box::new(Replay { layers: counter.clone(), ..replay() }) as _);
    let config = Config {
        camera: Some(camera),
        layout: layout.clone(),
        countdown: Duration::from_millis(500),
        ..config(&path, Box::new(video))
    };
    let start = std::thread::spawn(|| Recorder::start(config).unwrap());
    sleep(Duration::from_millis(150));
    layout.set(CameraLayout { visible: false, ..CameraLayout::default() });
    let recorder = start.join().unwrap(); // the first picture is recorded
    assert_eq!(layers.load(Relaxed), 0, "the hidden camera is in the first picture");
    sleep(Duration::from_millis(200));
    assert_eq!(layers.load(Relaxed), 0, "the hidden camera is in a later picture");
    layout.set(CameraLayout::default());
    wait_for(|| layers.load(Relaxed) == 1);
    assert_eq!(layers.load(Relaxed), 1, "it is there again once shown");
    recorder.stop().unwrap();
}

#[test]
fn the_camera_can_go_to_its_own_file_instead_of_the_picture() {
    let path = output("camera_file");
    let (camera, layers) = (Arc::new(Webcam(Latest::default())), Arc::new(AtomicU32::new(0)));
    let picture = || {
        Arc::new(CameraFrame {
            at: platform::now(),
            format: PixelFormat::Bgra,
            color: Default::default(),
            w: 16,
            h: 16,
            stride: 64,
            data: vec![200; 16 * 64],
        })
    };
    camera.0.publish(picture());
    let counter = layers.clone();
    let video = move || Ok(Box::new(Replay { layers: counter.clone(), ..replay() }) as _);
    let config = Config { camera: Some(camera.clone()), camera_file: true, ..config(&path, Box::new(video)) };
    let recorder = Recorder::start(config).unwrap();
    let camera_file = path.with_extension("camera.mp4");
    let encodes = platform::camera_encoder((16, 16), 30).is_ok();
    sleep(Duration::from_millis(300));
    if encodes {
        // A camera goes on delivering. A single picture is gone after 2 s, which opening the encoder can take.
        wait_for(|| {
            camera.0.publish(picture());
            camera_file.exists()
        });
    }
    assert_eq!(layers.load(Relaxed), 0, "the camera is not drawn into the screen recording");
    let warning = recorder.stop().unwrap().warning;
    if encodes {
        assert!(camera_file.exists(), "no camera file: {warning:?}");
        if let Some(video) = probe(&camera_file, "v") {
            assert!(video.0 > 0.0, "{video:?}");
        }
    }
}

#[test]
fn a_lost_microphone_becomes_silence_and_returns() {
    let path = output("lost");
    let recorder =
        Recorder::start(Config { microphone: tone(40), ..config(&path, Box::new(|| Ok(Box::new(replay())))) }).unwrap();
    sleep(Duration::from_millis(900));
    let status = recorder.status();
    assert!(status.warning.is_some_and(|w| w.contains("microphone")) && !status.finished);
    sleep(Duration::from_millis(800));
    assert!(recorder.status().level > 0.2, "the microphone was reopened");
    let duration = recorder.status().duration.as_secs_f64();
    recorder.stop().unwrap();
    if let Some(audio) = probe(&path, "a") {
        assert!(close(audio.0, duration, 0.1), "{audio:?} {duration}");
    }
}

#[test]
fn a_microphone_that_stays_lost_does_not_stop_the_file_from_ending_cleanly() {
    let path = output("stays_lost");
    let opened = Arc::new(AtomicU32::new(0));
    let counter = opened.clone();
    // The first open works and fails after 10 blocks; every later open fails too.
    let microphone: Option<opr_engine::session::OpenAudio> =
        Some(Box::new(move || match counter.fetch_add(1, Relaxed) {
            0 => Ok(Box::new(Tone { next: platform::now(), blocks: 10, level: 0.25 })),
            _ => Err(Error::DeviceLost("microphone")),
        }));
    let recorder =
        Recorder::start(Config { microphone, ..config(&path, Box::new(|| Ok(Box::new(replay())))) }).unwrap();
    sleep(Duration::from_millis(2500));
    assert!(opened.load(Relaxed) >= 2, "the lost microphone was retried");
    let duration = recorder.status().duration.as_secs_f64();
    let stopped = Instant::now();
    recorder.stop().unwrap();
    assert!(stopped.elapsed() < Duration::from_secs(2), "stopping does not wait for the microphone");
    if let Some(audio) = probe(&path, "a") {
        assert!(close(audio.0, duration, 0.2), "silence fills the gap: {audio:?} {duration}");
    }
    if let Some(video) = probe(&path, "v") {
        assert!(close(video.0, duration, 0.2), "{video:?} {duration}");
    }
}

#[test]
fn devices_that_cannot_open_fail_the_start_without_leaving_a_file() {
    let path = output("denied");
    let microphone: Option<opr_engine::session::OpenAudio> =
        Some(Box::new(|| Err(Error::PermissionDenied("microphone"))));
    let started = Recorder::start(Config { microphone, ..config(&path, Box::new(|| Ok(Box::new(replay())))) });
    assert!(matches!(started, Err(Error::PermissionDenied("microphone"))));
    let started = Recorder::start(config(&path, Box::new(|| Err(Error::Unsupported("no encoder".into())))));
    assert!(matches!(started, Err(Error::Unsupported(_))));
    assert!(!path.exists());
}

/// The pointer log and the camera file of `path`, as the engine names them.
fn extras(path: &Path) -> [PathBuf; 2] {
    [path.with_extension("pointer.csv"), path.with_extension("camera.mp4")]
}

fn with_extras(path: &Path) -> Config {
    let camera = Arc::new(Webcam(Latest::default()));
    let pointer = Some(PointerUse { source: Source::Window(0), log: true, zoom: false });
    Config { camera: Some(camera), camera_file: true, pointer, ..config(path, Box::new(|| Ok(Box::new(replay())))) }
}

#[test]
fn a_failed_start_removes_only_what_it_created() {
    let path = output("failed_extras");
    for file in extras(&path) {
        std::fs::write(file, b"someone else's").unwrap();
    }
    let microphone: Option<opr_engine::session::OpenAudio> =
        Some(Box::new(|| Err(Error::PermissionDenied("microphone"))));
    assert!(Recorder::start(Config { microphone, ..with_extras(&path) }).is_err());
    for file in extras(&path) {
        assert_eq!(std::fs::read(&file).unwrap(), b"someone else's", "{file:?} was deleted or changed");
    }
}

#[test]
fn a_recording_names_the_extra_files_it_created_and_leaves_others_alone() {
    let path = output("owned_extras");
    let recorder = Recorder::start(with_extras(&path)).unwrap();
    wait_for(|| extras(&path)[0].exists());
    let recording = recorder.stop().unwrap();
    assert_eq!(recording.aux, [extras(&path)[0].clone()], "the camera sent no picture, so it made no file");

    let path = output("taken_extras");
    std::fs::write(extras(&path)[0].clone(), b"someone else's").unwrap();
    let recorder = Recorder::start(with_extras(&path)).unwrap();
    sleep(Duration::from_millis(300));
    let recording = recorder.stop().unwrap();
    assert!(recording.aux.is_empty() && recording.warning.is_some(), "{:?}", recording.warning);
    assert_eq!(std::fs::read(&extras(&path)[0]).unwrap(), b"someone else's");
}

/// The extra names were free when the start began, but another program takes them before the recording creates
/// its own files: those are not the recording's, whether the start fails or succeeds.
#[test]
fn a_file_that_appears_during_the_start_is_never_taken_for_the_recordings_own() {
    let plant = |path: &Path| -> OpenVideo {
        let files = extras(path);
        Box::new(move || {
            for file in &files {
                std::fs::write(file, b"someone else's").unwrap();
            }
            Ok(Box::new(replay()))
        })
    };
    let intact = |path: &Path| {
        for file in extras(path) {
            assert_eq!(std::fs::read(&file).unwrap(), b"someone else's", "{file:?} was deleted or changed");
        }
    };
    let path = output("late_extras_failed");
    let microphone: Option<opr_engine::session::OpenAudio> = Some(Box::new(|| {
        sleep(Duration::from_millis(300));
        Err(Error::PermissionDenied("microphone"))
    }));
    assert!(Recorder::start(Config { microphone, video: plant(&path), ..with_extras(&path) }).is_err());
    intact(&path);

    let path = output("late_extras");
    let recorder = Recorder::start(Config { video: plant(&path), ..with_extras(&path) }).unwrap();
    sleep(Duration::from_millis(300));
    let recording = recorder.stop().unwrap();
    assert!(recording.aux.is_empty(), "{:?}", recording.aux);
    intact(&path);
}

#[test]
fn a_start_can_be_given_up_while_a_device_does_not_answer() {
    let path = output("cancel");
    let cancel = Arc::new(AtomicBool::new(false));
    let silent: opr_engine::session::OpenAudio = Box::new(|| {
        sleep(Duration::from_secs(3600));
        Err(Error::DeviceLost("microphone"))
    });
    let config = Config {
        microphone: Some(silent),
        camera_file: false,
        cancel: cancel.clone(),
        ..config(&path, Box::new(|| Ok(Box::new(replay()))))
    };
    let starting = std::thread::spawn(move || Recorder::start(config).is_err());
    sleep(Duration::from_millis(300));
    assert!(!starting.is_finished());
    cancel.store(true, Relaxed);
    let begin = Instant::now();
    assert!(starting.join().unwrap());
    assert!(begin.elapsed() < Duration::from_secs(8), "{:?}", begin.elapsed());
    assert!(!path.exists());
}

#[test]
fn an_unwritable_folder_fails_the_start() {
    let path = output("missing").with_file_name("no/such/folder.mp4");
    let started = Recorder::start(config(&path, Box::new(|| Ok(Box::new(replay())))));
    assert!(matches!(started, Err(Error::Io(_))));
}

/// Starts with a microphone and a screen that take `audio` and `video` to open: how long the start took,
/// and the host times at which the sound was ready and the first picture was made.
fn slow_start(name: &str, audio: Duration, video: Duration) -> (Duration, i64, i64) {
    let path = output(name);
    let (ready, first) = (Arc::new(AtomicI64::new(0)), Arc::new(AtomicI64::new(0)));
    let (stamp, first_encode) = (ready.clone(), first.clone());
    let screen = move || {
        sleep(video);
        Ok(Box::new(Replay { first_encode: first_encode.clone(), ..replay() }) as _)
    };
    let microphone: Option<opr_engine::session::OpenAudio> = Some(Box::new(move || {
        sleep(audio);
        Ok(Box::new(Tone { next: platform::now(), blocks: u32::MAX, level: 0.25 }))
    }));
    let aac = Box::new(move |_| {
        stamp.store(platform::now(), Relaxed); // the last step before the audio reports
        Ok(Box::new(FakeAac) as _)
    });
    let begin = Instant::now();
    let recorder = Recorder::start(Config { microphone, aac, ..config(&path, Box::new(screen)) }).unwrap();
    let took = begin.elapsed();
    sleep(Duration::from_millis(100));
    recorder.stop().unwrap();
    (took, ready.load(Relaxed), first.load(Relaxed))
}

#[test]
fn the_screen_opens_while_the_headset_does() {
    let (took, ..) = slow_start("overlap", Duration::from_millis(400), Duration::from_millis(400));
    assert!(took < Duration::from_millis(650), "{took:?}: one open after the other takes 800 ms");
}

#[test]
fn the_clock_waits_for_a_slow_headset() {
    let (_, audio_ready, first_picture) = slow_start("headset", Duration::from_millis(400), Duration::ZERO);
    assert!(first_picture >= audio_ready && first_picture > 0, "{first_picture} {audio_ready}");
}

#[test]
fn a_headset_that_fails_releases_the_screen_it_opened() {
    let path = output("headset-denied");
    let layers = Arc::new(AtomicU32::new(0));
    let held = layers.clone();
    let screen = move || {
        sleep(Duration::from_millis(200));
        Ok(Box::new(Replay { layers: held.clone(), ..replay() }) as _)
    };
    let microphone: Option<opr_engine::session::OpenAudio> =
        Some(Box::new(|| Err(Error::PermissionDenied("microphone"))));
    let started = Recorder::start(Config { microphone, ..config(&path, Box::new(screen)) });
    assert!(matches!(started, Err(Error::PermissionDenied("microphone"))));
    assert_eq!(Arc::strong_count(&layers), 1, "the screen was closed again");
    assert!(!path.exists());
}

/// Hardware encoders return a packet only when the next frame arrives, which on a static screen
/// takes a second. The sound of that second must not be lost, or everything after it is early.
#[test]
fn a_late_first_packet_costs_no_audio() {
    struct Late {
        replay: Replay,
        held: Option<i64>,
    }
    impl VideoPath for Late {
        fn update(&mut self) -> Result<Option<Change>> {
            Ok((self.replay.encoded == 0 && self.held.is_none()).then_some(Change::WHOLE)) // one picture, then a static screen
        }
        fn encode(&mut self, layers: &[Layer], pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
            match self.held.replace(pts) {
                Some(previous) => self.replay.encode(layers, previous, hint, sink),
                None => Ok(()),
            }
        }
        fn finish(&mut self, sink: PacketSink) -> Result<()> {
            let hint = FrameHint { key: true, qp: 28, camera: 0 };
            self.held.take().map_or(Ok(()), |pts| self.replay.encode(&[], pts, hint, sink))
        }
        fn size(&self) -> (u32, u32) {
            (64, 64)
        }
        fn name(&self) -> String {
            "late".into()
        }
    }
    let path = output("late");
    let video = || Ok(Box::new(Late { replay: replay(), held: None }) as _);
    let recorder = Recorder::start(Config { microphone: tone(u32::MAX), ..config(&path, Box::new(video)) }).unwrap();
    sleep(Duration::from_millis(1800));
    let duration = recorder.status().duration.as_secs_f64();
    recorder.stop().unwrap();
    if let Some(audio) = probe(&path, "a") {
        assert!(audio.1 as f64 >= duration * 48000.0 / 1024.0, "{audio:?} in {duration} s");
    }
}

#[test]
fn a_hanging_driver_cannot_keep_the_file_open() {
    let path = output("hang");
    let video = || Ok(Box::new(Replay { encode_time: Duration::from_secs(3600), fail_after: 1, ..replay() }) as _);
    let recorder = Recorder::start(config(&path, Box::new(video))).unwrap();
    sleep(Duration::from_millis(300));
    let begin = std::time::Instant::now();
    let _ = recorder.stop(); // nothing was encoded, so there is no video to save
    assert!(begin.elapsed() < Duration::from_secs(8), "{:?}", begin.elapsed());
}

#[test]
fn the_replay_saves_the_last_seconds_while_the_recording_goes_on() {
    let start = |name, seconds| {
        let path = output(name);
        let config = Config {
            microphone: tone(u32::MAX),
            replay: Duration::from_secs(seconds),
            pointer: None,
            ..config(&path, Box::new(|| Ok(Box::new(replay()))))
        };
        (path, Recorder::start(config).unwrap())
    };
    let (path, off) = start("replay-off", 0);
    sleep(Duration::from_millis(300));
    assert!(off.save_replay(&path.with_file_name("none.mp4")).unwrap_err().to_string().contains("off"));
    off.stop().unwrap();

    let (path, recorder) = start("replay", 1);
    sleep(Duration::from_millis(1800));
    let clip = path.with_file_name("clip.mp4");
    recorder.save_replay(&clip).unwrap();
    assert!(recorder.save_replay(&clip).is_err(), "an existing file is not overwritten");
    let before = recorder.status().duration;
    sleep(Duration::from_millis(300));
    assert!(recorder.status().duration > before, "the recording goes on");
    recorder.stop().unwrap();
    if let (Some(video), Some(audio)) = (probe(&clip, "v"), probe(&clip, "a")) {
        // The 1 s window plus the group that starts before it (one frame here).
        // The audio trails the clock by AUDIO_LATENCY (0.2 s) and one packet, so the clip ends without it.
        assert!(close(video.0, 1.0, 0.15) && close(audio.0, video.0 - 0.25, 0.1), "{video:?} {audio:?}");
        assert!(close(video.1 as f64, 30.0, 6.0), "{video:?}");
    }
}

/// Takes the sound a recording hands to its encoder, to see what the mixer made of the sources.
struct Capture(Arc<std::sync::Mutex<Vec<f32>>>);

impl AacEncoder for Capture {
    fn config(&self) -> (Vec<u8>, u32) {
        FakeAac.config()
    }

    fn encode(&mut self, pcm: &[f32], _: &mut Vec<Vec<u8>>) -> Result<()> {
        self.0.lock().unwrap().extend(pcm);
        Ok(())
    }

    fn finish(&mut self, _: &mut Vec<Vec<u8>>) -> Result<()> {
        Ok(())
    }
}

/// Records for `ms` with the given sources and returns the interleaved sound that reached the encoder.
fn captured(
    name: &str,
    microphone: Option<opr_engine::session::OpenAudio>,
    system: Option<opr_engine::session::OpenAudio>,
    ms: u64,
) -> Vec<f32> {
    let heard = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = heard.clone();
    let path = output(name);
    let recorder = Recorder::start(Config {
        microphone,
        system_audio: system,
        aac: Box::new(move |_| Ok(Box::new(Capture(sink.clone())))),
        ..config(&path, Box::new(|| Ok(Box::new(replay()))))
    })
    .unwrap();
    sleep(Duration::from_millis(ms));
    recorder.stop().unwrap();
    heard.lock().unwrap().clone()
}

/// Frames `from..to` seconds into `pcm`, one channel.
fn left(pcm: &[f32], from: f64, to: f64) -> Vec<f32> {
    pcm.chunks(CHANNELS)
        .skip((from * RATE as f64) as usize)
        .take(((to - from) * RATE as f64) as usize)
        .map(|f| f[0])
        .collect()
}

#[test]
fn a_silent_microphone_leaves_the_system_sound_as_it_was() {
    let pcm = captured("silentmic", level(0.0, u32::MAX), level(0.25, u32::MAX), 1200);
    let middle = left(&pcm, 0.3, 0.8);
    assert_eq!(middle.len(), 24_000);
    assert!(middle.iter().all(|&x| x == 0.25), "the quiet microphone must not change or mute the system sound");
}

#[test]
fn two_loud_sources_are_limited_below_full_scale_without_going_silent() {
    for loud in [0.9, 1.0] {
        let pcm = captured("loud", level(loud, u32::MAX), level(loud, u32::MAX), 1200);
        assert!(pcm.iter().all(|x| x.abs() <= 1.0), "{loud}: clipped above full scale");
        let middle = left(&pcm, 0.3, 0.8);
        assert!(middle.iter().all(|&x| x > 0.95 && x < 1.0), "{loud}: {:?}", &middle[..4]);
    }
}

/// Loopback delivers nothing while nothing plays: a loopback that pauses for 20, 100 and 500 ms.
struct Gappy {
    origin: i64,
    next: i64,
}

impl AudioInput for Gappy {
    fn read(&mut self, lend: &mut dyn FnMut(i64, &[f32])) -> Result<()> {
        const MS: i64 = 1_000_000;
        while self.next + 10 * MS <= platform::now() {
            let at = (self.next - self.origin) / MS;
            if ![(300, 320), (500, 600), (900, 1400)].iter().any(|&(from, to)| (from..to).contains(&at)) {
                lend(self.next, &[0.25; RATE as usize / 100 * CHANNELS]);
            }
            self.next += 10 * MS;
        }
        Ok(())
    }
}

#[test]
fn a_loopback_with_gaps_records_each_as_silence_of_its_length() {
    let open = Box::new(|| Ok(Box::new(Gappy { origin: platform::now(), next: platform::now() }) as _));
    let pcm = captured("gaps", None, Some(open), 2000);
    let sound: Vec<bool> = left(&pcm, 0.0, pcm.len() as f64 / (RATE as f64 * 2.0)).iter().map(|&x| x != 0.0).collect();
    let (first, last) = (sound.iter().position(|&s| s).unwrap(), sound.iter().rposition(|&s| s).unwrap());
    let mut holes = Vec::new();
    for run in sound[first..=last].chunk_by(|a, b| a == b).filter(|r| !r[0]) {
        holes.push(run.len() as i64);
    }
    let frames = |ms: i64| ms * RATE as i64 / 1000;
    assert_eq!(holes.len(), 3, "{holes:?}");
    for (hole, ms) in holes.iter().zip([20, 100, 500]) {
        assert!((hole - frames(ms)).abs() <= 2, "{ms} ms gap became {hole} frames");
    }
}

/// An hour of a device clock that runs 300 ppm fast and stamps its packets with 4 ms of jitter.
#[test]
fn an_hour_of_sound_stays_gap_free_with_placements_that_only_move_forward() {
    use opr_engine::audio::{Mixer, block_start};
    const TICK: i64 = 10_000_000;
    let (mut mixer, mut next, mut last) = (Mixer::new(1), None, i64::MIN);
    let (mut block, mut pulled) = ([0.0_f32; 1024 * CHANNELS], 0_u64);
    for k in 0..360_000_i64 {
        let jitter = (k * 7919 % 9 - 4) * 1_000_000;
        let start = block_start(&mut next, (k as f64 * TICK as f64 / 1.0003) as i64 + jitter, 480);
        assert!(start > last, "block {k} is placed at {start} after {last}");
        last = start;
        mixer.push(0, start, &[0.25; 480 * CHANNELS]);
        while mixer.pull(start - 200_000_000, &mut block) {
            // The first pull covers the time before the first block, which is silence.
            if pulled > 0 {
                assert!(block.iter().all(|&x| x == 0.25), "a hole or a repeat at pull {pulled}, block {k}");
            }
            pulled += 1;
        }
    }
    assert!(pulled > 168_000, "{pulled} packets in an hour");
}

#[test]
fn a_microphone_alone_gets_the_speech_bitrate_and_nothing_else_changes() {
    let (speech, other) = (opr_engine::audio::SPEECH_BITRATE, 128_000);
    // (microphone, system sound, explicit bitrate, quality, expected)
    for (mic, system, explicit, quality, expected) in [
        (true, false, None, Quality::Automatic, speech),
        (true, true, None, Quality::Automatic, other),
        (false, true, None, Quality::Automatic, other),
        (true, false, Some(192_000), Quality::Automatic, 192_000),
        (true, false, None, Quality::Maximum, 192_000),
    ] {
        for opus in [false, true] {
            let seen = Arc::new(AtomicU32::new(0));
            let sink = seen.clone();
            let path = output("rate");
            let recorder = Recorder::start(Config {
                microphone: mic.then(|| tone(u32::MAX).unwrap()),
                system_audio: system.then(|| tone(u32::MAX).unwrap()),
                audio_bitrate: explicit,
                quality,
                aac: Box::new(move |bitrate| {
                    sink.store(bitrate, Relaxed);
                    Ok(if opus { Box::new(FakeOpus) as _ } else { Box::new(FakeAac) as _ })
                }),
                ..config(&path, Box::new(|| Ok(Box::new(replay()))))
            })
            .unwrap();
            wait_for(|| recorder.status().frames >= 3);
            recorder.stop().unwrap();
            assert_eq!(
                seen.load(Relaxed),
                expected,
                "mic {mic}, system {system}, {explicit:?}, {quality:?}, opus {opus}"
            );
        }
    }
}

/// Said while the microphone may be heard, and while it may not.
const SPEECH: f64 = 500.0;
const SECRET: f64 = 3000.0;
const SYSTEM: f64 = 1000.0;

/// Host times at which the room switches between speech and secret, oldest first.
type Room = Arc<Mutex<Vec<i64>>>;

/// A microphone in `room`, or a loopback that plays `SYSTEM` without one.
struct Heard {
    next: i64,
    room: Option<Room>,
    /// How much later than it was said the device or the sound server stamps a block, and delivers it.
    late: i64,
    /// Fails after this many blocks of 10 ms.
    blocks: u32,
}

impl AudioInput for Heard {
    fn read(&mut self, lend: &mut dyn FnMut(i64, &[f32])) -> Result<()> {
        while self.next + self.late + 10_000_000 <= platform::now() {
            if self.blocks == 0 {
                return Err(Error::DeviceLost("microphone"));
            }
            self.blocks -= 1;
            let samples: Vec<f32> = (0..RATE as i64 / 100)
                .flat_map(|i| {
                    let t = self.next + i * 1_000_000_000 / RATE as i64;
                    // Together below the limiter, which would add tones of its own.
                    let (hz, level) = self.room.as_ref().map_or((SYSTEM, 0.2), |room| {
                        let switches = room.lock().unwrap().iter().filter(|&&at| at <= t).count();
                        (if switches % 2 == 1 { SECRET } else { SPEECH }, 0.5)
                    });
                    [level * (std::f64::consts::TAU * hz * (t % 1_000_000_000) as f64 / 1e9).sin() as f32; CHANNELS]
                })
                .collect();
            lend(self.next + self.late, &samples);
            self.next += 10_000_000;
        }
        Ok(())
    }
}

/// A recording with the real sound encoder of a microphone that is lost once after `blocks` blocks.
struct Take {
    path: PathBuf,
    room: Room,
    recorder: Recorder,
    /// The spans of speech that must be in the file, in seconds.
    speech: Vec<(f64, f64)>,
    since: Option<f64>,
}

impl Take {
    fn start(name: &str, late: i64, blocks: u32, edit: impl FnOnce(&mut Config)) -> Self {
        let (path, room) = (output(name), Room::default());
        let (hears, blocks) = (room.clone(), AtomicU32::new(blocks));
        let mut config = Config {
            microphone: Some(Box::new(move || {
                let blocks = blocks.swap(u32::MAX, Relaxed);
                Ok(Box::new(Heard { next: platform::now(), room: Some(hears.clone()), late, blocks }))
            })),
            aac: Box::new(platform::aac_encoder),
            ..config(&path, Box::new(|| Ok(Box::new(replay()))))
        };
        edit(&mut config);
        let recorder = Recorder::start(config).unwrap();
        let mut take = Self { path, room, recorder, speech: Vec::new(), since: None };
        take.speech_from(0.15);
        take
    }

    fn now(&self) -> f64 {
        self.recorder.status().duration.as_secs_f64()
    }

    /// Speech is expected from `after` seconds from now on, up to the next `speech_ends`.
    fn speech_from(&mut self, after: f64) {
        self.since = Some(self.now() + after);
    }

    /// Up to a little before now: the last block and packet belong to what follows.
    fn speech_ends(&mut self) {
        let end = self.now() - 0.1;
        self.speech.extend(self.since.take().filter(|&from| from < end).map(|from| (from, end)));
    }

    /// The secret is told strictly between the return of the one call and the begin of the other.
    fn mute(&mut self) {
        self.speech_ends();
        self.recorder.mute_microphone(true);
        self.room.lock().unwrap().push(platform::now());
    }

    fn unmute(&mut self) {
        self.room.lock().unwrap().push(platform::now());
        self.recorder.mute_microphone(false);
        self.speech_from(0.3);
    }

    fn stop(mut self) {
        self.speech_ends();
        self.recorder.stop().unwrap();
        check(&self.path, 0, &self.speech);
    }
}

/// Track `track` of the sound in `file`, decoded; `None` without ffmpeg.
fn decode(file: &Path, track: usize) -> Option<Vec<f32>> {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(file)
        .args(["-map", &format!("0:a:{track}"), "-ac", "1", "-ar", &RATE.to_string(), "-f", "f32le", "-"])
        .output()
        .ok()?;
    assert!(out.stderr.is_empty(), "{}", String::from_utf8_lossy(&out.stderr));
    Some(out.stdout.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect())
}

/// The moments, every 5 ms, around which `pcm` holds a tone of `hz`: from a fiftieth of its level on, and more than
/// beside it. A sound that begins or ends abruptly has a little of every tone.
fn heard(pcm: &[f32], hz: f64) -> Vec<f64> {
    const WINDOW: usize = RATE as usize / 50;
    let turn = std::f64::consts::TAU / WINDOW as f64;
    let wave = |hz: f64| -> Vec<(f64, f64)> {
        let point = |i: usize| {
            let (sin, cos) = (turn * i as f64 * hz / 50.0).sin_cos();
            let hann = 1.0 - (turn * i as f64).cos();
            (hann * sin, hann * cos)
        };
        (0..WINDOW).map(point).collect()
    };
    let level = |part: &[f32], wave: &[(f64, f64)]| {
        let sum = |f: fn(&(f64, f64)) -> f64| part.iter().zip(wave).map(|(&x, w)| x as f64 * f(w)).sum::<f64>();
        2.0 * sum(|w| w.0).hypot(sum(|w| w.1)) / WINDOW as f64
    };
    let (tone, below, above) = (wave(hz), wave(hz - 400.0), wave(hz + 400.0));
    let there = |part: &[f32]| {
        let level_of = level(part, &tone);
        level_of > 0.01 && level_of > 1.5 * level(part, &below).max(level(part, &above))
    };
    let at = pcm.windows(WINDOW).step_by(RATE as usize / 200).enumerate();
    at.filter(|(_, part)| there(part)).map(|(i, _)| i as f64 * 0.005 + 0.01).collect()
}

/// The decoded `track` holds nothing of the secret, and all of the speech.
fn check(file: &Path, track: usize, speech: &[(f64, f64)]) {
    let Some(pcm) = decode(file, track) else { return };
    // Not in the first moments, long before the secret is told, while a decoder still settles.
    let secret: Vec<f64> = heard(&pcm, SECRET).into_iter().filter(|&t| t > 0.05).collect();
    assert!(secret.is_empty(), "track {track}: {} ms said while muted, at {secret:.3?}", secret.len() * 5);
    let kept = heard(&pcm, SPEECH);
    for &(from, to) in speech {
        let (n, all) = (kept.iter().filter(|&&t| t > from && t < to).count() as f64, (to - from) / 0.005);
        assert!(n >= all - 2.0, "track {track}: {n} of {all:.0} moments of speech between {from:.3} and {to:.3} s");
    }
}

fn ms(ms: u64) {
    sleep(Duration::from_millis(ms));
}

#[test]
fn nothing_said_while_muted_is_in_the_file() {
    // A device or sound server may stamp what it hears later than it was said.
    for (name, late) in [("muted", 0), ("muted-late", 60_000_000)] {
        let mut take = Take::start(name, late, u32::MAX, |_| ());
        ms(600);
        take.mute();
        ms(500);
        take.unmute();
        ms(700);
        take.stop();
    }
}

#[test]
fn switching_the_microphone_quickly_leaks_nothing() {
    let mut take = Take::start("muted-quickly", 0, u32::MAX, |_| ());
    ms(400);
    for wait in [1, 5, 12, 25, 45, 80, 130, 190, 260, 7, 210, 3] {
        take.mute();
        ms(wait);
        take.unmute();
        ms(wait / 2);
    }
    ms(600);
    take.stop();
}

#[test]
fn a_pause_does_not_bring_back_what_was_said_while_muted() {
    let mut take = Take::start("muted-paused", 0, u32::MAX, |_| ());
    ms(400);
    // Switched on during the pause, during the recording after it, and off during the pause.
    take.mute();
    ms(300);
    take.recorder.pause();
    ms(50);
    take.unmute();
    ms(50);
    take.recorder.resume();
    take.speech_from(0.2);
    ms(500);
    take.mute();
    ms(300);
    take.recorder.pause();
    ms(50);
    take.recorder.resume();
    ms(100);
    take.unmute();
    ms(500);
    take.speech_ends();
    take.recorder.pause();
    ms(50);
    take.mute();
    take.recorder.resume();
    ms(300);
    take.unmute();
    ms(500);
    take.stop();
}

#[test]
fn nothing_said_during_a_pause_is_in_the_file() {
    let mut take = Take::start("said-paused", 0, u32::MAX, |_| ());
    ms(500);
    take.speech_ends();
    take.recorder.pause();
    ms(20); // the block of 10 ms in which the pause begins is recorded whole
    take.room.lock().unwrap().push(platform::now());
    ms(400);
    take.room.lock().unwrap().push(platform::now());
    take.recorder.resume();
    take.speech_from(0.1);
    ms(500);
    take.stop();
}

#[test]
fn stopping_while_muted_or_just_after_leaks_nothing() {
    for (name, on) in [("stopped-muted", None), ("stopped-after", Some(20)), ("stopped-later", Some(120))] {
        let mut take = Take::start(name, 0, u32::MAX, |_| ());
        ms(500);
        take.mute();
        ms(400);
        if let Some(on) = on {
            take.unmute();
            ms(on);
        }
        take.stop();
    }
}

#[test]
fn a_microphone_that_returns_stays_muted() {
    // Lost while muted, and lost before.
    for (name, blocks) in [("muted-lost", 60), ("lost-muted", 30)] {
        let mut take = Take::start(name, 0, blocks, |_| ());
        ms(if blocks == 60 { 400 } else { 600 });
        take.since = take.since.filter(|_| blocks == 60);
        take.mute();
        ms(1500); // it opens again after a second
        take.unmute();
        ms(500);
        take.stop();
    }
}

#[test]
fn muting_silences_the_microphone_in_every_track_and_leaves_the_system_sound() {
    let mut take = Take::start("muted-tracks", 0, u32::MAX, |config| {
        config.separate_audio = true;
        config.system_audio =
            Some(Box::new(|| Ok(Box::new(Heard { next: platform::now(), room: None, late: 0, blocks: u32::MAX }))));
    });
    ms(500);
    take.mute();
    ms(500);
    take.unmute();
    ms(500);
    let (path, speech) = (take.path.clone(), take.speech.clone());
    take.stop();
    check(&path, 1, &speech);
    check(&path, 2, &[]);
    // Below 5: the abrupt start of a tone sounds like every tone for a moment.
    for (track, there) in [(0, true), (1, false), (2, true)] {
        let Some(pcm) = decode(&path, track) else { return };
        let system = heard(&pcm, SYSTEM);
        let all = pcm.len() / (RATE as usize / 200);
        assert!(
            if there { system.len() + 30 > all } else { system.len() < 5 },
            "track {track}: {} of {all}",
            system.len()
        );
    }
}

#[test]
fn a_replay_holds_nothing_said_while_muted() {
    let mut take = Take::start("muted-replay", 0, u32::MAX, |config| config.replay = Duration::from_secs(3));
    ms(500);
    take.mute();
    ms(500);
    let clip = |name: &str, take: &Take| {
        let clip = take.path.with_file_name(name);
        take.recorder.save_replay(&clip).unwrap();
        check(&clip, 0, &[]);
    };
    clip("while.mp4", &take);
    take.unmute();
    ms(450);
    clip("after.mp4", &take);
    take.stop();
}
