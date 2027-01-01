//! A borderless topmost window that covers one display and shows BGRA frames through GDI.
//! Windows composes it like any other window, so the recorders see what a user would see.
use opr_bench::gfx::Rect;
use std::{
    ffi::c_void,
    ptr,
    sync::atomic::{AtomicIsize, Ordering::Relaxed},
};
use windows::{
    core::{w, BOOL},
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, TRUE, WPARAM},
        Graphics::{Dwm::DwmFlush, Gdi::*},
        System::{LibraryLoader::GetModuleHandleW, Power::*},
        UI::{
            HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
            Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
            WindowsAndMessaging::*,
        },
    },
};

/// The memory bitmap the window paints from, for WM_PAINT after the window was covered or moved.
static MEMORY_DC: AtomicIsize = AtomicIsize::new(0);

unsafe extern "system" fn procedure(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_SETCURSOR => {
            unsafe { SetCursor(None) }; // the cursor would be part of every recording
            LRESULT(1)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            unsafe {
                let dc = BeginPaint(hwnd, &mut paint);
                let r = paint.rcPaint;
                let _ = BitBlt(
                    dc,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    Some(HDC(MEMORY_DC.load(Relaxed) as *mut c_void)),
                    r.left,
                    r.top,
                    SRCCOPY,
                );
                let _ = EndPaint(hwnd, &paint);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

pub struct Window {
    hwnd: HWND,
    memory: HDC,
    bits: *mut u8,
    pub size: (i32, i32),
}

/// Physical pixel rectangle of the named display, or of the primary one.
fn find_display(name: Option<&str>) -> Result<RECT, String> {
    struct Search<'a>(Option<&'a str>, Option<RECT>);
    unsafe extern "system" fn visit(monitor: HMONITOR, _: HDC, _: *mut RECT, lparam: LPARAM) -> BOOL {
        let search = unsafe { &mut *(lparam.0 as *mut Search) };
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if unsafe { GetMonitorInfoW(monitor, (&raw mut info).cast()) }.as_bool() {
            let device = String::from_utf16_lossy(&info.szDevice).trim_end_matches('\0').to_string();
            let wanted = match search.0 {
                Some(name) => name.eq_ignore_ascii_case(&device),
                None => info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
            };
            if wanted {
                search.1 = Some(info.monitorInfo.rcMonitor);
            }
        }
        TRUE
    }
    let mut search = Search(name, None);
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(visit), LPARAM(&raw mut search as isize)) };
    search.1.ok_or_else(|| format!("display {} not found", name.unwrap_or("(primary)")))
}

impl Window {
    pub fn open(display: Option<&str>) -> Result<Self, String> {
        let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let rect = find_display(display)?;
        let size = (rect.right - rect.left, rect.bottom - rect.top);
        unsafe {
            let instance = GetModuleHandleW(None).map_err(|e| e.to_string())?;
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: instance.into(),
                lpszClassName: w!("opr_test_bench_play"),
                ..Default::default()
            };
            RegisterClassW(&class);
            // NOACTIVATE: a keystroke by the owner must not be typed into this window.
            let hwnd = CreateWindowExW(
                // The application has to list it, and Windows Server 2025 records only a window the taskbar lists too.
                WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_APPWINDOW,
                w!("opr_test_bench_play"),
                w!("opr-bench play"),
                WS_POPUP | WS_VISIBLE,
                rect.left,
                rect.top,
                size.0,
                size.1,
                None,
                None,
                Some(instance.into()),
                None,
            )
            .map_err(|e| e.to_string())?;
            let screen = GetDC(Some(hwnd));
            let memory = CreateCompatibleDC(Some(screen));
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size.0,
                biHeight: -size.1, // top-down
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = ptr::null_mut();
            let bitmap =
                CreateDIBSection(Some(screen), &info, DIB_RGB_COLORS, &mut bits, None, 0).map_err(|e| e.to_string())?;
            SelectObject(memory, bitmap.into());
            ReleaseDC(Some(hwnd), screen);
            MEMORY_DC.store(memory.0 as isize, Relaxed);
            // The display must stay on, or the recorders would capture a black screen.
            SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED);
            Ok(Self { hwnd, memory, bits: bits.cast(), size })
        }
    }

    /// Copies `area` of a full BGRA frame into the window.
    pub fn show(&mut self, frame: &[u8], area: Rect) {
        let area = area.clip(self.size.0, self.size.1);
        let stride = self.size.0 as usize * 4;
        assert!(frame.len() >= stride * self.size.1 as usize);
        for y in area.y..area.y + area.h {
            let at = y as usize * stride + area.x as usize * 4;
            // SAFETY: `bits` points to a size.0 x size.1 BGRA bitmap and `area` is clipped to it.
            unsafe { ptr::copy_nonoverlapping(frame[at..].as_ptr(), self.bits.add(at), area.w as usize * 4) };
        }
        unsafe {
            let dc = GetDC(Some(self.hwnd));
            let _ = BitBlt(dc, area.x, area.y, area.w, area.h, Some(self.memory), area.x, area.y, SRCCOPY);
            ReleaseDC(Some(self.hwnd), dc);
        }
    }

    pub fn pump(&self) {
        let mut message = MSG::default();
        while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}

/// Blocks until the desktop compositor has finished its next pass: the closest cheap answer to
/// "this frame is now on screen".
pub fn wait_for_compositor() {
    let _ = unsafe { DwmFlush() };
}

/// Tick count of the owner's last keyboard or mouse input.
pub fn last_input() -> u32 {
    let mut info = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    let _ = unsafe { GetLastInputInfo(&mut info) };
    info.dwTime
}
