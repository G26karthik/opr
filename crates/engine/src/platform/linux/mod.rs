//! Linux: X11 (XShm, XDamage, XFixes) or the xdg-desktop-portal ScreenCast with PipeWire for the
//! screen, V4L2 for cameras, the PulseAudio protocol for sound, OpenH264 and chelys-aac for encoding.

mod aac;
mod x11;

pub use aac::aac_encoder;

use super::{Display, OpenH264, VideoRequest, Window};
use crate::{
    Result,
    frame::Image,
    soft::SoftwarePath,
    video::{VideoPath, output_size},
};
use std::path::Path;

/// CLOCK_MONOTONIC in nanoseconds, the clock behind `std::time::Instant` and PulseAudio stream times.
pub fn now() -> i64 {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    t.tv_sec * 1_000_000_000 + t.tv_nsec as i64
}

/// Asks for a better nice value for this thread only. Unprivileged users usually get none (the
/// limit is often 0) and the recording works without it.
pub fn prioritize_thread() {
    let _ = rustix::process::setpriority_process(Some(rustix::thread::gettid()), -10);
}

pub fn free_space(path: &Path) -> Option<u64> {
    // The output file may not exist yet, so ask about the nearest directory that does.
    let dir = path.ancestors().find(|p| p.exists()).unwrap_or(Path::new("."));
    let s = rustix::fs::statvfs(dir).ok()?;
    Some(s.f_bavail * s.f_frsize)
}

pub fn displays() -> Result<Vec<Display>> {
    x11::displays()
}

pub fn windows() -> Result<Vec<Window>> {
    x11::windows()
}

pub fn screenshot(display: &str) -> Result<Image> {
    x11::screenshot(display)
}

/// Capture, conversion and OpenH264 on the video thread; the X server does the copying.
pub fn open_video(request: &VideoRequest) -> Result<Box<dyn VideoPath>> {
    let capture = x11::Capture::open(request)?;
    let (w, h) = output_size(capture.size(), request.quality, true);
    let encoder = OpenH264::new(w, h, request.fps)?;
    Ok(Box::new(SoftwarePath::new(capture, encoder, w, h)))
}
