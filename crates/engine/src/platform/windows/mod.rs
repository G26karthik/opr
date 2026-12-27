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
pub use shell::{
    Awake, can_hide_windows, check_media, copy_file, float_window, keep_awake, on_quit, open, reveal, set_capturable,
    single_instance,
};
pub use sources::{displays, pointer, screenshot, source_rect, window_icon, window_picture, windows};
pub use video::{Frames, Sound, av1_available, camera_encoder, open_video};
pub(crate) use video::{pictures, software_encoder};

use std::{
    cell::RefCell,
    path::Path,
    sync::{Once, OnceLock, mpsc},
    thread,
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::HANDLE,
        Media::MediaFoundation::{MF_VERSION, MFShutdown, MFStartup},
        Storage::FileSystem::GetDiskFreeSpaceExW,
        System::{
            Com::CoIncrementMTAUsage,
            LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
            Performance::*,
            Threading::{AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW},
        },
    },
    core::{HSTRING, w},
};

/// Like [now], but counting the time the computer slept, which QueryPerformanceCounter already does.
pub fn uptime() -> i64 {
    now()
}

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

/// Drops what may hang in a graphics driver, on a thread of its own, and waits for that a moment: AMD's encoder, once
/// it had stopped responding, did not come back from its release either. What hangs stays behind until the process ends.
pub(crate) fn let_go<T: 'static>(held: T) {
    struct Held<T>(T);
    // SAFETY: `held` is a video path or an encoder that is owned whole. Every thread belongs to the multithreaded
    // apartment, where their objects are free-threaded.
    unsafe impl<T> Send for Held<T> {}
    let held = Held(held);
    let (done, released) = mpsc::channel();
    let _ = thread::Builder::new().name("release".into()).spawn(move || {
        let held = held;
        drop(held);
        let _ = done.send(());
    });
    let _ = released.recv_timeout(Duration::from_secs(2));
}

/// Loads the libraries the Media Foundation functions are delay-loaded from. Windows N editions lack them
/// until the Media Feature Pack is installed, and the first call into a missing one ends the process.
/// Loads once per process, from System32 only; the references are kept until the process ends, and the
/// outcome is cached, so installing the pack needs a restart of the application.
fn load_media() -> windows::core::Result<()> {
    static LOADED: OnceLock<windows::core::Result<()>> = OnceLock::new();
    LOADED
        .get_or_init(|| {
            // If a later library fails, the earlier ones stay loaded (harmless, freed at exit).
            for dll in [w!("mfplat.dll"), w!("mf.dll"), w!("mfreadwrite.dll")] {
                unsafe { LoadLibraryExW(dll, None, LOAD_LIBRARY_SEARCH_SYSTEM32) }?;
            }
            Ok(())
        })
        .clone()
}

/// Media Foundation for as long as it lives. `flags` is MFSTARTUP_FULL or MFSTARTUP_LITE.
struct MediaFoundation;

impl MediaFoundation {
    fn start(flags: u32) -> windows::core::Result<Self> {
        init_com();
        load_media()?;
        unsafe { MFStartup(MF_VERSION, flags) }?;
        Ok(Self)
    }
}

impl Drop for MediaFoundation {
    fn drop(&mut self) {
        let _ = unsafe { MFShutdown() };
    }
}

/// Two 32-bit numbers in one attribute, such as a frame size or rate.
fn pack(high: u32, low: u32) -> u64 {
    u64::from(high) << 32 | u64::from(low)
}

/// Registers the thread with the multimedia scheduler, so that a busy computer does not stall it.
/// The scheduler holds a handle until the registration is reverted, which happens when the thread ends.
pub fn prioritize_thread() {
    struct Registration(HANDLE);
    impl Drop for Registration {
        fn drop(&mut self) {
            let _ = unsafe { AvRevertMmThreadCharacteristics(self.0) };
        }
    }
    thread_local!(static REGISTERED: RefCell<Option<Registration>> = const { RefCell::new(None) });
    let mut task = 0;
    if let Ok(handle) = unsafe { AvSetMmThreadCharacteristicsW(w!("Capture"), &mut task) } {
        REGISTERED.with(|r| *r.borrow_mut() = Some(Registration(handle)));
    }
}

pub fn free_space(path: &Path) -> Option<u64> {
    let mut free = 0;
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(super::existing_dir(path)), Some(&mut free), None, None) }.ok()?;
    Some(free)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};

    #[test]
    fn media_libraries_load_repeatedly_from_system32() {
        for _ in 0..3 {
            load_media().expect("Media Foundation libraries load");
        }
        let system32 = format!("{}\\system32\\", std::env::var("SystemRoot").unwrap()).to_lowercase();
        for dll in [w!("mfplat.dll"), w!("mf.dll"), w!("mfreadwrite.dll")] {
            // What the delay-load stubs resolve through.
            let module = unsafe { GetModuleHandleW(dll) }.expect("module stays loaded");
            let mut buffer = [0u16; 260];
            let length = unsafe { GetModuleFileNameW(Some(module), &mut buffer) } as usize;
            let path = String::from_utf16_lossy(&buffer[..length]).to_lowercase();
            assert!(path.starts_with(&system32), "{path}");
        }
    }
}
