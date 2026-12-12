//! macOS 13 and later: ScreenCaptureKit, VideoToolbox, AVFoundation and AudioToolbox through the
//! objc2 bindings. Nothing here has run on a Mac yet; see docs/research/macos-linux.md for what
//! has to be verified there.

mod aac;
mod access;
mod audio;
mod camera;
mod capture;
mod encoder;
mod sck;
mod screen;

pub use aac::aac_encoder;
pub use audio::{microphones, open_microphone, open_system_audio};
pub use camera::{cameras, open_camera};
pub use screen::{displays, open_video, screenshot, windows};

use objc2_core_media::{CMClock, CMTime};
use std::{ffi::CString, mem::MaybeUninit, os::unix::ffi::OsStrExt, path::Path};

/// Wraps an Apple object that has to cross threads. Apple's framework objects are safe to hand
/// over as long as one thread uses them at a time, which every user of this type guarantees.
pub(super) struct Unchecked<T>(pub T);

// SAFETY: see the type's documentation.
unsafe impl<T> Send for Unchecked<T> {}
// SAFETY: see the type's documentation.
unsafe impl<T> Sync for Unchecked<T> {}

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

pub fn free_space(path: &Path) -> Option<u64> {
    // The output file may not exist yet, so ask about the nearest directory that does.
    let dir = path.ancestors().find(|p| p.exists()).unwrap_or(Path::new("."));
    let dir = CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut stats = MaybeUninit::uninit();
    // SAFETY: statvfs fills the struct when it returns 0, and `dir` is a valid C string.
    let stats = unsafe { (libc::statvfs(dir.as_ptr(), stats.as_mut_ptr()) == 0).then(|| stats.assume_init())? };
    Some(stats.f_bavail as u64 * stats.f_frsize as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_advances_in_nanoseconds() {
        let (a, b) = (now(), {
            std::thread::sleep(std::time::Duration::from_millis(50));
            now()
        });
        assert!((50_000_000..500_000_000).contains(&(b - a)), "{}", b - a);
    }

    #[test]
    fn free_space_of_a_missing_file_is_that_of_its_directory() {
        let path = std::env::temp_dir().join("opr-missing-dir").join("a.mp4");
        assert!(free_space(&path).is_some_and(|n| n > 0));
    }
}
