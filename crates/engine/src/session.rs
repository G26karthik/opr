//! A recording: owns the threads, the shared clock and the output file.
//!
//! Nothing queues without a bound. The video thread takes the newest picture whenever the previous
//! one is encoded and its time has come, so a slow computer records fewer frames at an even pace. Encoded packets go
//! to the writer thread through a bounded channel, which absorbs disk hiccups.

use crate::{
    Error, Result,
    audio::{AacEncoder, AudioInput, CHANNELS, Mixer, RATE, Silence, fade_in},
    camera::{CameraFeed, CameraLayout, CameraRenderer},
    frame::PixelFormat,
    mp4::{AudioTrack, Mp4Writer, VideoTrack},
    platform::{self, Quality},
    pointer::Pointer,
    replay::{Clip, Ring},
    schedule::Scheduler,
    soft::SoftwarePath,
    timeline::{SECOND, Timeline},
    video::{Camera, CameraFrame, Change, Nv12Encoder, VideoPacket, VideoPath, merge},
    zoom::Zoom,
};
use std::{
    cell::Cell,
    fs,
    io::Write as _,
    mem,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{
            AtomicBool, AtomicI64, AtomicU32, AtomicU64,
            Ordering::{Acquire, Relaxed, Release},
        },
        mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

/// How late screen pictures are stamped: about 20 ms after they were painted, with a hardware encoder on Windows
/// (docs/dev/research/frame-delivery.md). Not measured elsewhere, so nothing is assumed there.
const SCREEN_LATE: i64 = if cfg!(windows) { SECOND / 50 } else { 0 };
/// The newest picture of a 30 a second camera is on average half a frame old, beyond its delay, when it is drawn.
const CAMERA_WAIT: i64 = SECOND / 60;

/// How much later than captured all sound is written: one value for the whole file, so that nothing ever jumps.
///
/// The picture lags the sound: the screen by `screen`, a face in the camera bubble by the camera's delay and more.
/// ITU-R BT.1359 puts the notice threshold at 45 ms for sound ahead of the picture and at 125 ms for sound behind it,
/// so the result leaves both errors at the same share of their threshold: `(face - s) / 45 = (s - screen) / 125`.
/// `camera` is [`Camera::delay`] of a camera that is drawn into the picture.
fn sound_delay(screen: i64, camera: Option<i64>) -> i64 {
    const MS: i64 = SECOND / 1000;
    // Under 5 ms the driver gave no capture time (pictures are stamped as they arrive); over half a second is no
    // camera's delay.
    let Some(delay) = camera.filter(|d| (5 * MS..=500 * MS).contains(d)) else { return screen };
    // At most 100 ms behind the screen, short of the 125 ms that is noticed.
    ((125 * (delay + CAMERA_WAIT) + 45 * screen) / 170).min(screen + 100 * MS)
}

/// Sound stamped up to this long after the microphone was switched on again is still left out: a device with a delay
/// of its own stamps a block later than it was said, and Linux stamps it only when it arrives.
const UNMUTE_GUARD: i64 = if cfg!(target_os = "linux") { SECOND / 5 } else { SECOND / 10 };
/// How long late audio blocks may take to arrive before they are mixed.
const AUDIO_LATENCY: i64 = SECOND / 5;
/// How often per frame interval the screen is checked for a new picture.
const POLLS: i64 = 8;
const OPEN_TIMEOUT: i64 = 10 * SECOND;
/// A driver update or a switched display can take this long.
const REOPEN_TIMEOUT: i64 = if cfg!(test) { 2 * SECOND } else { 60 * SECOND };
/// How long after the end the writer waits for threads that hang in a driver.
const END_TIMEOUT: i64 = 5 * SECOND;
/// Packets buffered towards the disk: several seconds of audio and video.
const WRITER_QUEUE: usize = 256;

pub type OpenVideo = Box<dyn Fn() -> Result<Box<dyn VideoPath>> + Send>;
pub type OpenAudio = Box<dyn Fn() -> Result<Box<dyn AudioInput>> + Send>;
pub type OpenAac = Box<dyn Fn(u32) -> Result<Box<dyn AacEncoder>> + Send>;

/// Where the camera goes. It can be changed before the recording has begun as well as while it runs, so that a camera
/// hidden during the countdown is in no picture.
#[derive(Clone)]
pub struct LiveLayout(Arc<Mutex<(u64, CameraLayout)>>);

impl LiveLayout {
    pub fn set(&self, layout: CameraLayout) {
        let mut current = self.now();
        *current = (current.0 + 1, layout);
    }

    /// The layout with its number, which grows with every change.
    fn now(&self) -> MutexGuard<'_, (u64, CameraLayout)> {
        lock(&self.0)
    }
}

impl From<CameraLayout> for LiveLayout {
    fn from(layout: CameraLayout) -> Self {
        Self(Arc::new(Mutex::new((1, layout))))
    }
}

impl Default for LiveLayout {
    fn default() -> Self {
        CameraLayout::default().into()
    }
}

/// Everything a recording needs. Devices come as factories, because each is opened on the thread
/// that uses it and is reopened there after a failure.
pub struct Config {
    pub output: PathBuf,
    pub fps: u32,
    pub quality: Quality,
    /// Sound bitrate in bits per second; `None` follows the quality. See [`audio::bitrate`].
    pub audio_bitrate: Option<u32>,
    /// Recording begins this long after `start` is called; devices open in the meantime.
    pub countdown: Duration,
    pub video: OpenVideo,
    pub camera: Option<Arc<dyn Camera>>,
    pub layout: LiveLayout,
    pub microphone: Option<OpenAudio>,
    pub system_audio: Option<OpenAudio>,
    pub aac: OpenAac,
    /// Besides the mix (track 1), writes the microphone and the system sound as tracks of their own.
    pub separate_audio: bool,
    /// Keeps track of this much of the latest video and sound in the recording file for [`Recorder::save_replay`]; zero is off.
    pub replay: Duration,
    /// Follows the pointer: for a log, click zoom or both. A log that cannot be written is dropped with a warning
    /// and the recording goes on.
    pub pointer: Option<PointerUse>,
    /// Writes the camera alone to `<name>.camera.mp4` instead of onto the screen. A camera file that cannot be
    /// written is dropped with a warning and the screen recording goes on.
    pub camera_file: bool,
    /// Set it to give up a start that is still under way: a device may take long to open, or never answer.
    pub cancel: Arc<AtomicBool>,
}

/// What the pointer is followed for.
#[derive(Clone, Debug)]
pub struct PointerUse {
    /// What the video captures.
    pub source: platform::Source,
    /// Writes the pointer next to the output as `<name>.pointer.csv` (see [`crate::pointer`]).
    pub log: bool,
    /// Zooms in where the left button is pressed (see [`crate::zoom`]); only paths that can crop do.
    pub zoom: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    /// Recorded media time.
    pub duration: Duration,
    pub frames: u64,
    /// Frames skipped because the previous one was still being encoded. An estimate from the encode call alone: it
    /// does not see pictures the OS never delivered or time spent reading the screen back.
    pub dropped: u64,
    pub paused: bool,
    /// Peak microphone level since the last query, 0.0..=1.0.
    pub level: f32,
    /// The capture and encoding backend in use.
    pub backend: String,
    /// The encoder of the separate camera file, empty while there is none.
    pub camera_backend: String,
    /// The latest problem that did not stop the recording.
    pub warning: Option<String>,
    pub finished: bool,
}

/// What a warning is about; a new one replaces the last of the same topic only.
///
/// The microphone and the camera have their own, so that one does not overwrite the other.
#[derive(Clone, Copy, PartialEq)]
enum Topic {
    Other,
    Microphone,
    SystemAudio,
    AudioEncoder,
    Camera,
    Picture,
    Slept,
    /// Why the recording ended by itself.
    End,
    Unfinished,
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    /// The audio devices are open, so the clock may start.
    devices_open: AtomicBool,
    finished: AtomicBool,
    frames: AtomicU64,
    dropped: AtomicU64,
    level: AtomicU32,
    muted: AtomicBool,
    /// Host time at which the microphone was last switched on again.
    unmuted_at: AtomicI64,
    /// `None` until the first screen picture arrived.
    timeline: Mutex<Option<Timeline>>,
    layout: LiveLayout,
    backend: Mutex<String>,
    camera_backend: Mutex<String>,
    /// How much later than captured the sound is written; see [`sound_delay`].
    sound_delay: i64,
    /// What did not stop the recording, at most one per topic, oldest first.
    warnings: Mutex<Vec<(Topic, String)>>,
    /// The files this recording has made with `create_new`.
    created: Mutex<Vec<PathBuf>>,
    /// `None` when the replay is off, so that the writer takes no lock for it.
    replay: Option<Mutex<Ring>>,
    /// A file could not be completed.
    unfinished: AtomicBool,
}

impl Shared {
    fn warn(&self, e: &Error) {
        self.warn_as(Topic::Other, e.to_string());
    }

    fn warn_as(&self, topic: Topic, text: impl Into<String>) {
        let (mut warnings, text) = (lock(&self.warnings), text.into());
        // A problem that repeats keeps its place, so that it does not hide a newer one.
        if !warnings.iter().any(|(t, old)| *t == topic && *old == text) {
            warnings.retain(|(t, _)| *t != topic);
            warnings.push((topic, text));
        }
    }

    /// A file was left without its final index.
    fn incomplete(&self, e: &Error) {
        self.unfinished.store(true, Relaxed);
        let text = format!("A file could not be completed; OPR tries to repair it the next time it starts. {e}");
        self.warn_as(Topic::Unfinished, text);
    }

    fn unwarn(&self, topic: Topic) {
        lock(&self.warnings).retain(|(t, _)| *t != topic);
    }

    /// The one to show: why the recording ended or is paused, or else the newest.
    fn warning(&self) -> Option<String> {
        let warnings = lock(&self.warnings);
        let first = warnings.iter().find(|(t, _)| matches!(t, Topic::Slept | Topic::End));
        first.or(warnings.last()).map(|(_, text)| text.clone())
    }

    /// Freezes the clock first, so that audio and video end at the same instant.
    fn end(&self) {
        self.clock(|t, now| t.pause(now));
        self.stop.store(true, Relaxed);
    }

    /// Runs `f` on the timeline with the current host time, once recording has begun.
    fn clock<T>(&self, f: impl FnOnce(&mut Timeline, i64) -> T) -> Option<T> {
        let now = platform::now();
        let mut slept = false;
        let out = lock(&self.timeline).as_mut().map(|t| {
            slept = t.advance(now, platform::uptime());
            f(t, now)
        });
        if slept {
            self.warn_as(Topic::Slept, "Paused after the computer slept. Press Resume to continue.");
        }
        out
    }
}

/// A panicking thread ends its recording anyway; the plain data behind these locks stays valid.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Recorder {
    shared: Arc<Shared>,
    writer: Option<JoinHandle<Vec<PathBuf>>>,
    camera: Option<JoinHandle<()>>,
    /// The names of the pointer log and camera file, whether or not this recording gets to create them.
    extras: Vec<PathBuf>,
}

pub struct Recording {
    /// Usually one file. The video continues in further files if the capture had to be restarted
    /// midway, for example after a graphics driver reset.
    pub files: Vec<PathBuf>,
    /// The pointer log and the camera file this recording created. The recording owns exactly these besides
    /// `files`; a file of the same name that was there before the start is not listed and never touched.
    pub aux: Vec<PathBuf>,
    /// Why the recording may be shorter or poorer than expected.
    pub warning: Option<String>,
    /// A file could not be completed: keep the crash marker, so that it is repaired later.
    pub unfinished: bool,
}

impl Recorder {
    /// Returns once the first picture is recorded, or with the reason why that is impossible.
    pub fn start(config: Config) -> Result<Self> {
        let Config {
            output,
            fps,
            quality,
            audio_bitrate,
            countdown,
            video,
            camera,
            layout,
            microphone,
            system_audio,
            aac,
            separate_audio,
            replay,
            pointer,
            camera_file,
            cancel,
        } = config;
        trace_start("called");
        // Below this much free commit the OS allocator fails inside drivers and threads, which kills the
        // process without a message (measured on one AMD machine: 1080p needs about 116 MB). Asking here
        // makes it a normal error. shortcut: a measured size, not a promise; raise it if encoders grow.
        if Vec::<u8>::new().try_reserve_exact(112 << 20).is_err() {
            return Err(Error::platform("Starting the recording", "not enough memory to record"));
        }
        let pointer_file = pointer.as_ref().filter(|p| p.log).map(|_| output.with_extension("pointer.csv"));
        let pointer = pointer.map(|p| (p, pointer_file.clone()));
        let camera_file =
            camera.as_ref().filter(|_| camera_file).map(|c| (c.clone(), output.with_extension("camera.mp4")));
        let camera = camera.filter(|_| camera_file.is_none());
        let extras: Vec<PathBuf> =
            pointer_file.iter().chain(camera_file.iter().map(|(_, path)| path)).cloned().collect();
        let bitrate = crate::audio::bitrate(quality, audio_bitrate, microphone.is_some() && system_audio.is_none());
        let begin = platform::now() + countdown.as_nanos() as i64;
        let ring = (!replay.is_zero()).then(|| Ring::new(replay));
        let has_audio = microphone.is_some() || system_audio.is_some();
        // Decided here for the whole recording: the camera runs since the preview, and hiding or showing it later
        // must not move the sound.
        let drawn = camera.as_ref().filter(|_| layout.now().1.visible).and_then(|c| c.delay());
        let shared = Arc::new(Shared {
            layout,
            replay: ring.map(Mutex::new),
            sound_delay: if has_audio { sound_delay(SCREEN_LATE, drawn) } else { 0 },
            ..Default::default()
        });
        let (packets, queue) = sync_channel(WRITER_QUEUE);
        // Each thread reports once; a thread that dies without a report shows as a closed channel.
        let audio = has_audio.then(|| {
            let (ready, opened) = sync_channel(1);
            let (shared, packets) = (shared.clone(), packets.clone());
            spawn("audio", move || {
                record_audio(&shared, microphone, system_audio, aac, (separate_audio, bitrate), &packets, ready)
            });
            opened
        });
        let (ready, opened) = sync_channel(1);
        {
            let (shared, ready) = (shared.clone(), ready.clone());
            spawn("video", move || {
                record_video(&shared, &video, camera, (quality, fps), (begin, pointer), &packets, ready)
            });
        }
        let writer = {
            let shared = shared.clone();
            spawn("writer", move || {
                let files = Writer::new(&shared, &output, has_audio, ready).run(&queue);
                shared.end(); // also reached when writing failed
                shared.finished.store(true, Relaxed);
                files
            })
        };
        let camera_thread = camera_file.clone().map(|(camera, path)| {
            let shared = shared.clone();
            spawn("camera", move || {
                record_camera(
                    &shared,
                    camera,
                    &path,
                    (quality, fps),
                    &|size| platform::camera_encoder(size, fps),
                    &platform::free_space,
                )
            })
        });
        let recorder = Self { shared, writer: Some(writer), camera: camera_thread, extras };
        // Opening a Bluetooth headset can take seconds. The screen opens meanwhile, but the clock waits.
        let started = audio
            .map_or(Ok(()), |audio| report(&audio, &cancel, Error::DeviceLost("audio device")))
            .inspect(|()| recorder.shared.devices_open.store(true, Relaxed))
            .and_then(|()| report(&opened, &cancel, Error::SourceClosed));
        if let Err(e) = started {
            // Ends the threads. A cancelled start may have written something already.
            let shared = recorder.shared.clone();
            let _ = recorder.stop();
            for file in lock(&shared.created).iter() {
                let _ = fs::remove_file(file);
            }
            return Err(e);
        }
        Ok(recorder)
    }

    /// Every file this recording has created so far, and no other: each was made with `create_new`.
    pub fn created(&self) -> Vec<PathBuf> {
        lock(&self.shared.created).clone()
    }

    pub fn pause(&self) {
        self.shared.clock(|t, now| t.pause(now));
    }

    pub fn resume(&self) {
        self.shared.clock(|t, now| t.resume(now));
        self.shared.unwarn(Topic::Slept);
    }

    pub fn set_layout(&self, layout: CameraLayout) {
        self.shared.layout.set(layout);
    }

    pub fn mute_microphone(&self, muted: bool) {
        if !muted {
            self.shared.unmuted_at.store(platform::now(), Relaxed);
        }
        self.shared.muted.store(muted, Release);
    }

    pub fn status(&self) -> Status {
        let s = &self.shared;
        let (duration, paused) = s.clock(|t, now| (t.duration(now), t.is_paused())).unwrap_or_default();
        Status {
            duration: Duration::from_nanos(duration as u64),
            frames: s.frames.load(Relaxed),
            dropped: s.dropped.load(Relaxed),
            paused,
            level: f32::from_bits(s.level.swap(0, Relaxed)),
            backend: lock(&s.backend).clone(),
            camera_backend: lock(&s.camera_backend).clone(),
            warning: s.warning(),
            finished: s.finished.load(Relaxed),
        }
    }

    /// Writes the last seconds of the recording to a new file at `path`; the recording goes on meanwhile.
    /// The disk write happens on the calling thread. The audio trails the clock by about 0.25 s, so the
    /// clip's last quarter second has no sound.
    pub fn save_replay(&self, path: &Path) -> Result<()> {
        self.replay_clip()?.save(path)
    }

    /// The last seconds as they are now, cheap to take; `Clip::save` can then run on another thread.
    pub fn replay_clip(&self) -> Result<Clip> {
        let ring = self.shared.replay.as_ref();
        lock(ring.ok_or_else(|| Error::platform("Saving the replay", "the replay buffer is off"))?).clip()
    }

    /// Ends the recording and finishes the file.
    pub fn stop(mut self) -> Result<Recording> {
        self.shared.end();
        let writer = self.writer.take().expect("stop runs once");
        let files = writer.join().unwrap_or_else(|_| {
            self.shared.incomplete(&Error::platform("Writing the file", "internal error"));
            self.created().into_iter().filter(|p| !self.extras.contains(p)).collect()
        });
        match self.camera.take().map(|camera| join_within(camera, CAMERA_END)) {
            Some(Some(Err(_))) => self.shared.incomplete(&Error::platform("The camera file", "internal error")),
            Some(None) => self
                .shared
                .incomplete(&Error::platform("The camera file", "it did not finish in time and may be incomplete")),
            _ => {}
        }
        let unfinished = self.shared.unfinished.load(Relaxed);
        self.shared.unwarn(Topic::Slept); // nothing is left to resume
        let warnings = mem::take(&mut *lock(&self.shared.warnings));
        let ended = warnings.iter().any(|(t, _)| *t == Topic::End);
        let mut warnings: Vec<String> = warnings.into_iter().map(|w| w.1).collect();
        if ended && !files.is_empty() && !unfinished {
            warnings.push("What was recorded is saved.".into());
        }
        let warning = (!warnings.is_empty()).then(|| warnings.join(" "));
        let created = self.created();
        let aux = mem::take(&mut self.extras).into_iter().filter(|p| created.contains(p) && p.exists()).collect();
        Ok(Recording { files, aux, warning, unfinished })
    }
}

impl Drop for Recorder {
    /// Dropping without `stop` still completes the file.
    fn drop(&mut self) {
        self.shared.end();
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
        if let Some(camera) = self.camera.take() {
            join_within(camera, CAMERA_END);
        }
    }
}

/// Waits for the report of a thread that opens devices; `lost` if it died without one.
fn report(opened: &Receiver<Result<()>>, cancel: &AtomicBool, lost: Error) -> Result<()> {
    loop {
        match opened.recv_timeout(Duration::from_millis(50)) {
            Ok(result) => return result,
            Err(RecvTimeoutError::Disconnected) => return Err(lost),
            Err(RecvTimeoutError::Timeout) if cancel.load(Relaxed) => return Err(lost),
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

/// `OPR_TRACE_START=1` prints when each step of a start was done, on [`platform::now`]'s clock, to find what is slow.
pub(crate) fn trace_start(step: &str) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("OPR_TRACE_START").is_some()) {
        // Not `eprintln`: it panics where there is nowhere to write.
        let _ = writeln!(std::io::stderr(), "start: {step} at {} ms", platform::now() / 1_000_000);
    }
}

fn spawn<T: Send + 'static>(name: &str, f: impl FnOnce() -> T + Send + 'static) -> JoinHandle<T> {
    thread::Builder::new().name(format!("opr-{name}")).spawn(f).expect("the OS can start a thread")
}

enum Packet {
    /// Sent before the first packet of each kind. Video starts again, with the media time from
    /// which it continues, when the capture had to be reopened.
    AudioStart(Vec<AudioTrack>),
    VideoStart(VideoTrack, i64),
    Video(VideoPacket),
    /// The track's index, then one encoded packet.
    Audio(usize, Vec<u8>),
    AudioEnd,
    VideoEnd,
}

/// One audio track: a mix of some of the sources, with its own encoder.
struct Lane {
    mixer: Mixer,
    encoder: Box<dyn AacEncoder>,
    silence: Silence,
    /// Takes only the microphone (true) or only the system sound (false); `None` takes both.
    only: Option<bool>,
    encoded: Vec<Vec<u8>>,
}

fn record_audio(
    shared: &Shared,
    microphone: Option<OpenAudio>,
    system_audio: Option<OpenAudio>,
    aac: OpenAac,
    (separate, bitrate): (bool, u32),
    packets: &SyncSender<Packet>,
    ready: SyncSender<Result<()>>,
) {
    let mut sources = Vec::new();
    // Track 1 is always the full mix; the others only help where the two differ.
    let (mut lanes, mut tracks) = (Vec::new(), Vec::new());
    {
        let separate = separate && microphone.is_some() && system_audio.is_some();
        let opened = (|| {
            if let Some(open) = microphone {
                sources.push(Source::new(Some(open()?), open, true));
                trace_start("microphone open");
            }
            if let Some(open) = system_audio {
                // Optional in practice: a computer without any output device can still record.
                let input = open().inspect_err(|e| shared.warn_as(Topic::SystemAudio, e.to_string())).ok();
                trace_start(if input.is_some() { "system sound open" } else { "system sound failed" });
                sources.push(Source::new(input, open, false));
            }
            let wanted = if separate { vec![None, Some(true), Some(false)] } else { vec![None] };
            for only in wanted {
                let encoder = aac(bitrate)?;
                let (config, priming) = encoder.config();
                let codec = encoder.codec();
                tracks.push(AudioTrack { rate: RATE, channels: CHANNELS as u16, config, priming, codec });
                lanes.push(Lane {
                    mixer: Mixer::new(sources.len()),
                    encoder,
                    silence: Silence::new(priming, codec),
                    only,
                    encoded: Vec::new(),
                });
            }
            trace_start("sound encoder open");
            Ok(())
        })();
        match opened {
            Ok(()) => {}
            // A missing codec library (Linux) is no reason to lose the video: say so and record without sound.
            Err(e @ Error::Unsupported(_)) => {
                let why = Error::platform("Recording sound", format!("{e}. The recording has no sound."));
                shared.warn_as(Topic::AudioEncoder, why.to_string());
                let _ = packets.send(Packet::AudioEnd);
                let _ = ready.send(Ok(()));
                return;
            }
            Err(e) => {
                let _ = ready.send(Err(e));
                return;
            }
        }
    }
    platform::prioritize_thread();
    let frame = tracks[0].codec.frame();
    let _ = packets.send(Packet::AudioStart(tracks));
    let _ = ready.send(Ok(()));

    let mut block = vec![0.0; frame * CHANNELS];
    let mut batches: Vec<Vec<Vec<u8>>> = vec![Vec::new(); lanes.len()]; // reused by every tick
    loop {
        thread::sleep(Duration::from_millis(10));
        let stopping = shared.stop.load(Relaxed);
        for (i, source) in sources.iter_mut().enumerate() {
            let microphone = source.microphone;
            let went_silent = source.read(shared, |media_time, samples| {
                for lane in lanes.iter_mut().filter(|l| l.only.is_none_or(|mic| mic == microphone)) {
                    lane.mixer.push(i, media_time, samples);
                }
            });
            if went_silent {
                for lane in lanes.iter_mut().filter(|l| l.only.is_none_or(|mic| mic == microphone)) {
                    lane.mixer.fade_out(i);
                }
            }
        }
        // At the end, one more packet covers the last incomplete one, after the last of the delayed sound.
        let margin = if stopping { shared.sound_delay + frame as i64 * SECOND / RATE as i64 } else { -AUDIO_LATENCY };
        let until = shared.clock(|t, now| t.duration(now)).unwrap_or(0) + margin;
        for lane in &mut lanes {
            while lane.mixer.pull(until, &mut block) {
                lane.silence.block(&block);
                if let Err(e) = lane.encoder.encode(&block, &mut lane.encoded) {
                    shared.warn_as(Topic::AudioEncoder, e.to_string());
                    let _ = packets.send(Packet::AudioEnd);
                    return;
                }
            }
            if stopping && let Err(e) = lane.encoder.finish(&mut lane.encoded) {
                shared.warn_as(Topic::AudioEncoder, e.to_string());
            }
        }
        // Interleaved, so that the writer sees the tracks advance together when it switches files.
        for (batch, lane) in batches.iter_mut().zip(&mut lanes) {
            batch.clear();
            batch.extend(lane.encoded.drain(..).map(|p| lane.silence.packet(p)));
        }
        for k in 0..batches.iter().map(Vec::len).max().unwrap_or(0) {
            for (track, batch) in batches.iter_mut().enumerate() {
                if let Some(packet) = batch.get_mut(k)
                    && packets.send(Packet::Audio(track, mem::take(packet))).is_err()
                {
                    return;
                }
            }
        }
        if stopping {
            let _ = packets.send(Packet::AudioEnd);
            return;
        }
    }
}

struct Source {
    open: OpenAudio,
    /// `None` while the device is gone.
    input: Option<Box<dyn AudioInput>>,
    microphone: bool,
    retry_at: i64,
    /// The last block was left out because the microphone was muted.
    muted: bool,
    /// The user has been told that the device is gone.
    lost: bool,
}

impl Source {
    fn new(input: Option<Box<dyn AudioInput>>, open: OpenAudio, microphone: bool) -> Self {
        Self { open, input, microphone, retry_at: 0, muted: false, lost: false }
    }

    /// Forwards new samples that fall into recorded time, and reopens the device after a failure.
    /// True if the microphone was muted since the last block that was forwarded.
    fn read(&mut self, shared: &Shared, mut push: impl FnMut(i64, &[f32])) -> bool {
        let now = platform::now();
        let topic = if self.microphone { Topic::Microphone } else { Topic::SystemAudio };
        if self.input.is_none() && now >= self.retry_at {
            self.input = (self.open)().ok();
            // Opening can take longer than a second, and the other source has to be read in between.
            self.retry_at = platform::now() + SECOND;
        }
        // Two seconds after it was opened again: a device that keeps failing would else hide newer warnings.
        if self.lost && self.input.is_some() && now >= self.retry_at + SECOND {
            self.lost = false;
            shared.unwarn(topic);
        }
        let Some(input) = &mut self.input else { return false };
        let (microphone, muted, mut went_silent) = (self.microphone, &mut self.muted, false);
        let result = input.read(&mut |host_time, samples| {
            if microphone {
                let peak = samples.iter().fold(0.0f32, |peak, s| peak.max(s.abs()));
                shared.level.fetch_max(peak.to_bits(), Relaxed); // non-negative floats order like their bits
            }
            // Muted sound never reaches the mixer, which mixes a moment later: judged there, the last words said
            // while muted would come along when the microphone is switched on again.
            let off = microphone
                && (shared.muted.load(Acquire) || host_time < shared.unmuted_at.load(Relaxed) + UNMUTE_GUARD);
            let was_off = mem::replace(muted, off);
            if off {
                went_silent |= !was_off;
                return;
            }
            // Shifted on the media timeline, so that a pause neither cuts nor doubles any of it.
            if let Some(media_time) = shared.clock(|t, _| t.media_time(host_time)).flatten() {
                let at = media_time + shared.sound_delay;
                if was_off { push(at, &fade_in(samples)) } else { push(at, samples) }
            }
        });
        if let Err(e) = result {
            shared.warn_as(topic, e.to_string());
            self.lost = true;
            self.input = None;
            self.retry_at = now + SECOND;
        }
        went_silent
    }
}

/// A video path whose driver may hang when it is released (`platform::let_go`), however the recording ends.
struct Bounded(Option<Box<dyn VideoPath>>);

impl Drop for Bounded {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            platform::let_go(path);
        }
    }
}

impl std::ops::Deref for Bounded {
    type Target = Box<dyn VideoPath>;
    fn deref(&self) -> &Self::Target {
        self.0.as_ref().expect("taken only by drop")
    }
}

impl std::ops::DerefMut for Bounded {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0.as_mut().expect("taken only by drop")
    }
}

fn record_video(
    shared: &Shared,
    open: &OpenVideo,
    camera: Option<Arc<dyn Camera>>,
    (quality, fps): (Quality, u32),
    (begin, pointer): (i64, Option<(PointerUse, Option<PathBuf>)>),
    packets: &SyncSender<Packet>,
    ready: SyncSender<Result<()>>,
) {
    platform::prioritize_thread();
    let _awake = platform::keep_awake();
    let mut video = VideoLoop {
        shared,
        camera,
        packets,
        quality,
        fps,
        start: 0,
        last_pts: -1,
        delivered: Cell::new(false),
        camera_seen: platform::now(),
        camera_lost: false,
        pointer: None,
        zoom: None,
    };
    let mut path = match open_and_wait(shared, open, OPEN_TIMEOUT) {
        Ok(path) => Bounded(Some(path)),
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    // During the countdown the newest picture has to be kept current.
    let mut looked = platform::now();
    while !(platform::now() >= begin && shared.devices_open.load(Relaxed)) && !shared.stop.load(Relaxed) {
        thread::sleep(Duration::from_millis(10));
        let _ = path.update(); // a failure shows again below
        if platform::now() - mem::replace(&mut looked, platform::now()) > SECOND / 5 {
            trace_start("picture thread held up until");
        }
    }
    if !shared.devices_open.load(Relaxed) {
        return; // the start failed for lack of audio: no file
    }
    drop(ready); // from here on the writer reports
    *lock(&shared.timeline) = Some(Timeline::start(platform::now(), platform::uptime()));
    trace_start("clock");
    if let Some((use_, file)) = pointer {
        video.zoom = use_.zoom.then(Zoom::default);
        video.pointer = Pointer::create(file.as_deref(), use_.source).inspect_err(|e| shared.warn(e)).ok();
        if video.pointer.is_some() {
            lock(&shared.created).extend(file);
        }
    }
    let mut failing_since = platform::now();
    // Why the recording ends by itself, if it does.
    let ended = loop {
        let Err(e) = video.run(path.as_mut()) else { break None };
        if shared.stop.load(Relaxed) {
            break None;
        }
        if matches!(e, Error::SourceClosed) {
            break Some("The recorded window or display was closed, so the recording stopped.".to_owned());
        }
        if matches!(e, Error::DesktopLost) {
            // Not opened again by itself: that could show a dialog, and sharing goes on only as long as the user can stop it.
            break Some("The connection to the desktop was lost, so the recording stopped.".to_owned());
        }
        // Typically a graphics driver reset. The clock keeps running: audio still records.
        shared.warn(&e);
        // A driver that fails again before its first picture gets no new minute.
        if video.delivered.take() {
            failing_since = platform::now();
        }
        drop(path);
        path = match open_and_wait(shared, open, failing_since + REOPEN_TIMEOUT - platform::now()) {
            Ok(path) => Bounded(Some(path)),
            Err(e) => {
                let why = format!("The video could not restart, so the recording stopped. {e}");
                break (!shared.stop.load(Relaxed)).then_some(why);
            }
        };
        video.start = shared.clock(|t, now| t.duration(now)).unwrap_or(0);
    };
    if let Some(why) = ended {
        shared.warn_as(Topic::End, why);
    }
    if let Some(Err(e)) = video.pointer.take().map(Pointer::finish) {
        shared.warn(&e);
    }
    shared.end();
    let _ = packets.send(Packet::VideoEnd);
}

/// Opens the video path and waits for its first picture.
fn open_and_wait(shared: &Shared, open: &OpenVideo, timeout: i64) -> Result<Box<dyn VideoPath>> {
    let deadline = platform::now() + timeout;
    // While starting, an error is final; after a driver reset, the device needs a moment.
    let starting = lock(&shared.timeline).is_none();
    let mut failure = Error::Unsupported("the screen capture did not start".into());
    while platform::now() < deadline && !shared.stop.load(Relaxed) {
        match open().inspect(|_| trace_start("screen open")).and_then(|path| first_picture(shared, path)) {
            Err(e) if !starting => {
                failure = e;
                thread::sleep(Duration::from_millis(500));
            }
            result => return result,
        }
    }
    Err(failure)
}

/// Opening may have shown a system dialog, so the time for the first picture only begins here.
fn first_picture(shared: &Shared, mut path: Box<dyn VideoPath>) -> Result<Box<dyn VideoPath>> {
    let deadline = platform::now() + OPEN_TIMEOUT;
    while platform::now() < deadline && !shared.stop.load(Relaxed) {
        if path.update()?.is_some() {
            *lock(&shared.backend) = path.name();
            trace_start("first picture");
            return Ok(path);
        }
        thread::sleep(Duration::from_millis(2));
    }
    Err(Error::Unsupported("the screen capture delivered no picture".into()))
}

struct VideoLoop<'a> {
    shared: &'a Shared,
    camera: Option<Arc<dyn Camera>>,
    packets: &'a SyncSender<Packet>,
    quality: Quality,
    fps: u32,
    /// Media time at which the current path begins.
    start: i64,
    last_pts: i64,
    /// The current path has encoded something.
    delivered: Cell<bool>,
    /// When the camera last had a picture, and whether its loss has been reported.
    camera_seen: i64,
    camera_lost: bool,
    /// Its log stops after a write error: the log must never cost the video.
    pointer: Option<Pointer>,
    zoom: Option<Zoom>,
}

impl VideoLoop<'_> {
    /// Records until stopped. The path has its first picture.
    fn run(&mut self, path: &mut dyn VideoPath) -> Result<()> {
        let (shared, step) = (self.shared, SECOND / self.fps as i64);
        let (w, h) = path.size();
        let _ = self.packets.send(Packet::VideoStart(VideoTrack { w, h, codec: path.codec() }, self.start));
        let started = self.start / 1_000_000;
        if let Some(Err(e)) = self.pointer.as_mut().map(|p| p.size(started, (w, h))) {
            shared.warn(&e);
        }
        if let Some(zoom) = &self.zoom {
            path.set_view(zoom.view()); // a reopened path starts with the whole picture
        }
        let (packets, delivered) = (self.packets, &self.delivered);
        let spent = Cell::new(0);
        let mut sink = |p: VideoPacket| {
            spent.set(spent.get() + p.data.len());
            delivered.set(true);
            packets.send(Packet::Video(p)).map_err(|_| Error::SourceClosed)
        };

        let mut renderer = CameraRenderer::new((w, h));
        let (mut layout_version, mut camera_version) = (0, 0);
        let mut layers = Vec::new();
        let mut scheduler = Scheduler::new(self.quality, (w, h), self.fps).viewed_at(path.display_scale());
        // The camera changes almost every frame; only screen changes hold back the sharp pass.
        let (mut changed, mut camera_changed) = (Some(Change::WHOLE), false);
        // Time that has to pass before the next look, if that is known.
        let mut rest = Some(0);
        let poll = Duration::from_nanos((step / POLLS) as u64);
        // What the last wait fell short of `poll`: a game beside the recorded region must not wake this at its own rate.
        let mut owed = Duration::ZERO;
        // Nothing but the screen can change the picture, so that a still one is looked at once per frame. The
        // camera and the pointer have no signal of their own.
        let screen_only = self.camera.is_none() && self.pointer.is_none();
        let (mut resumed, mut pauses) = (false, 0);
        // However it ends, what the encoder still holds is flushed afterwards.
        let ran = (|| -> Result<()> {
            while !shared.stop.load(Relaxed) {
                match rest.take() {
                    Some(ns) => thread::sleep(Duration::from_nanos(ns as u64)),
                    None if screen_only && changed.is_none() => {
                        thread::sleep(mem::take(&mut owed));
                        let begin = std::time::Instant::now();
                        path.wait(poll, Duration::from_nanos(step as u64));
                        owed = poll.saturating_sub(begin.elapsed());
                    }
                    None => thread::sleep(poll),
                }
                changed = merge(changed, path.update()?);
                path.collect(&mut sink)?;
                if let Some(text) = path.warning() {
                    shared.warn_as(Topic::Picture, text);
                }
                if let Some(camera) = &self.camera {
                    let (version, layout) = &*shared.layout.now();
                    let moved = *version != layout_version;
                    if moved {
                        layout_version = *version;
                        if let Err(e) = renderer.set_layout(layout) {
                            shared.warn(&e);
                        }
                    }
                    let picture = camera.latest();
                    if picture.is_some() {
                        self.camera_seen = platform::now();
                        if mem::take(&mut self.camera_lost) {
                            shared.unwarn(Topic::Camera);
                        }
                    } else if !self.camera_lost && platform::now() - self.camera_seen > CAMERA_SILENCE {
                        self.camera_lost = true;
                        shared.warn_as(Topic::Camera, "The camera stopped; the recording continues without it.");
                    }
                    // Without a picture the camera is gone, and its last one must not stay.
                    if picture.as_ref().is_none_or(|(version, _)| moved || *version != camera_version) {
                        let had_layer = !layers.is_empty();
                        layers.clear();
                        if let Some((version, frame)) = picture {
                            camera_version = version;
                            layers.extend(renderer.render(&frame.view()));
                        }
                        if moved || layers.is_empty() {
                            if had_layer || !layers.is_empty() {
                                changed = Some(Change::WHOLE);
                            }
                        } else {
                            camera_changed = true;
                        }
                    }
                }

                let Some((pts, seen)) = shared.clock(|t, now| Some((t.media_time(now)?, t.pauses()))).flatten() else {
                    changed = Some(Change::WHOLE); // show the present state right after a pause
                    continue;
                };
                // A pause can also begin and end while a frame is encoded.
                if mem::replace(&mut pauses, seen) != seen {
                    changed = Some(Change::WHOLE);
                    resumed = true;
                }
                rest = after_resume(&mut resumed, self.last_pts, pts, step);
                if rest.is_some() {
                    continue;
                }
                let t_ms = pts / 1_000_000;
                match self.pointer.as_mut().map(|p| p.sample(t_ms, (w, h))) {
                    Some(Err(e)) => shared.warn(&e),
                    Some(Ok(Some((x, y, buttons))))
                        if let Some(zoom) = &mut self.zoom
                            && let Some(view) =
                                zoom.update(t_ms, (x as f32 / w as f32, y as f32 / h as f32), buttons)
                            && path.set_view(view) =>
                    {
                        changed = Some(Change::WHOLE);
                    }
                    _ => {}
                }
                if pts <= self.last_pts {
                    continue;
                }
                if let Some(hint) = scheduler.tick(pts, changed, camera_changed) {
                    let begin = platform::now();
                    path.encode(&layers, pts, hint, &mut sink)?;
                    let busy = platform::now() - begin;
                    if self.last_pts < 0 {
                        trace_start("first frame encoded");
                    }
                    shared.dropped.fetch_add((busy / step) as u64, Relaxed);
                    rest = Some(scheduler.rest(pts) - busy).filter(|&left| left > 0);
                    scheduler.spent(spent.take());
                    // Once a second: a path that falls back mid-recording (DMA-BUF to memory) changes its name.
                    if shared.frames.fetch_add(1, Relaxed) % self.fps as u64 == 0 {
                        *lock(&shared.backend) = path.name();
                    }
                    self.last_pts = pts;
                    (changed, camera_changed) = (None, false);
                }
            }
            Ok(())
        })();
        let flushed = path.finish(&mut sink);
        ran.and(flushed)
    }
}

/// A pause adds no media time, so the wait after the last frame before it is still owed when it ends:
/// without it the next frame lands a poll later and the one after that late. The time left to wait, if any.
fn after_resume(resumed: &mut bool, last: i64, pts: i64, step: i64) -> Option<i64> {
    let left = if *resumed { last.saturating_add(step).saturating_sub(pts) } else { 0 };
    *resumed = left > 0;
    (left > 0).then_some(left)
}

/// Records the camera alone into a file of its own, on the screen recording's clock. The file starts with the
/// first camera picture after the clock has begun; its first frame shows at that media time.
///
/// Whatever ends the file, it is finished and the reason goes to `shared.warn`; the screen recording is never ended
/// from here. A camera that stops delivering keeps the file open and its last picture on show until pictures return.
// shortcut: an encoder failure ends the camera file for good (the screen file continues in a new one), a camera that
// returns in another size is fitted into the first, and the replay holds the screen only.
fn record_camera(
    shared: &Shared,
    camera: Arc<dyn Camera>,
    path: &Path,
    quality_fps: (Quality, u32),
    open_encoder: &dyn Fn((u32, u32)) -> Result<Box<dyn Nv12Encoder>>,
    free_space: &dyn Fn(&Path) -> Option<u64>,
) {
    if let Err(e) = write_camera(shared, camera, path, quality_fps, open_encoder, free_space) {
        shared.warn(&Error::platform("The camera file", e));
    }
}

/// The camera as its own file sees it: black while the layout is hidden, so that hiding the camera removes it from
/// this file as it does from the screen. The picture number carries the state, so that a change shows at once.
struct Blackout {
    camera: Arc<dyn Camera>,
    hidden: AtomicBool,
    black: Arc<CameraFrame>,
    /// When the newest picture handed out was taken.
    taken: AtomicI64,
}

impl Camera for Blackout {
    fn latest(&self) -> Option<(u64, Arc<CameraFrame>)> {
        let (version, picture) = self.camera.latest()?;
        let hidden = self.hidden.load(Relaxed);
        self.taken.store(picture.at, Relaxed);
        Some((version << 1 | hidden as u64, if hidden { self.black.clone() } else { picture }))
    }
}

fn write_camera(
    shared: &Shared,
    camera: Arc<dyn Camera>,
    path: &Path,
    (quality, fps): (Quality, u32),
    open_encoder: &dyn Fn((u32, u32)) -> Result<Box<dyn Nv12Encoder>>,
    free_space: &dyn Fn(&Path) -> Option<u64>,
) -> Result<()> {
    let deadline = platform::now() + OPEN_TIMEOUT;
    let (w, h) = loop {
        if shared.stop.load(Relaxed) {
            return Ok(());
        }
        if let Some((_, f)) = camera.latest() {
            break ((f.w & !1).max(2), (f.h & !1).max(2));
        }
        if platform::now() > deadline {
            return Err(Error::DeviceLost("camera"));
        }
        thread::sleep(Duration::from_millis(20));
    };
    let encoder = open_encoder((w, h))?;
    *lock(&shared.camera_backend) = encoder.name();
    let black = Arc::new(CameraFrame {
        at: 0,
        format: PixelFormat::Bgra,
        color: Default::default(),
        w,
        h,
        stride: w as usize * 4,
        data: vec![0; w as usize * h as usize * 4],
    });
    let camera = Arc::new(Blackout { camera, hidden: AtomicBool::new(false), black, taken: AtomicI64::new(0) });
    let mut video = SoftwarePath::new(CameraFeed::new(camera.clone(), (w, h)), encoder, w, h);
    let track = VideoTrack { w, h, codec: video.codec() };
    let mut mp4 = None;
    let spent = Cell::new(0);
    let mut sink = |p: VideoPacket| {
        spent.set(spent.get() + p.data.len());
        let file = match &mut mp4 {
            Some(file) => file,
            None => {
                let file = Mp4Writer::create(path, track, Vec::new())?;
                lock(&shared.created).push(path.to_owned());
                mp4.insert(file)
            }
        };
        file.video(&p)
    };
    let step = SECOND / fps as i64;
    let mut scheduler = Scheduler::camera_file(quality, (w, h), fps);
    let (mut changed, mut last, mut wait) = (None, i64::MIN, 0);
    let mut resumed = false;
    // How old the picture on show was when it was taken up: the file is written that far behind the clock, so
    // that its frames are stamped when they were taken, not when they arrived.
    let mut lag = 0;
    let (mut check_space_at, mut picture_at, mut silent) = (0, platform::now(), false);
    let mut run = || -> Result<()> {
        while !shared.stop.load(Relaxed) {
            thread::sleep(Duration::from_nanos(wait as u64));
            wait = step / POLLS;
            let now = platform::now();
            if !has_room(path, &mut check_space_at, now, free_space) {
                shared.warn(&Error::platform(
                    "The camera file",
                    "the disk is nearly full, so it ends here; the screen recording goes on",
                ));
                break;
            }
            let hidden = !shared.layout.now().1.visible;
            camera.hidden.store(hidden, Relaxed);
            let picture = video.update()?;
            video.collect(&mut sink)?;
            if picture.is_some() {
                if silent {
                    shared.unwarn(Topic::Camera);
                }
                (picture_at, silent) = (now, false);
                lag = (platform::now() - camera.taken.load(Relaxed)).max(0);
            } else if !silent && now - picture_at > CAMERA_SILENCE {
                silent = true; // once per interruption
                let why = "no pictures arrive (unplugged or used by another application); the file continues when they return";
                shared.warn_as(Topic::Camera, Error::platform("The camera", why).to_string());
            }
            changed = merge(changed, picture);
            // As late as the sound, which it has to line up with. A picture taken before the clock began starts the file.
            let pts = shared.clock(|t, now| t.media_time(now)).flatten();
            let Some(pts) = pts.map(|t| (t - lag + shared.sound_delay).max(0)) else {
                resumed = true;
                continue;
            };
            if let Some(left) = after_resume(&mut resumed, last, pts, step) {
                wait = left;
                continue;
            }
            // Nothing before the first picture: the file starts with it.
            if pts <= last || (last == i64::MIN && changed.is_none()) {
                continue;
            }
            // Hidden since the picture was taken: it is not written; the next round takes a black one.
            if !hidden && !shared.layout.now().1.visible {
                continue;
            }
            if let Some(hint) = scheduler.tick(pts, changed, false) {
                let begin = platform::now();
                video.encode(&[], pts, hint, &mut sink)?;
                wait = wait.max(scheduler.rest(pts) - (platform::now() - begin));
                scheduler.spent(spent.take());
                (changed, last) = (None, pts);
            }
        }
        video.finish(&mut sink)
    };
    let result = run();
    let duration = shared.clock(|t, now| t.duration(now)).unwrap_or(0) + shared.sound_delay;
    let ended = match mp4 {
        Some(file) => result.and(file.finish(duration).inspect_err(|e| shared.incomplete(e))),
        None => result,
    };
    // After the file is complete: a driver that hangs here must not keep that, nor the reason, from being told.
    platform::let_go(video);
    ended
}

/// Why the writer gave up.
fn write_failure(e: &Error) -> String {
    match e {
        Error::Io(e) if e.kind() == std::io::ErrorKind::StorageFull => {
            "The disk is full, so the recording stopped.".into()
        }
        e => format!("The recording stopped because the file could not be written: {e}"),
    }
}

/// Keeps enough room to write the index and to leave the system usable.
const MIN_FREE_SPACE: u64 = 200 << 20;

/// How long a camera may deliver no new picture before it counts as interrupted. A camera that works delivers
/// at least a few a second even in the dark, and `Latest` hides a picture after 2 s, so 3 s means a real gap.
const CAMERA_SILENCE: i64 = 3 * SECOND;

/// Whether the volume of `path` has room to go on. It looks at most every 5 s: `next` is the time of the next look.
fn has_room(path: &Path, next: &mut i64, now: i64, free_space: &dyn Fn(&Path) -> Option<u64>) -> bool {
    if now < *next {
        return true;
    }
    *next = now + 5 * SECOND;
    free_space(path).is_none_or(|free| free >= MIN_FREE_SPACE)
}

/// How long stopping waits for the camera file to finish. Its encoder may hang in a driver; the screen file must not wait
/// for it. A camera file left behind is finished by its thread later or, if the application ends first, stays without an
/// index.
const CAMERA_END: Duration = Duration::from_secs(10);

/// Joins `thread` if it ends within `limit`; otherwise leaves it running and returns None.
fn join_within<T>(thread: JoinHandle<T>, limit: Duration) -> Option<thread::Result<T>> {
    let begin = std::time::Instant::now();
    while !thread.is_finished() {
        if begin.elapsed() > limit {
            return None;
        }
        thread::sleep(Duration::from_millis(10));
    }
    Some(thread.join())
}

/// One output file.
struct Part {
    mp4: Mp4Writer,
    track: VideoTrack,
    /// Media time at which it begins.
    start: i64,
    /// No picture has arrived yet.
    empty: bool,
}

struct Writer<'a> {
    shared: &'a Shared,
    output: &'a Path,
    /// Reports whether the first file could be created.
    ready: Option<SyncSender<Result<()>>>,
    files: Vec<PathBuf>,
    part: Option<Part>,
    /// The previous part, until the audio that belongs to it has arrived: audio runs later than video.
    closing: Option<Part>,
    audio: Vec<AudioTrack>,
    audio_packets: Vec<i64>,
    audio_running: bool,
    video_running: bool,
    check_space_at: i64,
}

impl<'a> Writer<'a> {
    fn new(shared: &'a Shared, output: &'a Path, has_audio: bool, ready: SyncSender<Result<()>>) -> Self {
        Self {
            shared,
            output,
            ready: Some(ready),
            files: Vec::new(),
            part: None,
            closing: None,
            audio: Vec::new(),
            audio_packets: Vec::new(),
            audio_running: has_audio,
            video_running: true,
            check_space_at: 0,
        }
    }

    /// Writes until both streams ended. Whatever happens, the files are completed.
    fn run(mut self, queue: &Receiver<Packet>) -> Vec<PathBuf> {
        let mut stopped_at = None;
        while self.audio_running || self.video_running {
            let now = platform::now();
            if self.shared.stop.load(Relaxed) && now - *stopped_at.get_or_insert(now) > END_TIMEOUT {
                self.shared.warn(&Error::platform("Stopping", "a device did not respond"));
                break;
            }
            let written = match queue.recv_timeout(Duration::from_millis(200)) {
                Ok(packet) => self.check_space(now).and_then(|()| self.write(packet)),
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            };
            if let Err(e) = written {
                if let Some(ready) = self.ready.take() {
                    let _ = ready.send(Err(e));
                    return self.files;
                }
                self.shared.warn_as(Topic::End, write_failure(&e));
                break;
            }
        }
        self.shared.end();
        self.drop_empty();
        let _ = self.close_previous(); // reports its own failure
        let end = self.end();
        if let Some(part) = self.part.take()
            && let Err(e) = part.mp4.finish(end - part.start)
        {
            self.shared.incomplete(&e);
        }
        self.files
    }

    /// The end of the file: the last picture stays while the delayed sound ends.
    fn end(&self) -> i64 {
        self.shared.clock(|t, now| t.duration(now)).unwrap_or(0) + self.shared.sound_delay
    }

    fn write(&mut self, packet: Packet) -> Result<()> {
        match packet {
            Packet::AudioStart(tracks) => {
                self.audio_packets = vec![0; tracks.len()];
                if let Some(mut ring) = self.shared.replay.as_ref().map(lock) {
                    ring.set_audio(tracks.clone());
                }
                self.audio = tracks;
            }
            Packet::AudioEnd => {
                self.audio_running = false;
                self.close_previous()?;
            }
            Packet::VideoEnd => self.video_running = false,
            Packet::VideoStart(track, start) => self.begin(track, start)?,
            Packet::Video(mut packet) => {
                let part = self.part.as_mut().expect("VideoStart comes first");
                let (track, start) = (part.track, packet.pts);
                packet.pts -= part.start;
                match part.mp4.video(&packet) {
                    Err(Error::StreamChanged) => {
                        self.begin(track, start)?;
                        return self.write(Packet::Video(VideoPacket { pts: start, ..packet }));
                    }
                    written => written?,
                }
                part.empty = false;
                if let Some(mut ring) = self.shared.replay.as_ref().map(lock) {
                    ring.video(start, packet.key);
                    ring.flushed(&mut part.mp4);
                }
            }
            Packet::Audio(index, data) => {
                let track = &self.audio[index]; // AudioStart comes first
                let time = (self.audio_packets[index] * track.codec.frame() as i64 - track.priming as i64) * SECOND
                    / track.rate as i64;
                self.audio_packets[index] += 1;
                if self.part.as_ref().is_some_and(|p| time >= p.start) {
                    self.close_previous()?;
                }
                // Before the first video there is no file yet; that audio precedes the recording. Nor does sound belong
                // to a file that begins after it: it was played while the video had failed.
                let current = self.part.as_mut().filter(|p| p.start == 0 || time >= p.start);
                let late = self.closing.is_some();
                if let Some(part) = self.closing.as_mut().or(current) {
                    part.mp4.audio(index, &data)?;
                    // The replay holds the current stream only, not the tail of the previous file.
                    if let (false, Some(mut ring)) = (late, self.shared.replay.as_ref().map(lock)) {
                        ring.audio(index, time);
                        ring.flushed(&mut part.mp4);
                    }
                }
            }
        }
        Ok(())
    }

    /// Goes on in a new file from the media time `start`.
    fn begin(&mut self, track: VideoTrack, start: i64) -> Result<()> {
        if self.part.is_some() && !self.drop_empty() {
            self.close_previous()?;
            self.closing = self.part.take();
        }
        let audio = (self.audio.iter())
            .map(|a| AudioTrack {
                config: a.config.clone(),
                // The encoder delay exists only at the start of the stream.
                priming: if start == 0 { a.priming } else { 0 },
                ..*a
            })
            .collect();
        let path = part_path(self.output, self.files.len());
        let part = self.part.insert(Part { mp4: Mp4Writer::create(&path, track, audio)?, track, start, empty: true });
        if let Some(mut ring) = self.shared.replay.as_ref().map(lock) {
            ring.begin(track, &mut part.mp4);
        }
        lock(&self.shared.created).push(path.clone());
        self.files.push(path);
        if let Some(ready) = self.ready.take() {
            let _ = ready.send(Ok(()));
        }
        if self.audio_running { Ok(()) } else { self.close_previous() }
    }

    /// Removes the current file if the driver failed before its first picture; the previous one then goes on.
    fn drop_empty(&mut self) -> bool {
        let empty = self.part.take_if(|p| p.empty).is_some(); // closes the file
        if empty
            && let Some(path) = self.files.pop()
            && fs::remove_file(&path).is_ok()
        {
            lock(&self.shared.created).retain(|p| *p != path);
        }
        empty
    }

    /// Completes the previous file; it lasts until the current one begins.
    fn close_previous(&mut self) -> Result<()> {
        let Some(closing) = self.closing.take() else { return Ok(()) };
        let end = self.part.as_ref().map_or_else(|| self.end(), |p| p.start);
        closing.mp4.finish(end - closing.start).inspect_err(|e| self.shared.incomplete(e))
    }

    fn check_space(&mut self, now: i64) -> Result<()> {
        if has_room(self.output, &mut self.check_space_at, now, &platform::free_space) {
            Ok(())
        } else {
            Err(std::io::Error::from(std::io::ErrorKind::StorageFull).into())
        }
    }
}

/// `name.mp4`, `name (2).mp4`, ...
fn part_path(output: &Path, index: usize) -> PathBuf {
    if index == 0 {
        return output.to_owned();
    }
    let stem = output.file_stem().unwrap_or_default().to_string_lossy();
    output.with_file_name(format!("{stem} ({}).mp4", index + 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        frame::{Layer, Nv12, PixelFormat},
        video::{CameraFrame, FrameHint, Latest, PacketSink},
    };

    struct Ready;

    impl VideoPath for Ready {
        fn update(&mut self) -> Result<Option<Change>> {
            Ok(Some(Change::WHOLE))
        }
        fn encode(&mut self, _: &[Layer], _: i64, _: FrameHint, _: PacketSink) -> Result<()> {
            unreachable!()
        }
        fn finish(&mut self, _: PacketSink) -> Result<()> {
            unreachable!()
        }
        fn size(&self) -> (u32, u32) {
            unreachable!()
        }
        fn name(&self) -> String {
            "ready".into()
        }
    }

    #[test]
    fn waking_from_sleep_stays_paused_and_says_so_until_resumed() {
        let shared = Arc::new(Shared::default());
        // The last look at the clock was ten seconds ago.
        *lock(&shared.timeline) = Some(Timeline::start(platform::now(), platform::uptime() - 10 * SECOND));
        let recorder = Recorder { shared, writer: None, camera: None, extras: Vec::new() };
        let status = recorder.status();
        assert!(status.paused);
        assert_eq!(status.warning.as_deref(), Some("Paused after the computer slept. Press Resume to continue."));
        recorder.resume();
        let status = recorder.status();
        assert!(!status.paused && status.warning.is_none(), "{status:?}");
    }

    /// Records its one picture, then the driver is gone for good.
    struct Dies(bool);

    impl VideoPath for Dies {
        fn update(&mut self) -> Result<Option<Change>> {
            Ok(Some(Change::WHOLE))
        }
        fn encode(&mut self, _: &[Layer], pts: i64, _: FrameHint, sink: PacketSink) -> Result<()> {
            if mem::replace(&mut self.0, true) {
                return Err(Error::platform("The graphics driver", "reset"));
            }
            sink(VideoPacket { pts, key: true, data: key_frame() })
        }
        fn finish(&mut self, _: PacketSink) -> Result<()> {
            Ok(())
        }
        fn size(&self) -> (u32, u32) {
            (64, 64)
        }
        fn name(&self) -> String {
            "dies".into()
        }
    }

    #[test]
    fn a_video_that_cannot_restart_ends_the_recording_and_says_why() {
        let opened = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!("opr-gone-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let recorder = Recorder::start(Config {
            output: dir.join("out.mp4"),
            fps: 30,
            quality: Quality::Automatic,
            audio_bitrate: None,
            countdown: Duration::ZERO,
            video: Box::new(move || match opened.fetch_add(1, Relaxed) {
                0 => Ok(Box::new(Dies(false))),
                _ => Err(Error::platform("The graphics driver", "gone")),
            }),
            camera: None,
            layout: LiveLayout::default(),
            microphone: None,
            system_audio: None,
            aac: Box::new(|_| unreachable!()),
            separate_audio: false,
            replay: Duration::ZERO,
            pointer: None,
            camera_file: false,
            cancel: Arc::default(),
        })
        .unwrap();
        until(|| recorder.status().finished);
        let recording = recorder.stop().unwrap();
        let why = recording.warning.unwrap_or_default();
        assert!(why.contains("could not restart") && why.contains("gone") && why.contains("is saved"), "{why}");
        assert_eq!(recording.files.len(), 1);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_failed_final_write_still_returns_every_file_and_the_earlier_warning() {
        let dir = std::env::temp_dir().join(format!("opr-final-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let (output, camera) = (dir.join("out.mp4"), dir.join("out.camera.mp4"));
        fs::write(&camera, b"x").unwrap();
        let shared = Arc::new(Shared::default());
        lock(&shared.created).push(camera.clone()); // as the camera thread would have
        shared.warn_as(Topic::Microphone, "The microphone was lost.");
        let writer = {
            let (shared, output) = (shared.clone(), output.clone());
            thread::spawn(move || {
                let (ready, _opened) = sync_channel(1);
                let mut writer = Writer::new(&shared, &output, false, ready);
                let track = VideoTrack { w: 64, h: 64, codec: Default::default() };
                writer.write(Packet::VideoStart(track, 0)).unwrap();
                writer.write(Packet::Video(VideoPacket { pts: 0, key: true, data: key_frame() })).unwrap();
                writer.part.as_mut().unwrap().mp4.lose_disk();
                let (packets, queue) = sync_channel(1);
                packets.send(Packet::VideoEnd).unwrap();
                writer.run(&queue)
            })
        };
        let recorder = Recorder { shared, writer: Some(writer), camera: None, extras: vec![camera.clone()] };
        let recording = recorder.stop().unwrap();
        assert_eq!((recording.files, recording.aux), (vec![output], vec![camera]));
        let why = recording.warning.unwrap_or_default();
        assert!(why.contains("microphone was lost") && why.contains("the disk is gone"), "{why}");
        assert!(recording.unfinished);
        let _ = fs::remove_dir_all(dir);
    }

    struct Plugged;

    impl AudioInput for Plugged {
        fn read(&mut self, _: &mut dyn FnMut(i64, &[f32])) -> Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_device_that_comes_back_takes_its_warning_with_it() {
        for microphone in [true, false] {
            let shared = Shared::default();
            let open: OpenAudio = Box::new(|| Ok(Box::new(Plugged)));
            let mut source = Source::new(Some(Box::new(Unplugged)), open, microphone);
            source.read(&shared, |_, _| {});
            assert!(shared.warning().is_some_and(|w| w.contains("unplugged")));
            source.retry_at = 0; // the second has passed
            source.read(&shared, |_, _| {});
            assert!(shared.warning().is_some(), "it may be gone again at once");
            source.retry_at = 0; // it has worked for a while
            source.read(&shared, |_, _| {});
            assert_eq!(shared.warning(), None, "microphone: {microphone}");
        }
    }

    struct Unplugged;

    impl AudioInput for Unplugged {
        fn read(&mut self, _: &mut dyn FnMut(i64, &[f32])) -> Result<()> {
            Err(Error::platform("Sound", "unplugged"))
        }
    }

    struct BrokenEncoder;

    impl AacEncoder for BrokenEncoder {
        fn config(&self) -> (Vec<u8>, u32) {
            (Vec::new(), 0)
        }
        fn encode(&mut self, _: &[f32], _: &mut Vec<Vec<u8>>) -> Result<()> {
            Err(Error::platform("The audio encoder", "failed"))
        }
        fn finish(&mut self, _: &mut Vec<Vec<u8>>) -> Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_later_warning_does_not_replace_a_failed_audio_encoder() {
        let shared = Shared::default();
        *lock(&shared.timeline) = Some(Timeline::start(platform::now() - SECOND, platform::uptime() - SECOND));
        let (packets, _queue) = sync_channel(100);
        let (ready, _opened) = sync_channel(1);
        let microphone: OpenAudio = Box::new(|| Ok(Box::new(Plugged)));
        let aac: OpenAac = Box::new(|_| Ok(Box::new(BrokenEncoder)));
        let system: OpenAudio = Box::new(|| Err(Error::platform("System sound", "no output device")));
        record_audio(&shared, Some(microphone), Some(system), aac, (false, 128_000), &packets, ready);
        shared.warn(&Error::platform("The pointer log", "disk full"));
        let all: String = lock(&shared.warnings).iter().map(|w| w.1.as_str()).collect();
        for part in ["no output device", "audio encoder", "pointer log"] {
            assert!(all.contains(part), "{part} is missing: {all}");
        }
    }

    #[test]
    fn a_full_disk_is_named_as_the_reason() {
        let full = Error::from(std::io::Error::from(std::io::ErrorKind::StorageFull));
        assert_eq!(write_failure(&full), "The disk is full, so the recording stopped.");
        assert!(write_failure(&Error::DeviceLost("disk")).contains("could not be written"));
    }

    /// On Wayland `open` shows the system's dialog and returns when the user has answered it.
    #[test]
    fn choosing_a_screen_may_take_longer_than_the_first_picture() {
        let timeout = SECOND / 50;
        let open: OpenVideo = Box::new(move || {
            thread::sleep(Duration::from_nanos(2 * timeout as u64));
            Ok(Box::new(Ready))
        });
        assert!(open_and_wait(&Shared::default(), &open, timeout).is_ok());
    }

    const H264: &[u8] = include_bytes!("../tests/data/video.h264");

    /// The fixture's first picture with its parameter sets, valid for any camera size.
    fn key_frame() -> Vec<u8> {
        let starts = (0..H264.len() - 4).filter(|&i| H264[i..i + 3] == [0, 0, 1]);
        let slice = starts.filter(|&i| matches!(H264[i + 3] & 31, 1 | 5)).nth(1).unwrap();
        H264[..slice].to_vec()
    }

    struct Webcam(Latest);

    impl Camera for Webcam {
        fn latest(&self) -> Option<(u64, Arc<CameraFrame>)> {
            self.0.get()
        }
    }

    fn picture() -> Arc<CameraFrame> {
        Arc::new(CameraFrame {
            at: platform::now(),
            format: PixelFormat::Bgra,
            color: Default::default(),
            w: 16,
            h: 16,
            stride: 64,
            data: vec![200; 16 * 64],
        })
    }

    /// Writes the fixture's picture for every frame, and fails at frame `fail_at`.
    struct Fixture {
        fail_at: usize,
        times: Arc<Mutex<Vec<i64>>>,
        /// The first luma byte of every frame, parallel to `times`: the camera pictures are one flat grey.
        lumas: Arc<Mutex<Vec<u8>>>,
    }

    impl Nv12Encoder for Fixture {
        fn encode(&mut self, picture: &Nv12, pts: i64, _: FrameHint, sink: PacketSink) -> Result<()> {
            let mut times = lock(&self.times);
            if times.len() == self.fail_at {
                return Err(Error::platform("The encoder", "broke"));
            }
            times.push(pts);
            lock(&self.lumas).push(picture.data[0]);
            sink(VideoPacket { pts, key: true, data: key_frame() })
        }

        fn finish(&mut self, _: PacketSink) -> Result<()> {
            Ok(())
        }

        fn name(&self) -> String {
            "fixture".into()
        }
    }

    /// A camera file being written on a running clock: the shared state, the media time of every frame, the thread.
    struct Run {
        shared: Arc<Shared>,
        camera: Arc<Webcam>,
        times: Arc<Mutex<Vec<i64>>>,
        lumas: Arc<Mutex<Vec<u8>>>,
        thread: JoinHandle<()>,
        path: PathBuf,
    }

    fn run(name: &str, fail_at: usize, free: impl Fn(&Path) -> Option<u64> + Send + 'static) -> Run {
        run_delayed(name, 0, fail_at, free)
    }

    fn run_delayed(
        name: &str,
        sound_delay: i64,
        fail_at: usize,
        free: impl Fn(&Path) -> Option<u64> + Send + 'static,
    ) -> Run {
        let dir = std::env::temp_dir().join(format!("opr-camera-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("out.camera.mp4");
        let shared = Arc::new(Shared { sound_delay, ..Default::default() });
        *lock(&shared.timeline) = Some(Timeline::start(platform::now(), platform::uptime()));
        let camera = Arc::new(Webcam(Latest::default()));
        camera.0.publish(picture());
        let times = Arc::new(Mutex::new(Vec::new()));
        let lumas = Arc::new(Mutex::new(Vec::new()));
        let thread = {
            let (shared, camera, times, lumas, path) =
                (shared.clone(), camera.clone(), times.clone(), lumas.clone(), path.clone());
            let open = move |_| {
                Ok(Box::new(Fixture { fail_at, times: times.clone(), lumas: lumas.clone() }) as Box<dyn Nv12Encoder>)
            };
            thread::spawn(move || record_camera(&shared, camera, &path, (Quality::Automatic, 30), &open, &free))
        };
        // On a busy computer the thread itself may need a second to begin: the camera's first picture says that it has.
        until(|| !lock(&times).is_empty());
        Run { shared, camera, times, lumas, thread, path }
    }

    fn until(done: impl Fn() -> bool) {
        let begin = std::time::Instant::now();
        while !done() && begin.elapsed() < Duration::from_secs(30) {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(done(), "timed out");
    }

    /// Takes the newest warning, so that the next look sees only newer ones.
    fn warning(shared: &Shared) -> Option<String> {
        lock(&shared.warnings).pop().map(|w| w.1)
    }

    #[test]
    fn a_hung_thread_is_left_behind_after_the_limit() {
        let (_keep, hang) = std::sync::mpsc::channel::<()>();
        let hung = thread::spawn(move || {
            let _ = hang.recv();
        });
        let begin = std::time::Instant::now();
        assert!(join_within(hung, Duration::from_millis(200)).is_none());
        assert!(begin.elapsed() < Duration::from_secs(2));
        assert_eq!(join_within(thread::spawn(|| 7), Duration::from_secs(5)).unwrap().unwrap(), 7);
    }

    /// A webcam's picture arrives well after it was taken; the file says when it was taken.
    #[test]
    fn the_camera_file_carries_capture_times() {
        const LATE: i64 = 150_000_000;
        let run = run("capture-times", usize::MAX, |_| None);
        let mut taken = Vec::new();
        for _ in 0..8 {
            thread::sleep(Duration::from_millis(100));
            let at = platform::now() - LATE;
            let mut late = picture();
            Arc::get_mut(&mut late).unwrap().at = at;
            taken.extend(lock(&run.shared.timeline).as_ref().unwrap().media_time(at));
            run.camera.0.publish(late);
        }
        thread::sleep(Duration::from_millis(100));
        run.shared.stop.store(true, Relaxed);
        run.thread.join().unwrap();
        let times = lock(&run.times).clone();
        // Frames before the first of these show the picture the camera had when the clock began.
        let later: Vec<i64> = times.into_iter().filter(|&t| t > taken[0] - 20_000_000).collect();
        assert!(later.len() >= 6, "{later:?}");
        for t in later {
            let at_a_picture = taken.iter().any(|&c| (t - c).abs() < 20_000_000);
            // Where a sleep of 100 ms takes 200, the picture that stands so long is written once more, sharper.
            let stood = taken.iter().filter(|&&c| c <= t).max().is_some_and(|c| t - c > LATE);
            assert!(at_a_picture || stood, "{t} is none of {taken:?}");
        }
        let _ = fs::remove_dir_all(run.path.parent().unwrap());
    }

    #[test]
    fn a_full_disk_ends_the_camera_file_complete_and_leaves_the_recording_running() {
        let low = Arc::new(AtomicBool::new(false));
        let free = {
            let low = low.clone();
            move |_: &Path| Some(if low.load(Relaxed) { MIN_FREE_SPACE - 1 } else { u64::MAX })
        };
        let run = run("full", usize::MAX, free);
        until(|| lock(&run.times).len() >= 3);
        low.store(true, Relaxed);
        run.thread.join().unwrap(); // ends by itself at the next look, at most 5 s later
        assert!(!run.shared.stop.load(Relaxed), "the recording goes on");
        assert!(warning(&run.shared).unwrap().contains("disk"));
        assert!(!crate::mp4::recover(&run.path).unwrap(), "the file is complete");
    }

    #[test]
    fn a_camera_that_stops_keeps_its_file_open_warns_once_and_continues_when_pictures_return() {
        let run = run("gap", usize::MAX, |_| Some(u64::MAX));
        until(|| lock(&run.times).len() >= 3);
        run.camera.0.clear();
        until(|| run.shared.warning().is_some());
        assert!(warning(&run.shared).unwrap().contains("camera"));
        thread::sleep(Duration::from_millis(1200));
        assert!(warning(&run.shared).is_none(), "one warning per interruption");
        assert!(!run.thread.is_finished(), "the file stays open");
        run.camera.0.publish(picture());
        let back = run.shared.clock(|t, now| t.media_time(now)).flatten().unwrap();
        until(|| lock(&run.times).last().is_some_and(|&t| t > back));
        run.shared.end();
        run.thread.join().unwrap();
        assert!(lock(&run.times).windows(2).all(|w| w[0] < w[1]), "time never runs backwards");
        assert!(warning(&run.shared).is_none());
        assert!(!crate::mp4::recover(&run.path).unwrap(), "the file is complete");
    }

    #[test]
    fn the_camera_files_encoder_is_named_for_the_status() {
        let run = run("name", usize::MAX, |_| Some(u64::MAX));
        until(|| !lock(&run.shared.camera_backend).is_empty());
        assert_eq!(*lock(&run.shared.camera_backend), "fixture");
        run.shared.end();
        run.thread.join().unwrap();
    }

    #[test]
    fn an_encoder_error_still_finishes_the_camera_file_and_is_reported() {
        let run = run("encoder", 3, |_| Some(u64::MAX));
        run.thread.join().unwrap();
        assert!(!run.shared.stop.load(Relaxed), "the recording goes on");
        assert!(warning(&run.shared).unwrap().contains("broke"));
        assert_eq!(lock(&run.times).len(), 3);
        assert!(!crate::mp4::recover(&run.path).unwrap(), "the file is complete");
    }
    #[test]
    fn a_hidden_camera_is_black_in_its_file_which_keeps_its_length_and_cadence() {
        let run = run("hidden", usize::MAX, |_| Some(u64::MAX));
        let media = || run.shared.clock(|t, now| t.media_time(now)).flatten().unwrap();
        let set = |visible: bool| {
            run.shared.layout.set(CameraLayout { visible, ..CameraLayout::default() });
        };
        // A webcam delivers a new picture every 33 ms; a still one would be repeated only once a second. However late this
        // computer wakes its threads, it goes on until the file has some pictures from after `from`.
        let deliver = |from: i64| {
            let begin = std::time::Instant::now();
            while lock(&run.times).iter().filter(|&&t| t > from + SECOND / 10).count() < 8 {
                assert!(begin.elapsed() < Duration::from_secs(30), "no pictures after {from}: {:?}", lock(&run.times));
                run.camera.0.publish(picture());
                thread::sleep(Duration::from_millis(33));
            }
        };
        deliver(0);
        set(false);
        let hidden_at = media();
        deliver(hidden_at);
        // Taken before the order to show, and followed by a fresh picture: the file stamps a picture with the time it was taken.
        let shown_at = media();
        run.camera.0.publish(picture());
        set(true);
        deliver(shown_at);
        run.shared.end();
        run.thread.join().unwrap();
        let (times, lumas) = (lock(&run.times).clone(), lock(&run.lumas).clone());
        let frames: Vec<(i64, u8)> = times.iter().copied().zip(lumas.iter().copied()).collect();
        let hidden: Vec<_> = frames.iter().filter(|(t, _)| *t > hidden_at && *t <= shown_at).collect();
        assert!(hidden.iter().all(|(_, y)| *y < 20), "no camera pixel after hiding: {lumas:?}");
        assert!(frames.iter().any(|(t, y)| *t > shown_at + SECOND / 10 && *y > 100), "pictures resume when shown");
        assert!(times.windows(2).all(|w| w[0] < w[1]), "time never runs backwards: {times:?}");
        // The typical step, not the slowest: a busy computer is late now and then, a file that only repeats its picture always.
        let mut steps: Vec<i64> = hidden.windows(2).map(|w| w[1].0 - w[0].0).collect();
        steps.sort_unstable();
        assert!(steps[steps.len() / 2] < SECOND / 4, "the file keeps its frame rate while hidden: {steps:?}");
    }

    #[test]
    fn sound_delay_splits_the_lateness_of_face_and_screen() {
        const MS: i64 = SECOND / 1000;
        let at = |screen: i64, camera: Option<i64>| sound_delay(screen * MS, camera.map(|c| c * MS)) / MS;
        assert_eq!(at(20, None), 20);
        assert_eq!(at(20, Some(100)), 91); // (125 * (100 + 16.7) + 45 * 20) / 170
        assert_eq!(at(0, Some(100)), 85);
        // Never more than 100 ms beyond the screen.
        assert_eq!(at(20, Some(250)), 120);
        assert_eq!(at(0, Some(500)), 100);
        // Pictures stamped on arrival, or a delay no camera has: as without a camera.
        assert_eq!(at(20, Some(0)), 20);
        assert_eq!(at(20, Some(4)), 20);
        assert_eq!(at(20, Some(501)), 20);
    }

    /// Records every picture it is asked for.
    struct Still;

    impl VideoPath for Still {
        fn update(&mut self) -> Result<Option<Change>> {
            Ok(Some(Change::WHOLE))
        }
        fn encode(&mut self, _: &[Layer], pts: i64, _: FrameHint, sink: PacketSink) -> Result<()> {
            sink(VideoPacket { pts, key: true, data: key_frame() })
        }
        fn finish(&mut self, _: PacketSink) -> Result<()> {
            Ok(())
        }
        fn size(&self) -> (u32, u32) {
            (64, 64)
        }
        fn name(&self) -> String {
            "still".into()
        }
    }

    /// Silent but for the one block that begins at or after `wanted`; `made` gets its host time.
    struct Clicks {
        next: i64,
        wanted: Arc<AtomicI64>,
        made: Arc<Mutex<Vec<i64>>>,
    }

    impl AudioInput for Clicks {
        fn read(&mut self, lend: &mut dyn FnMut(i64, &[f32])) -> Result<()> {
            const BLOCK: i64 = SECOND / 100;
            while self.next + BLOCK <= platform::now() {
                let wanted = self.wanted.load(Relaxed);
                let loud =
                    self.next >= wanted && self.wanted.compare_exchange(wanted, i64::MAX, Relaxed, Relaxed).is_ok();
                if loud {
                    lock(&self.made).push(self.next);
                }
                lend(self.next, &[if loud { 0.5 } else { 0.0 }; 480 * CHANNELS]);
                self.next += BLOCK;
            }
            Ok(())
        }
    }

    /// Keeps the sound as it was mixed.
    struct Tape(Arc<Mutex<Vec<f32>>>);

    impl AacEncoder for Tape {
        fn config(&self) -> (Vec<u8>, u32) {
            (vec![0x11, 0x90], 0)
        }
        fn encode(&mut self, pcm: &[f32], out: &mut Vec<Vec<u8>>) -> Result<()> {
            lock(&self.0).extend_from_slice(pcm);
            out.push(vec![0; 8]);
            Ok(())
        }
        fn finish(&mut self, _: &mut Vec<Vec<u8>>) -> Result<()> {
            Ok(())
        }
    }

    struct Slow(Latest, i64);

    impl Camera for Slow {
        fn latest(&self) -> Option<(u64, Arc<CameraFrame>)> {
            self.0.get()
        }
        fn delay(&self) -> Option<i64> {
            Some(self.1)
        }
    }

    /// Records clicks while `act` runs, which calls `click` for each. Returns how much later in the file each one is
    /// than it was made, and by how much the video outlasts the last one.
    fn heard_late(
        name: &str,
        camera: Option<i64>,
        visible: bool,
        camera_file: bool,
        act: impl Fn(&Recorder, &dyn Fn()),
    ) -> (Vec<i64>, i64) {
        let dir = std::env::temp_dir().join(format!("opr-sound-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let wanted = Arc::new(AtomicI64::new(i64::MAX));
        let made = Arc::new(Mutex::new(Vec::new()));
        let tape = Arc::new(Mutex::new(Vec::new()));
        let microphone: OpenAudio = {
            let (wanted, made) = (wanted.clone(), made.clone());
            Box::new(move || Ok(Box::new(Clicks { next: platform::now(), wanted: wanted.clone(), made: made.clone() })))
        };
        let aac: OpenAac = {
            let tape = tape.clone();
            Box::new(move |_| Ok(Box::new(Tape(tape.clone()))))
        };
        let camera = camera.map(|delay| {
            let camera = Slow(Latest::default(), delay);
            camera.0.publish(picture());
            Arc::new(camera) as Arc<dyn Camera>
        });
        let recorder = Recorder::start(Config {
            output: dir.join("out.mp4"),
            fps: 30,
            quality: Quality::Automatic,
            audio_bitrate: None,
            countdown: Duration::ZERO,
            video: Box::new(|| Ok(Box::new(Still))),
            camera,
            layout: CameraLayout { visible, ..CameraLayout::default() }.into(),
            microphone: Some(microphone),
            system_audio: None,
            aac,
            separate_audio: false,
            replay: Duration::ZERO,
            pointer: None,
            camera_file,
            cancel: Arc::default(),
        })
        .unwrap();
        let click = || {
            wanted.store(platform::now(), Relaxed);
            until(|| wanted.load(Relaxed) == i64::MAX);
        };
        thread::sleep(Duration::from_millis(200));
        act(&recorder, &click);
        let shared = recorder.shared.clone();
        let recording = recorder.stop().unwrap();
        let (_, video_end) = crate::mp4::trim(&recording.files[0], &dir.join("cut.mp4"), 0, 3600 * SECOND).unwrap();
        let tape = lock(&tape);
        let mut onsets = Vec::new();
        for (i, frame) in tape.as_chunks::<CHANNELS>().0.iter().enumerate() {
            let at = i as i64 * SECOND / RATE as i64;
            if frame[0] > 0.1 && onsets.last().is_none_or(|&last| at - last > SECOND / 50) {
                onsets.push(at);
            }
        }
        let timeline = lock(&shared.timeline);
        let made: Vec<i64> =
            lock(&made).iter().map(|&host| timeline.as_ref().unwrap().media_time(host).unwrap()).collect();
        assert_eq!(onsets.len(), made.len(), "every click is in the file: {onsets:?} {made:?}");
        let _ = fs::remove_dir_all(dir);
        (onsets.iter().zip(&made).map(|(heard, made)| heard - made).collect(), video_end - onsets.last().unwrap())
    }

    /// Within one block: the mixer takes in the step a pause leaves only slowly.
    fn assert_late(late: &[i64], expected: i64) {
        assert!(late.iter().all(|l| (l - expected).abs() < SECOND / 90), "{late:?}, expected {expected}");
    }

    /// The last click is made just before the end: it must be in the file, and the video as long as the sound.
    #[test]
    fn without_a_camera_sound_is_written_as_late_as_the_screen_and_the_end_is_kept() {
        let (late, after) = heard_late("screen", None, true, false, |_, click| {
            click();
            thread::sleep(Duration::from_millis(150));
            click();
        });
        assert_late(&late, sound_delay(SCREEN_LATE, None));
        assert!(after >= SECOND / 100, "the video ends {after} ns after the last click");
    }

    #[test]
    fn a_late_camera_delays_all_sound_alike_through_pause_and_hiding() {
        let (late, after) = heard_late("camera", Some(150_000_000), true, false, |recorder, click| {
            let show = |visible| recorder.set_layout(CameraLayout { visible, ..CameraLayout::default() });
            click();
            show(false);
            thread::sleep(Duration::from_millis(200));
            click();
            show(true);
            // Longer than the delay, so that no sound of before the pause is still on its way.
            thread::sleep(Duration::from_millis(200));
            recorder.pause();
            thread::sleep(Duration::from_millis(200));
            recorder.resume();
            thread::sleep(Duration::from_millis(100));
            click();
        });
        let expected = sound_delay(SCREEN_LATE, Some(150_000_000));
        assert!(expected >= SECOND / 10);
        assert_late(&late, expected);
        assert!(after >= SECOND / 100, "the video ends {after} ns after the last click");
    }

    /// A camera hidden from the start is not in the picture; showing it later moves no sound.
    #[test]
    fn a_camera_hidden_at_the_start_or_in_a_file_of_its_own_does_not_move_the_sound() {
        let (late, _) = heard_late("hidden", Some(150_000_000), false, false, |recorder, click| {
            click();
            recorder.set_layout(CameraLayout { visible: true, ..CameraLayout::default() });
            thread::sleep(Duration::from_millis(100));
            click();
        });
        assert_late(&late, sound_delay(SCREEN_LATE, None));
    }

    /// The camera file's pictures move with the sound, so that the two still line up in an editor.
    #[test]
    fn the_camera_file_is_written_as_late_as_the_sound() {
        const LATE: i64 = 100_000_000;
        let run = run_delayed("delayed", LATE, usize::MAX, |_| None);
        until(|| !lock(&run.times).is_empty());
        thread::sleep(Duration::from_millis(300));
        let taken = platform::now();
        let mut frame = picture();
        Arc::get_mut(&mut frame).unwrap().at = taken;
        run.camera.0.publish(frame);
        let expected = lock(&run.shared.timeline).as_ref().unwrap().media_time(taken).unwrap() + LATE;
        thread::sleep(Duration::from_millis(100));
        run.shared.stop.store(true, Relaxed);
        run.thread.join().unwrap();
        let times = lock(&run.times).clone();
        assert!(times.iter().any(|&t| (t - expected).abs() < 20_000_000), "{expected} is none of {times:?}");
        let _ = fs::remove_dir_all(run.path.parent().unwrap());
    }

    /// A path that falls back to the CPU after its third frame, as the DMA-BUF path does, and stops the run at frame 70.
    struct FallsBack(Arc<Shared>, usize);

    impl VideoPath for FallsBack {
        fn update(&mut self) -> Result<Option<Change>> {
            Ok(Some(Change::WHOLE))
        }
        fn encode(&mut self, _: &[Layer], _: i64, _: FrameHint, _: PacketSink) -> Result<()> {
            self.1 += 1;
            if self.1 == 70 {
                self.0.stop.store(true, Relaxed);
            }
            Ok(())
        }
        fn finish(&mut self, _: PacketSink) -> Result<()> {
            Ok(())
        }
        fn size(&self) -> (u32, u32) {
            (64, 64)
        }
        fn name(&self) -> String {
            if self.1 < 3 { "gpu".into() } else { "cpu".into() }
        }
    }

    #[test]
    fn the_reported_backend_follows_a_fallback_during_the_recording() {
        let shared = Arc::new(Shared::default());
        *lock(&shared.timeline) = Some(Timeline::start(platform::now(), platform::uptime()));
        *lock(&shared.backend) = "gpu".into();
        let (packets, _rx) = std::sync::mpsc::sync_channel(1000);
        let mut video = VideoLoop {
            shared: &shared,
            camera: None,
            packets: &packets,
            quality: Quality::Automatic,
            fps: 60,
            start: 0,
            last_pts: -1,
            delivered: Cell::new(false),
            camera_seen: 0,
            camera_lost: false,
            pointer: None,
            zoom: None,
        };
        video.run(&mut FallsBack(shared.clone(), 0)).unwrap();
        assert_eq!(*lock(&shared.backend), "cpu");
    }

    /// Told of something at every wait, as beside a game that draws without a limit, but never of a new picture.
    struct DrawnBeside(Arc<Shared>, i64, u32);

    impl VideoPath for DrawnBeside {
        fn update(&mut self) -> Result<Option<Change>> {
            self.2 += 1;
            if platform::now() >= self.1 {
                self.0.stop.store(true, Relaxed);
            }
            Ok(None)
        }
        fn wait(&mut self, _: Duration, _: Duration) {}
        fn encode(&mut self, _: &[Layer], _: i64, _: FrameHint, _: PacketSink) -> Result<()> {
            Ok(())
        }
        fn finish(&mut self, _: PacketSink) -> Result<()> {
            Ok(())
        }
        fn size(&self) -> (u32, u32) {
            (64, 64)
        }
        fn name(&self) -> String {
            "beside".into()
        }
    }

    #[test]
    fn drawing_beside_the_recorded_part_does_not_keep_the_recorder_busy() {
        let shared = Arc::new(Shared::default());
        let begin = platform::now();
        *lock(&shared.timeline) = Some(Timeline::start(begin, platform::uptime()));
        let (packets, _rx) = std::sync::mpsc::sync_channel(1000);
        let mut video = VideoLoop {
            shared: &shared,
            camera: None,
            packets: &packets,
            quality: Quality::Automatic,
            fps: 30,
            start: 0,
            last_pts: -1,
            delivered: Cell::new(false),
            camera_seen: 0,
            camera_lost: false,
            pointer: None,
            zoom: None,
        };
        let mut path = DrawnBeside(shared.clone(), begin + SECOND / 2, 0);
        video.run(&mut path).unwrap();
        // Every look costs a poll, but for the first and those that follow an encoded frame, of which there are at most fps.
        let most = (platform::now() - begin) / (SECOND / 30 / POLLS) + 30;
        assert!(i64::from(path.2) <= most, "{} looks, {most} allowed", path.2);
    }
}
