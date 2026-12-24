//! The quality settings against the real capture and encoders of this computer: short recordings of
//! a screen with moving noise on it, then what ffprobe finds in the files. Skips without a display or ffprobe.

use opr_engine::{
    Error, Result,
    audio::{AudioInput, CHANNELS, RATE},
    camera::CameraLayout,
    frame::PixelFormat,
    platform::{self, Quality, Resolution, Source, VideoRequest},
    session::{Config, Recorder},
    video::{Camera, CameraFrame, Latest, VideoCodec, output_size},
};
use std::{
    path::PathBuf,
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
    },
    thread::{sleep, spawn},
    time::Duration,
};

/// One recording at a time: they share the screen and the encoders.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

struct Webcam(Latest);

impl Camera for Webcam {
    fn latest(&self) -> Option<(u64, Arc<CameraFrame>)> {
        self.0.get()
    }
}

/// Noise that is new on every call, so every picture and every audio block costs bits.
struct Noise(u32);

impl Noise {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }
}

struct Hiss {
    next: i64,
    noise: Noise,
}

impl AudioInput for Hiss {
    fn read(&mut self, lend: &mut dyn FnMut(i64, &[f32])) -> Result<()> {
        while self.next + 10_000_000 <= platform::now() {
            let block: Vec<f32> = (0..RATE as usize / 100 * CHANNELS)
                .map(|_| (self.noise.next() >> 8) as f32 / (1 << 24) as f32 - 0.5)
                .collect();
            lend(self.next, &block);
            self.next += 10_000_000;
        }
        Ok(())
    }
}

struct Clip {
    size: (u32, u32),
    fps: f64,
    video_bytes: u64,
    audio_bps: f64,
    /// The bitrate the engine asked the audio encoder for.
    asked: u32,
    /// Seconds of the recording, by the recorder's clock.
    seconds: f64,
    file_seconds: f64,
}

fn ffprobe(file: &PathBuf, args: &[&str]) -> String {
    let out = Command::new("ffprobe").args(["-v", "error"]).args(args).arg(file).output().unwrap();
    assert!(out.stderr.is_empty(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

fn packets(file: &PathBuf, stream: &str) -> Vec<u64> {
    ffprobe(file, &["-select_streams", stream, "-show_entries", "packet=size", "-of", "csv=p=0"])
        .lines()
        .map(|l| l.trim_end_matches(',').parse().unwrap())
        .collect()
}

fn field(text: &str, key: &str) -> f64 {
    text.lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix('=')?.parse().ok())
        .unwrap_or_else(|| panic!("{key} in {text}"))
}

/// Records two and a half seconds of the display; None when this computer cannot, or when the display may be somebody's:
/// only a CI machine or `OPR_TEST_DEVICES=1` lets it.
fn record(name: &str, quality: Quality, resolution: Resolution, fps: u32, audio: Option<u32>) -> Option<Clip> {
    if ["GITHUB_ACTIONS", "OPR_TEST_DEVICES"].iter().all(|v| std::env::var_os(v).is_none()) {
        eprintln!("skipped: recording this display needs OPR_TEST_DEVICES=1");
        return None;
    }
    if Command::new("ffprobe").arg("-version").output().is_err() {
        return None;
    }
    let display = platform::displays().ok()?.into_iter().next()?;
    let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("opr-quality-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let output = dir.join("out.mp4");

    let camera = Arc::new(Webcam(Latest::default()));
    let (w, h) = (160, 120);
    let stop = Arc::new(AtomicBool::new(false));
    let feeder = {
        let (camera, stop) = (camera.clone(), stop.clone());
        spawn(move || {
            // Made beforehand: noise made per picture is too slow in a debug build to change at 60 per second.
            let mut noise = Noise(0x9E37_79B9);
            let pictures: Vec<_> = (0..8)
                .map(|_| {
                    let data: Vec<u8> = (0..w * h).flat_map(|_| noise.next().to_le_bytes()).collect();
                    Arc::new(CameraFrame {
                        at: 0,
                        format: PixelFormat::Bgra,
                        color: Default::default(),
                        w,
                        h,
                        stride: w as usize * 4,
                        data,
                    })
                })
                .collect();
            for picture in pictures.iter().cycle() {
                if stop.load(Relaxed) {
                    break;
                }
                camera.0.publish(picture.clone());
                sleep(Duration::from_millis(16));
            }
        })
    };
    let asked = Arc::new(AtomicU32::new(0));
    let request = VideoRequest {
        source: Source::Display(display.id),
        quality,
        resolution,
        fps,
        cursor: false,
        software: false,
        codec: Default::default(),
    };
    let config = Config {
        output: output.clone(),
        fps,
        quality,
        audio_bitrate: audio,
        countdown: Duration::ZERO,
        video: Box::new(move || platform::open_video(&request)),
        camera: Some(camera),
        layout: CameraLayout::default().into(),
        microphone: Some(Box::new(|| Ok(Box::new(Hiss { next: platform::now(), noise: Noise(12345) })))),
        system_audio: None,
        aac: {
            let asked = asked.clone();
            Box::new(move |bps| {
                asked.store(bps, Relaxed);
                platform::aac_encoder(bps)
            })
        },
        separate_audio: false,
        replay: Duration::ZERO,
        pointer: None,
        camera_file: false,
        cancel: Arc::default(),
    };
    let result = Recorder::start(config).map(|r| {
        sleep(Duration::from_millis(2500));
        let seconds = r.status().duration.as_secs_f64();
        (r.stop(), seconds)
    });
    stop.store(true, Relaxed);
    feeder.join().unwrap();
    let (recording, seconds) = match result {
        Ok((recording, seconds)) => (recording.unwrap(), seconds),
        Err(Error::SourceClosed | Error::PermissionDenied(_) | Error::Unsupported(_)) => return None,
        Err(e) => panic!("{e}"),
    };
    assert_eq!(recording.files, vec![output.clone()], "{:?}", recording.warning);

    let video = ffprobe(
        &output,
        &["-select_streams", "v", "-count_packets", "-show_entries", "stream=width,height,duration,nb_read_packets"],
    );
    let audio_sizes = packets(&output, "a");
    let file_seconds = field(&video, "duration");
    let clip = Clip {
        size: (field(&video, "width") as u32, field(&video, "height") as u32),
        fps: field(&video, "nb_read_packets") / file_seconds,
        video_bytes: packets(&output, "v").iter().sum(),
        audio_bps: audio_sizes.iter().sum::<u64>() as f64 * 8.0 / file_seconds,
        asked: asked.load(Relaxed),
        seconds,
        file_seconds,
    };
    let _ = std::fs::remove_dir_all(&dir);
    Some(clip)
}

/// The source size of the first display, as the engine captures it.
fn native() -> Option<(u32, u32)> {
    record("native", Quality::Automatic, Resolution::Native, 30, None).map(|c| c.size)
}

#[test]
fn the_resolution_setting_sets_the_size_of_the_picture_and_never_enlarges() {
    let Some(source) = native() else { return };
    for (resolution, cap) in
        [(Resolution::P2160, 2160), (Resolution::P1440, 1440), (Resolution::P1080, 1080), (Resolution::P720, 720)]
    {
        let Some(clip) = record("resolution", Quality::High, resolution, 30, None) else { return };
        let expected = output_size(source, Quality::High, resolution, false, VideoCodec::H264);
        assert_eq!(clip.size, expected, "{resolution:?} of {source:?}");
        assert!(
            clip.size.0 <= source.0 && clip.size.1 <= source.1,
            "{resolution:?} enlarged {source:?} to {:?}",
            clip.size
        );
        assert!(clip.size.0.min(clip.size.1) <= cap, "{resolution:?} gave {:?}", clip.size);
        // The shape of the screen stays.
        let (a, b) = (source.0 as f64 / source.1 as f64, clip.size.0 as f64 / clip.size.1 as f64);
        assert!((a - b).abs() < 0.01, "{source:?} became {:?}", clip.size);
    }
}

#[test]
fn the_frame_rate_setting_sets_the_rate_and_the_times_match_the_recording() {
    let mut rates = Vec::new();
    for fps in [24, 30, 60] {
        let Some(clip) = record("fps", Quality::High, Resolution::P720, fps, None) else { return };
        // Never faster than asked, and nearly reached: 24.4, 30.4 and 60.4, even pinned to one core, with the
        // engine at the opt-level 2 the dev profile in Cargo.toml gives it. Unoptimised it fell behind (20, 22, 27).
        let target = f64::from(fps);
        let reached = 0.9;
        assert!(clip.fps < target * 1.05 && clip.fps > target * reached, "{fps}: {:.1} frames per second", clip.fps);
        assert!(
            (clip.file_seconds - clip.seconds).abs() < 0.15,
            "{fps}: file {:.3} s, recording {:.3} s",
            clip.file_seconds,
            clip.seconds
        );
        rates.push(clip.fps);
    }
    assert!(rates[2] > rates[0] * 1.2, "{rates:?}");
}

#[test]
fn compact_files_are_smaller_than_high_and_high_smaller_than_maximum() {
    let mut sizes = Vec::new();
    for quality in [Quality::Compact, Quality::High, Quality::Maximum] {
        let Some(clip) = record("size", quality, Resolution::P720, 30, None) else { return };
        sizes.push((quality, clip.video_bytes));
    }
    assert!(sizes[0].1 < sizes[1].1 && sizes[1].1 < sizes[2].1, "{sizes:?}");
}

#[test]
fn a_custom_strength_makes_the_picture_cost_more_the_lower_it_is() {
    let mut sizes = Vec::new();
    for strength in [0, 50, 100] {
        let Some(clip) = record("custom", Quality::Custom(strength), Resolution::P720, 30, None) else { return };
        sizes.push((strength, clip.video_bytes));
    }
    assert!(sizes[0].1 > sizes[1].1 && sizes[1].1 > sizes[2].1, "{sizes:?}");
}

#[test]
fn the_sound_setting_reaches_the_audio_encoder_and_the_file() {
    let mut rates = Vec::new();
    for kbps in [96, 128, 160, 192] {
        let Some(clip) = record("audio", Quality::Compact, Resolution::P720, 30, Some(kbps * 1000)) else { return };
        assert_eq!(clip.asked, kbps * 1000);
        rates.push((kbps, clip.audio_bps));
    }
    assert!(rates.windows(2).all(|w| w[0].1 < w[1].1), "{rates:?}");
    for (kbps, bps) in rates {
        assert!((bps / (f64::from(kbps) * 1000.0) - 1.0).abs() < 0.15, "{kbps} kbit/s setting gave {bps:.0} bit/s");
    }
}
