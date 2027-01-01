//! macOS 13 and later: ScreenCaptureKit, VideoToolbox, AVFoundation and AudioToolbox through the
//! objc2 bindings. What real Macs showed, and what is still open, is in docs/dev/research/macos-linux.md (1.7).

mod aac;
mod access;
mod audio;
mod camera;
mod capture;
mod decode;
mod encoder;
mod preview;
mod sck;
mod screen;
mod shell;
mod surface;

pub use aac::aac_encoder;
pub use audio::{microphones, open_microphone, open_system_audio};
pub use camera::{cameras, open_camera};
pub(crate) use decode::pictures;
pub use preview::Preview;
pub use screen::{
    camera_encoder, displays, open_video, pointer, screenshot, source_rect, window_icon, window_picture, windows,
};
pub use shell::{Awake, float_window, keep_awake, on_quit};

use crate::{Error, Result};
use objc2_core_media::{CMClock, CMTime};
use std::{path::PathBuf, process::Command};

/// Wraps an Apple object that has to cross threads. Apple's framework objects are safe to hand
/// over as long as one thread uses them at a time, which every user of this type guarantees.
pub(super) struct Unchecked<T>(pub T);

// SAFETY: see the type's documentation.
unsafe impl<T> Send for Unchecked<T> {}
// SAFETY: see the type's documentation.
unsafe impl<T> Sync for Unchecked<T> {}

/// Like [now], but counting the time the computer slept (mach_continuous_time). The host clock does not.
pub fn uptime() -> i64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: fills the timespec passed; this clock always exists.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC_RAW, &mut t) };
    t.tv_sec * 1_000_000_000 + t.tv_nsec
}

/// The host clock in nanoseconds: the clock that Core Media stamps ScreenCaptureKit and AVFoundation samples with.
pub fn now() -> i64 {
    // SAFETY: plain Core Media calls on the singleton host clock.
    let time = unsafe { CMClock::host_time_clock().time() };
    crate::platform::macos_logic::cm_nanos(time.value, time.timescale)
}

/// Nanoseconds of a host-clock sample time. A time that is invalid (timescale 0) stands for "now":
/// the arrival is the best stamp left.
fn nanos(time: CMTime) -> i64 {
    if time.timescale > 0 { crate::platform::macos_logic::cm_nanos(time.value, time.timescale) } else { now() }
}

/// Asks the scheduler to treat this thread as user-interactive work, so that a busy Mac does not stall it.
pub fn prioritize_thread() {
    // SAFETY: affects only the calling thread; failure leaves the default class, which is acceptable.
    unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0) };
}

/// Puts the files themselves on the pasteboard, as Finder's copy does.
pub fn copy_file(paths: &[PathBuf]) -> Result<()> {
    // The paths travel as arguments, so no quoting can go wrong.
    let script = [
        "on run argv",
        "set fileList to {}",
        "repeat with p in argv",
        "set end of fileList to POSIX file (p as text)",
        "end repeat",
        "set the clipboard to fileList",
        "end run",
    ];
    let status = Command::new("osascript").args(script.iter().flat_map(|l| ["-e", l])).args(paths).status()?;
    if status.success() { Ok(()) } else { Err(Error::platform("Copying the file", status)) }
}
