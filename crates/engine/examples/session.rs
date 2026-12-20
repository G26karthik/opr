//! Headless recorder through the real product path: `session::Recorder` with the screen and the
//! system audio, as the application drives it. Used by crates/bench/scripts/live.py.
//!
//! `session [--display ID | --window ID | --region DISPLAY,X,Y,W,H] [--camera ID] [--microphone ID] [--fps 30]
//! [--quality compact|automatic|high|maximum|custom<0-100>] [--resolution automatic|native|2160|1440|1080|720]
//! [--audio-kbps 96|128|160|192] [--separate-audio] [--replay SECONDS] [--software] [--codec h264|av1] [--pointer] [--click-zoom] [--out session.mp4]`, or `session --list` for the IDs. Without
//! a source the first display is recorded; `--pointer` writes `<out stem>.pointer.csv` (see engine `pointer.rs`), `--click-zoom` zooms in where the left button is pressed; an empty camera or microphone ID is the first device.
//!
//! Screen and audio open when a line `go` arrives on stdin; `pause` and `resume` do what they say and the
//! line `stop` ends the recording. With `--replay`, the line `save PATH` writes the last seconds to PATH
//! and prints `REPLAY PATH` while the recording goes on. Progress
//! lines on stdout: `STARTED` (the first picture is recorded), `STOPPED <seconds>` (the file is
//! complete, with the time `stop` took), `BACKEND <name>`.

use opr_engine::{
    camera::CameraLayout,
    frame::Rect,
    platform::{self, Quality, Resolution, Source, VideoRequest},
    session::{Config, PointerUse, Recorder},
    video::VideoCodec,
};
use std::{
    io::BufRead,
    path::PathBuf,
    time::{Duration, Instant},
};

fn main() {
    if let Err(e) = run() {
        eprintln!("session: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let (mut source, mut camera, mut microphone) = (None, None, None);
    let mut codec = VideoCodec::H264;
    let (mut fps, mut quality, mut software, mut output) =
        (30, Quality::Automatic, false, PathBuf::from("session.mp4"));
    let (mut resolution, mut audio_bitrate, mut separate_audio) = (Resolution::Automatic, None, false);
    let (mut replay, mut pointer, mut click_zoom) = (Duration::ZERO, false, false);
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        let mut value = || args.next().ok_or(format!("{flag} needs a value"));
        match flag.as_str() {
            "--list" => return list(),
            "--display" => source = Some(Source::Display(value()?)),
            "--window" => source = Some(Source::Window(value()?.parse().map_err(|e| format!("{e}"))?)),
            "--region" => source = Some(region(&value()?).ok_or("--region needs DISPLAY,X,Y,W,H")?),
            "--camera" => camera = Some(value()?),
            "--microphone" => microphone = Some(value()?),
            "--fps" => fps = value()?.parse().map_err(|e| format!("{e}"))?,
            "--quality" => {
                quality = match value()?.as_str() {
                    "compact" => Quality::Compact,
                    "automatic" => Quality::Automatic,
                    "high" => Quality::High,
                    "maximum" => Quality::Maximum,
                    // custom50: compression strength 50 %
                    other => match other.strip_prefix("custom").and_then(|n| n.parse().ok()) {
                        Some(strength) => Quality::Custom(strength),
                        None => return Err(format!("unknown quality {other}")),
                    },
                }
            }
            "--resolution" => {
                resolution = match value()?.as_str() {
                    "automatic" => Resolution::Automatic,
                    "native" => Resolution::Native,
                    "2160" => Resolution::P2160,
                    "1440" => Resolution::P1440,
                    "1080" => Resolution::P1080,
                    "720" => Resolution::P720,
                    other => return Err(format!("unknown resolution {other}")),
                }
            }
            "--audio-kbps" => audio_bitrate = Some(value()?.parse::<u32>().map_err(|e| format!("{e}"))? * 1000),
            "--out" => output = value()?.into(),
            "--replay" => replay = Duration::from_secs(value()?.parse().map_err(|e| format!("{e}"))?),
            "--software" => software = true,
            "--pointer" => pointer = true,
            "--click-zoom" => click_zoom = true,
            "--codec" => {
                codec = match value()?.as_str() {
                    "h264" => VideoCodec::H264,
                    "av1" => VideoCodec::Av1,
                    other => return Err(format!("unknown codec {other}")),
                }
            }
            "--separate-audio" => separate_audio = true,
            other => return Err(format!("unknown argument {other}")),
        }
    }
    let source = match source {
        Some(source) => source,
        None => {
            Source::Display(platform::displays().map_err(|e| e.to_string())?.into_iter().next().ok_or("no display")?.id)
        }
    };
    let pointer =
        (pointer || click_zoom).then(|| PointerUse { source: source.clone(), log: pointer, zoom: click_zoom });
    let request = VideoRequest { source, quality, resolution, fps, cursor: false, software, codec };
    let config = Config {
        output,
        fps,
        quality,
        audio_bitrate,
        countdown: Default::default(),
        video: Box::new(move || platform::open_video(&request)),
        camera: camera.map(|id| platform::open_camera(&id)).transpose().map_err(|e| e.to_string())?,
        layout: CameraLayout::default(),
        microphone: microphone.map(|id| Box::new(move || platform::open_microphone(&id, false)) as _),
        system_audio: Some(Box::new(platform::open_system_audio)),
        aac: Box::new(platform::aac_encoder),
        separate_audio,
        replay,
        pointer,
        camera_file: false,
        cancel: Default::default(),
    };

    let mut lines = std::io::stdin().lock().lines().map_while(Result::ok);
    lines.find(|l| l.trim() == "go").ok_or("stdin closed before go")?;
    let recorder = Recorder::start(config).map_err(|e| e.to_string())?;
    println!("STARTED");
    println!("BACKEND {}", recorder.status().backend);
    for line in lines {
        match line.trim() {
            "pause" => recorder.pause(),
            "resume" => recorder.resume(),
            "stop" => break,
            save if save.starts_with("save ") => match recorder.save_replay(save[5..].trim().as_ref()) {
                Ok(()) => println!("REPLAY {}", save[5..].trim()),
                Err(e) => eprintln!("replay: {e}"),
            },
            _ => {}
        }
    }
    let began = Instant::now();
    let recording = recorder.stop().map_err(|e| e.to_string())?;
    println!("STOPPED {:.3}", began.elapsed().as_secs_f64());
    if let Some(warning) = recording.warning {
        eprintln!("warning: {warning}");
    }
    println!("FILES {}", recording.files.iter().map(|f| f.display().to_string()).collect::<Vec<_>>().join(";"));
    Ok(())
}

fn region(text: &str) -> Option<Source> {
    let mut parts = text.split(',');
    let display = parts.next()?.to_owned();
    let n: Vec<u32> = parts.map_while(|p| p.parse().ok()).collect();
    let [x, y, w, h] = n[..] else { return None };
    Some(Source::Region(display, Rect { x: x as i32, y: y as i32, w, h }))
}

fn list() -> Result<(), String> {
    for d in platform::displays().map_err(|e| e.to_string())? {
        println!("display {} {} {:?} scale {}", d.id, d.name, d.rect, d.scale);
    }
    for w in platform::windows().map_err(|e| e.to_string())? {
        println!("window {} {} / {}", w.id, w.app, w.title);
    }
    for d in platform::cameras().map_err(|e| e.to_string())? {
        println!("camera {} {}", d.id, d.name);
    }
    for d in platform::microphones().map_err(|e| e.to_string())? {
        println!("microphone {} {}", d.id, d.name);
    }
    Ok(())
}
