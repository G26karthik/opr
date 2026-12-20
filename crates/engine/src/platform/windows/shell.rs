//! Windows shell integration: opening files, the clipboard, and the application's own windows.

use super::sources::{app_name, windows};
use crate::{Error, Result};
use std::{
    os::windows::{ffi::OsStrExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
};
use windows::{
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError, GlobalFree, HANDLE, HGLOBAL, HWND},
        System::{
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData},
            LibraryLoader::LoadLibraryW,
            Memory::{GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalUnlock},
            Ole::CF_HDROP,
            Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState},
            Threading::{CreateMutexW, GetCurrentProcessId},
        },
        UI::{
            Shell::{DROPFILES, ShellExecuteW},
            WindowsAndMessaging::*,
        },
    },
    core::{HSTRING, w},
};

/// Opens a file with the program the user chose for its type.
pub fn open(path: &Path) -> Result<()> {
    let result = unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(path), None, None, SW_SHOWNORMAL) };
    // ShellExecute reports success with a value above 32.
    if result.0 as usize > 32 {
        Ok(())
    } else {
        Err(Error::platform("Opening the file", format!("code {}", result.0 as usize)))
    }
}

/// Shows the file selected in a file manager window.
pub fn reveal(path: &Path) -> Result<()> {
    Command::new("explorer").raw_arg(format!("/select,\"{}\"", path.display())).spawn()?;
    Ok(())
}

/// What follows the DROPFILES header: each wide path zero-terminated, then an empty string.
fn path_list(paths: &[PathBuf]) -> Vec<u16> {
    paths.iter().flat_map(|path| path.as_os_str().encode_wide().chain([0])).chain([0]).collect()
}

/// Puts the files themselves on the clipboard, so that they can be pasted into a chat, a mail or a folder.
pub fn copy_file(paths: &[PathBuf]) -> Result<()> {
    let fail = |e: windows::core::Error| Error::platform("Copying the file", e);
    let name = path_list(paths);
    let head = size_of::<DROPFILES>();
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, head + name.len() * 2).map_err(fail)?;
        let at = GlobalLock(memory).cast::<u8>();
        at.cast::<DROPFILES>().write(DROPFILES { pFiles: head as u32, fWide: true.into(), ..Default::default() });
        std::ptr::copy_nonoverlapping(name.as_ptr().cast::<u8>(), at.add(head), name.len() * 2);
        let _ = GlobalUnlock(memory);

        if let Err(e) = OpenClipboard(None) {
            let _ = GlobalFree(Some(memory));
            return Err(fail(e));
        }
        let _ = EmptyClipboard();
        // On success the clipboard owns the memory.
        let stored = SetClipboardData(CF_HDROP.0.into(), Some(HANDLE(memory.0)));
        if stored.is_err() {
            let _ = GlobalFree(Some(memory));
        }
        // Tells the paste target to copy rather than move.
        if let Ok(effect) = GlobalAlloc(GMEM_MOVEABLE, 4) {
            GlobalLock(effect).cast::<u32>().write(1);
            let _ = GlobalUnlock(effect);
            let format = RegisterClipboardFormatW(w!("Preferred DropEffect"));
            if SetClipboardData(format, Some(HANDLE(effect.0))).is_err() {
                let _ = GlobalFree(Some(HGLOBAL(effect.0)));
            }
        }
        let _ = CloseClipboard();
        stored.map(|_| ()).map_err(fail)
    }
}

/// Makes a tool window of the application invisible to screen capture, absent from the taskbar and
/// unable to take the keyboard focus from the recorded program. `window` is the native handle.
pub fn float_window(window: u64) -> Result<()> {
    let hwnd = HWND(window as _);
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let wanted = (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW).0 as isize;
        // Idempotent: the toolkit rewrites the style whenever its window flags change, so callers repeat this.
        if style & wanted != wanted {
            // Hidden while the style changes, or the taskbar keeps showing it.
            let _ = ShowWindow(hwnd, SW_HIDE);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | wanted);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
    }
    set_capturable(window, false)
}

/// The application's windows can be kept out of the recording (Windows 10 version 2004 and later).
pub fn can_hide_windows() -> bool {
    true
}

/// Whether screen capture, and so a recording or a screenshot, contains the window.
pub fn set_capturable(window: u64, capturable: bool) -> Result<()> {
    let affinity = if capturable { WDA_NONE } else { WDA_EXCLUDEFROMCAPTURE };
    unsafe { SetWindowDisplayAffinity(HWND(window as _), affinity) }
        .map_err(|e| Error::Unsupported(format!("hiding a window from capture needs Windows 10 version 2004 ({e})")))
}

/// Keeps the computer and its display awake until dropped, on the thread that asked for it.
pub struct Awake;

pub fn keep_awake() -> Awake {
    unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED) };
    Awake
}

impl Drop for Awake {
    fn drop(&mut self) {
        unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    }
}

/// Windows closes the windows first, which ends the event loop. A forced end leaves a file that the next start repairs.
pub fn on_quit(_: impl Fn() + 'static) {}

/// Whether this is the only running instance of the application. If another one runs, its window titled `title`
/// comes to the front and the result is false. The system releases the claim when the process ends.
pub fn single_instance(title: &str) -> bool {
    let claimed = unsafe { CreateMutexW(None, false, w!("Local\\OPR")) };
    if claimed.is_err() || unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
        return true;
    }
    let own = app_name(unsafe { GetCurrentProcessId() });
    // Not any window of that name: a folder called OPR has one in the file manager.
    if let Some(other) = windows().ok().and_then(|all| all.into_iter().find(|w| w.title == title && w.app == own)) {
        let hwnd = HWND(other.id as _);
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(hwnd);
        }
    }
    false
}

/// Fails with the missing file if this edition of Windows lacks the Media Foundation libraries,
/// which the application loads on demand, so that it can still start and explain.
pub fn check_media() -> Result<()> {
    for dll in [w!("mfplat.dll"), w!("mf.dll"), w!("mfreadwrite.dll")] {
        unsafe { LoadLibraryW(dll) }
            .map_err(|_| Error::Unsupported("this edition of Windows lacks the Media Feature Pack".into()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_file_is_in_the_clipboard_list() {
        let list = path_list(&["a.mp4".into(), "a (2).mp4".into()]);
        let text: Vec<u16> = "a.mp4\0a (2).mp4\0\0".encode_utf16().collect();
        assert_eq!(list, text);
    }

    #[test]
    fn the_computer_stays_awake_until_the_guard_is_dropped() {
        // The call answers with the state before it.
        let state = || unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
        let awake = keep_awake();
        assert_eq!(state(), ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED);
        unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
        drop(awake);
        assert_eq!(state(), ES_CONTINUOUS);
    }
}
