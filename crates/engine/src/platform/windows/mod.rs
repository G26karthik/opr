//! Windows: Windows.Graphics.Capture, Direct3D 11, Media Foundation, WASAPI.

mod aac;
mod audio;
mod camera;
mod preview;
mod shell;
mod sources;
mod video;

pub use aac::aac_encoder;
pub use audio::{microphones, open_microphone, open_system_audio};
pub use camera::{cameras, open_camera};
pub use preview::Preview;
pub use shell::{check_media, copy_file, float_window, open, reveal, set_capturable, single_instance};
pub use sources::{displays, screenshot, source_rect, windows};
pub use video::open_video;

use std::{
    path::Path,
    sync::{Once, OnceLock},
};
use windows::{
    Win32::{
        Storage::FileSystem::GetDiskFreeSpaceExW,
        System::{Com::CoIncrementMTAUsage, Performance::*, Threading::AvSetMmThreadCharacteristicsW},
    },
    core::{HSTRING, w},
};

/// QueryPerformanceCounter in nanoseconds, the clock WASAPI stamps its blocks with.
pub fn now() -> i64 {
    static FREQUENCY: OnceLock<i64> = OnceLock::new();
    let frequency = *FREQUENCY.get_or_init(|| {
        let mut f = 0;
        unsafe { QueryPerformanceFrequency(&mut f) }.expect("QPC exists on Windows XP and later");
        f
    });
    let mut ticks = 0;
    unsafe { QueryPerformanceCounter(&mut ticks) }.expect("QPC exists on Windows XP and later");
    // i128: ticks * 1e9 overflows i64 after about 10 days of uptime at 10 MHz.
    (ticks as i128 * 1_000_000_000 / frequency as i128) as i64
}

/// Makes COM usable on every thread. One multithreaded apartment lives as long as the process:
/// the WinRT bindings cache factories globally, which would dangle if it ended with a recording.
fn init_com() {
    static APARTMENT: Once = Once::new();
    APARTMENT.call_once(|| drop(unsafe { CoIncrementMTAUsage() }));
}

/// Registers the thread with the multimedia scheduler, so that a busy computer does not stall it.
pub fn prioritize_thread() {
    let mut task = 0;
    let _ = unsafe { AvSetMmThreadCharacteristicsW(w!("Capture"), &mut task) };
}

pub fn free_space(path: &Path) -> Option<u64> {
    // The output file may not exist yet, so ask about the nearest directory that does.
    let dir = path.ancestors().find(|p| p.exists()).unwrap_or(Path::new("."));
    let mut free = 0;
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(dir), Some(&mut free), None, None) }.ok()?;
    Some(free)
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
