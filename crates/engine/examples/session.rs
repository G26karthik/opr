//! Headless recorder through the real product path: `session::Recorder` with the screen and the
//! system audio, as the application drives it. Used by crates/bench/scripts/live.py.
//!
//! `session [--display ID] [--camera ID] [--microphone ID] [--fps 30] [--quality compact|automatic|high]
//! [--software] [--out session.mp4]`, or `session --list` for the IDs. Without `--display` the first display
//! is recorded; an empty camera or microphone ID is the first device.
//!
//! Screen and audio open when a line `go` arrives on stdin; the line `stop` ends the recording. Progress
//! lines on stdout: `STARTED` (the first picture is recorded), `STOPPED <seconds>` (the file is
//! complete, with the time `stop` took), `BACKEND <name>`.

use opr_engine::{
    camera::CameraLayout,
    platform::{self, Quality, Source, VideoRequest},
    session::{Config, Recorder},
};
use std::{io::BufRead, path::PathBuf, time::Instant};

fn main() {
    if let Err(e) = run() {
        eprintln!("session: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let (mut display, mut camera, mut microphone) = (None, None, None);
    let (mut fps, mut quality, mut software, mut output) =
        (30, Quality::Automatic, false, PathBuf::from("session.mp4"));
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        let mut value = || args.next().ok_or(format!("{flag} needs a value"));
        match flag.as_str() {
            "--list" => return list(),
            "--display" => display = Some(value()?),
            "--camera" => camera = Some(value()?),
            "--microphone" => microphone = Some(value()?),
            "--fps" => fps = value()?.parse().map_err(|e| format!("{e}"))?,
            "--quality" => {
                quality = match value()?.as_str() {
                    "compact" => Quality::Compact,
                    "automatic" => Quality::Automatic,
                    "high" => Quality::High,
                    other => return Err(format!("unknown quality {other}")),
                }
            }
            "--out" => output = value()?.into(),
            "--software" => software = true,
            other => return Err(format!("unknown argument {other}")),
        }
    }
    let display = match display {
        Some(id) => id,
        None => platform::displays().map_err(|e| e.to_string())?.into_iter().next().ok_or("no display")?.id,
    };
    let request = VideoRequest { source: Source::Display(display), quality, fps, cursor: false, software };
    let config = Config {
        output,
        fps,
        quality,
        countdown: Default::default(),
        video: Box::new(move || platform::open_video(&request)),
        camera: camera.map(|id| platform::open_camera(&id)).transpose().map_err(|e| e.to_string())?,
        layout: CameraLayout::default(),
        microphone: microphone.map(|id| Box::new(move || platform::open_microphone(&id)) as _),
        system_audio: Some(Box::new(platform::open_system_audio)),
        aac: Box::new(platform::aac_encoder),
    };

    let mut lines = std::io::stdin().lock().lines().map_while(Result::ok);
    lines.find(|l| l.trim() == "go").ok_or("stdin closed before go")?;
    let recorder = Recorder::start(config).map_err(|e| e.to_string())?;
    println!("STARTED");
    println!("BACKEND {}", recorder.status().backend);
    lines.find(|l| l.trim() == "stop");
    let began = Instant::now();
    let recording = recorder.stop().map_err(|e| e.to_string())?;
    println!("STOPPED {:.3}", began.elapsed().as_secs_f64());
    if let Some(warning) = recording.warning {
        eprintln!("warning: {warning}");
    }
    println!("FILES {}", recording.files.iter().map(|f| f.display().to_string()).collect::<Vec<_>>().join(";"));
    Ok(())
}

fn list() -> Result<(), String> {
    for d in platform::displays().map_err(|e| e.to_string())? {
        println!("display {}", d.id);
    }
    for d in platform::cameras().map_err(|e| e.to_string())? {
        println!("camera {} {}", d.id, d.name);
    }
    for d in platform::microphones().map_err(|e| e.to_string())? {
        println!("microphone {} {}", d.id, d.name);
    }
    Ok(())
}
