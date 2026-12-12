//! Headless recorder through the real product path: `session::Recorder` with the screen and the
//! system audio, as the application drives it. Used by crates/bench/scripts/live.py.
//!
//! `session [--display ID] [--fps 30] [--quality compact|automatic|high] [--software] [--out session.mp4]`
//!
//! Devices open when a line `go` arrives on stdin; the line `stop` ends the recording. Progress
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
    let (mut display, mut fps, mut quality, mut software, mut output) =
        (r"\\.\DISPLAY1".to_string(), 30, Quality::Automatic, false, PathBuf::from("session.mp4"));
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        let mut value = || args.next().ok_or(format!("{flag} needs a value"));
        match flag.as_str() {
            "--display" => display = value()?,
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
    let request = VideoRequest { source: Source::Display(display), quality, fps, cursor: false, software };
    let config = Config {
        output,
        fps,
        quality,
        countdown: Default::default(),
        video: Box::new(move || platform::open_video(&request)),
        camera: None,
        layout: CameraLayout::default(),
        microphone: None,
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
