//! What can be recorded: displays and windows, where they are, and a still picture of a display.

use crate::{
    Error, Result,
    frame::{Image, Rect},
    platform::{Display, Source, Window, guard, locate},
    pointer::{LEFT, RIGHT},
};
use std::{collections::HashMap, mem, ptr, slice};
use windows::{
    Win32::{
        Devices::Display::*,
        Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT, WPARAM},
        Graphics::{
            Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
            Gdi::*,
        },
        Storage::{
            FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW},
            Xps::{PRINT_WINDOW_FLAGS, PrintWindow},
        },
        System::Threading::{
            GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
        UI::{
            HiDpi::*,
            Input::KeyboardAndMouse::{GetAsyncKeyState, VIRTUAL_KEY, VK_LBUTTON, VK_RBUTTON},
            WindowsAndMessaging::*,
        },
    },
    core::{BOOL, HSTRING, PCWSTR, PWSTR, w},
};

/// Makes the calling thread report physical pixels for as long as it lives, whatever the process
/// manifest says; windows and monitors are otherwise scaled to a fake resolution.
pub(super) struct Physical(DPI_AWARENESS_CONTEXT);

impl Physical {
    pub(super) fn enter() -> Self {
        Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
    }
}

impl Drop for Physical {
    fn drop(&mut self) {
        unsafe { SetThreadDpiAwarenessContext(self.0) };
    }
}

/// The monitor's scale: its DPI over 96.
pub(super) fn monitor_scale(monitor: HMONITOR) -> f32 {
    let _physical = Physical::enter();
    let (mut dpi, mut _y) = (96, 0);
    let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut _y) };
    dpi as f32 / 96.0
}

pub fn displays() -> Result<Vec<Display>> {
    let _physical = Physical::enter();
    let names = friendly_names();
    let mut displays = Vec::new();
    for (i, (monitor, info)) in monitors()?.into_iter().enumerate() {
        let id = utf16(&info.szDevice);
        displays.push(Display {
            name: names.get(&id).cloned().unwrap_or_else(|| format!("Display {}", i + 1)),
            id,
            rect: rect(info.monitorInfo.rcMonitor),
            scale: monitor_scale(monitor),
            primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
        });
    }
    displays.sort_by_key(|d| !d.primary);
    Ok(displays)
}

/// Windows a user would call open: on screen, titled, not hidden on another virtual desktop.
pub fn windows() -> Result<Vec<Window>> {
    let mut handles: Vec<HWND> = Vec::new();
    unsafe extern "system" fn collect(hwnd: HWND, handles: LPARAM) -> BOOL {
        unsafe { (*(handles.0 as *mut Vec<HWND>)).push(hwnd) };
        true.into()
    }
    unsafe { EnumWindows(Some(collect), LPARAM(&mut handles as *mut _ as isize)) }
        .map_err(|e| Error::platform("Listing windows", e))?;

    let (_physical, own) = (Physical::enter(), unsafe { GetCurrentProcessId() });
    let mut apps = HashMap::new();
    let mut windows = Vec::new();
    for hwnd in handles {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        let mut cloaked = 0u32;
        let _ = unsafe { DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloaked as *mut _ as _, 4) };
        if !may_see(hwnd) {
            continue; // before its title is read
        }
        let (mut title, class) = ([0; 512], class_of(hwnd));
        unsafe { GetWindowTextW(hwnd, &mut title) };
        let title = utf16(&title);
        let tool = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32 & WS_EX_TOOLWINDOW.0 != 0;
        if pid == own
            || cloaked != 0
            || tool
            || title.is_empty()
            || class == "Progman" // the desktop itself
            || !unsafe { IsWindowVisible(hwnd) }.as_bool()
            || frame_bounds(hwnd).is_none_or(|r| r.w == 0 || r.h == 0)
        {
            continue;
        }
        let app = apps.entry(pid).or_insert_with(|| app_name(pid)).clone();
        windows.push(Window { id: hwnd.0 as u64, title, app });
    }
    Ok(windows)
}

/// Whether this build may look at the window (platform/guard.rs).
pub(super) fn may_see(hwnd: HWND) -> bool {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    guard::window(pid, || class_of(hwnd))
}

fn class_of(hwnd: HWND) -> String {
    let mut class = [0; 64];
    unsafe { GetClassNameW(hwnd, &mut class) };
    utf16(&class)
}

/// Where the source is now on the virtual desktop, in physical pixels; `None` when it is
/// minimised, hidden or gone.
pub fn source_rect(source: &Source) -> Option<Rect> {
    let _physical = Physical::enter();
    let window = |id| {
        let hwnd = HWND(id as _);
        let gone = !unsafe { IsWindow(Some(hwnd)) }.as_bool()
            || unsafe { IsIconic(hwnd) }.as_bool()
            || !unsafe { IsWindowVisible(hwnd) }.as_bool();
        if gone { None } else { frame_bounds(hwnd).filter(|r| r.w > 0 && r.h > 0) }
    };
    locate(source, display_rect, window)
}

/// The pointer on the virtual desktop in physical pixels, and the buttons held ([`crate::pointer`]).
pub fn pointer() -> Option<(i32, i32, u8)> {
    if !guard::screen() {
        return None;
    }
    let _physical = Physical::enter();
    let mut at = POINT::default();
    unsafe { GetCursorPos(&mut at) }.ok()?;
    let held = |key: VIRTUAL_KEY| unsafe { GetAsyncKeyState(key.0.into()) } < 0;
    // GetAsyncKeyState reads the physical buttons; the user may have swapped them.
    let (left, right) = (held(VK_LBUTTON), held(VK_RBUTTON));
    let (left, right) = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0 { (right, left) } else { (left, right) };
    Some((at.x, at.y, if left { LEFT } else { 0 } | if right { RIGHT } else { 0 }))
}

/// An opaque copy of the display as it looks now.
pub fn screenshot(display: &str) -> Result<Image> {
    if !guard::screen() {
        return Err(guard::refused());
    }
    let _physical = Physical::enter();
    let fail = |e| Error::platform("Capturing the screen", e);
    let rect = display_rect(display).ok_or(Error::SourceClosed)?;
    let screen = unsafe { CreateDCW(w!("DISPLAY"), &HSTRING::from(display), PCWSTR::null(), None) };
    if screen.is_invalid() {
        return Err(Error::SourceClosed);
    }
    let mut copy = Dib::new(rect.w, rect.h)?;
    // CAPTUREBLT includes layered windows; the camera bubble opts out of capture by itself.
    let blit = unsafe { BitBlt(copy.dc, 0, 0, rect.w as i32, rect.h as i32, Some(screen), 0, 0, SRCCOPY | CAPTUREBLT) };
    let _ = unsafe { DeleteDC(screen) };
    blit.map_err(fail)?;
    let mut data = copy.pixels().to_vec();
    data.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 255); // GDI leaves alpha at zero
    Ok(Image { w: rect.w, h: rect.h, data })
}

/// One picture of the window alone, whatever covers it: what a recording of it shows. A crop of the desktop
/// would show the windows in front of it too. The compositor draws the window's own content into a bitmap, with
/// no Direct3D device in this process (a capture session for one picture left about 50 MB behind).
pub fn window_picture(id: u64) -> Result<Image> {
    let _physical = Physical::enter();
    let hwnd = HWND(id as _);
    if !may_see(hwnd) {
        return Err(guard::refused());
    }
    if unsafe { IsIconic(hwnd) }.as_bool() {
        return Err(Error::Unsupported("the window is minimised".into()));
    }
    // A window that does not answer would hold this thread for as long.
    if unsafe { IsHungAppWindow(hwnd) }.as_bool() {
        return Err(Error::Unsupported("the window does not answer".into()));
    }
    let mut affinity = 0;
    if unsafe { GetWindowDisplayAffinity(hwnd, &mut affinity) }.is_ok() && affinity != WDA_NONE.0 {
        return Err(Error::Unsupported("the window does not allow pictures of it".into()));
    }
    let frame = frame_bounds(hwnd).filter(|r| r.w > 0 && r.h > 0).ok_or(Error::SourceClosed)?;
    let mut outer = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut outer) }.map_err(|e| Error::platform("Capturing the window", e))?;
    let outer = rect(outer);
    let mut copy = Dib::new(outer.w, outer.h)?;
    if !unsafe { PrintWindow(hwnd, copy.dc, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)) }.as_bool() {
        return Err(Error::Unsupported("the window gave no picture".into()));
    }
    // The window's rectangle includes its invisible resize borders; a recording starts at the visible frame.
    let (dx, dy) =
        ((frame.x - outer.x).clamp(0, outer.w as i32) as u32, (frame.y - outer.y).clamp(0, outer.h as i32) as u32);
    let (w, h) = (frame.w.min(outer.w - dx), frame.h.min(outer.h - dy));
    let (stride, row) = (outer.w as usize * 4, w as usize * 4);
    let pixels = copy.pixels();
    let mut data = Vec::with_capacity(row * h as usize);
    for y in dy as usize..(dy + h) as usize {
        data.extend_from_slice(&pixels[y * stride + dx as usize * 4..][..row]);
    }
    data.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 255); // GDI leaves alpha at zero
    Ok(Image { w, h, data })
}

/// The icon of the window, or of its class, as premultiplied BGRA; `None` if it has none or does not answer.
pub fn window_icon(id: u64) -> Option<Image> {
    const SIDE: u32 = 32;
    let hwnd = HWND(id as _);
    if !may_see(hwnd) {
        return None;
    }
    let ask = |kind: u32| {
        let mut icon = 0;
        let (kind, wait) = (WPARAM(kind as usize), SMTO_ABORTIFHUNG);
        unsafe { SendMessageTimeoutW(hwnd, WM_GETICON, kind, LPARAM(0), wait, 100, Some(&mut icon)) };
        Some(icon).filter(|&i| i != 0)
    };
    let class = |index| Some(unsafe { GetClassLongPtrW(hwnd, index) }).filter(|&i| i != 0);
    let icon =
        ask(ICON_BIG).or_else(|| class(GCLP_HICON)).or_else(|| ask(ICON_SMALL2)).or_else(|| class(GCLP_HICONSM))?;
    let mut copy = Dib::new(SIDE, SIDE).ok()?;
    let side = SIDE as i32;
    unsafe { DrawIconEx(copy.dc, 0, 0, HICON(icon as _), side, side, 0, None, DI_NORMAL) }.ok()?;
    let _ = unsafe { GdiFlush() };
    let mut data = copy.pixels().to_vec();
    let pixels = data.as_chunks_mut::<4>().0;
    // Old icons have a mask instead of an alpha channel.
    if pixels.iter().all(|p| p[3] == 0) {
        pixels.iter_mut().filter(|p| p[..3] != [0; 3]).for_each(|p| p[3] = 255);
    }
    Some(Image { w: SIDE, h: SIDE, data })
}

/// A top-down 32-bit bitmap in memory, for GDI to draw into and for the layered window to show.
pub(super) struct Dib {
    pub(super) dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut u8,
    w: u32,
    h: u32,
}

impl Dib {
    pub(super) fn new(w: u32, h: u32) -> Result<Self> {
        let fail = |e| Error::platform("Creating a bitmap", e);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = ptr::null_mut();
        let bitmap = unsafe { CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0) }.map_err(fail)?;
        let dc = unsafe { CreateCompatibleDC(None) };
        let previous = unsafe { SelectObject(dc, bitmap.into()) };
        Ok(Self { dc, bitmap, previous, bits: bits.cast(), w, h })
    }

    pub(super) fn size(&self) -> (u32, u32) {
        (self.w, self.h)
    }

    pub(super) fn pixels(&mut self) -> &mut [u8] {
        // SAFETY: the section is w * h * 4 bytes and lives as long as `self`.
        unsafe { slice::from_raw_parts_mut(self.bits, self.w as usize * self.h as usize * 4) }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

fn monitors() -> Result<Vec<(HMONITOR, MONITORINFOEXW)>> {
    let mut handles: Vec<HMONITOR> = Vec::new();
    unsafe extern "system" fn collect(m: HMONITOR, _: HDC, _: *mut RECT, handles: LPARAM) -> BOOL {
        unsafe { (*(handles.0 as *mut Vec<HMONITOR>)).push(m) };
        true.into()
    }
    unsafe { EnumDisplayMonitors(None, None, Some(collect), LPARAM(&mut handles as *mut _ as isize)) }
        .ok()
        .map_err(|e| Error::platform("Listing displays", e))?;
    let mut monitors = Vec::new();
    for m in handles {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = mem::size_of::<MONITORINFOEXW>() as u32;
        if unsafe { GetMonitorInfoW(m, &mut info as *mut _ as _) }.as_bool() {
            monitors.push((m, info));
        }
    }
    Ok(monitors)
}

fn display_rect(id: &str) -> Option<Rect> {
    monitors().ok()?.into_iter().find(|(_, i)| utf16(&i.szDevice) == id).map(|(_, i)| rect(i.monitorInfo.rcMonitor))
}

/// Monitor names by GDI device name; unnamed external monitors are missing.
fn friendly_names() -> HashMap<String, String> {
    let (mut paths, mut modes) = (0, 0);
    if unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes) } != Default::default() {
        return HashMap::new();
    }
    let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
    let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
    let (mut n_paths, mut n_modes) = (paths.len() as u32, modes.len() as u32);
    let queried = unsafe {
        QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut n_paths,
            paths.as_mut_ptr(),
            &mut n_modes,
            modes.as_mut_ptr(),
            None,
        )
    };
    if queried != Default::default() {
        return HashMap::new();
    }
    let header = |kind, size, adapter, id| DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: kind,
        size: size as u32,
        adapterId: adapter,
        id,
    };
    paths[..n_paths as usize]
        .iter()
        .filter_map(|p| {
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            source.header = header(
                DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                mem::size_of_val(&source),
                p.sourceInfo.adapterId,
                p.sourceInfo.id,
            );
            let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
            target.header = header(
                DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                mem::size_of_val(&target),
                p.targetInfo.adapterId,
                p.targetInfo.id,
            );
            let ok = |h: *mut DISPLAYCONFIG_DEVICE_INFO_HEADER| unsafe { DisplayConfigGetDeviceInfo(h) } == 0;
            let (ok_source, ok_target) = (ok(&mut source.header), ok(&mut target.header));
            let mut name = utf16(&target.monitorFriendlyDeviceName);
            if name.is_empty() && target.outputTechnology == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL {
                name = "Built-in display".into(); // laptop panels carry no name in their EDID
            }
            (ok_source && ok_target && !name.is_empty()).then(|| (utf16(&source.viewGdiDeviceName), name))
        })
        .collect()
}

/// The visible frame, without the invisible resize border Windows 10 and 11 add around windows.
fn frame_bounds(hwnd: HWND) -> Option<Rect> {
    let mut r = RECT::default();
    unsafe {
        DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as _, mem::size_of::<RECT>() as u32)
    }
    .ok()?;
    Some(rect(r))
}

fn rect(r: RECT) -> Rect {
    Rect { x: r.left, y: r.top, w: (r.right - r.left) as u32, h: (r.bottom - r.top) as u32 }
}

fn utf16(text: &[u16]) -> String {
    String::from_utf16_lossy(&text[..text.iter().position(|&c| c == 0).unwrap_or(text.len())])
}

/// The description in the executable's version resource, else the file name without extension.
pub(super) fn app_name(pid: u32) -> String {
    let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else {
        return String::new();
    };
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    let found = unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len) };
    let _ = unsafe { CloseHandle(process) };
    if found.is_err() {
        return String::new();
    }
    let path = String::from_utf16_lossy(&path[..len as usize]);
    description(&path)
        .or_else(|| std::path::Path::new(&path).file_stem().map(|s| s.to_string_lossy().into_owned()))
        .unwrap_or_default()
}

fn description(path: &str) -> Option<String> {
    let path = HSTRING::from(path);
    let size = unsafe { GetFileVersionInfoSizeW(&path, None) };
    let mut block = vec![0u8; size as usize];
    unsafe { GetFileVersionInfoW(&path, None, size, block.as_mut_ptr().cast()) }.ok()?;
    let query = |sub: &HSTRING| {
        let (mut data, mut len) = (ptr::null_mut(), 0);
        unsafe { VerQueryValueW(block.as_ptr().cast(), sub, &mut data, &mut len) }
            .as_bool()
            .then_some((data as *const u16, len as usize))
    };
    // The first listed language and code page, as Explorer shows it.
    let (translation, _) = query(&HSTRING::from("\\VarFileInfo\\Translation"))?;
    let [lang, page] = unsafe { *(translation as *const [u16; 2]) };
    let (text, len) = query(&HSTRING::from(format!("\\StringFileInfo\\{lang:04x}{page:04x}\\FileDescription")))?;
    let text = utf16(unsafe { slice::from_raw_parts(text, len) });
    (!text.trim().is_empty()).then(|| text.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::LRESULT;

    #[test]
    fn primary_display_is_first_and_in_physical_pixels() {
        let displays = displays().unwrap();
        let primary = &displays[0];
        assert!(primary.primary && primary.rect.w >= 640 && primary.scale >= 1.0, "{displays:?}");
        assert_eq!(displays.iter().filter(|d| d.primary).count(), 1);
        // The test process is DPI-unaware; sizes must still be physical (and so not 1536x864 at 125%).
        assert!(primary.rect.w as f32 / primary.scale >= 640.0);
        assert_eq!(source_rect(&Source::Display(primary.id.clone())), Some(primary.rect));
    }

    #[test]
    fn screenshot_is_the_size_of_the_display_and_opaque() {
        if !crate::platform::real_devices() {
            return eprintln!("skipped: a picture of this display needs OPR_TEST_DEVICES=1");
        }
        let display = &displays().unwrap()[0];
        let image = screenshot(&display.id).unwrap();
        assert_eq!((image.w, image.h), (display.rect.w, display.rect.h));
        assert!(image.data.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
        assert!(matches!(screenshot("\\\\.\\NOPE"), Err(Error::SourceClosed)));
    }

    #[test]
    fn region_is_relative_to_its_display_and_a_missing_window_has_no_rect() {
        let display = &displays().unwrap()[0];
        let r = Rect { x: 10, y: 20, w: 30, h: 40 };
        let moved = source_rect(&Source::Region(display.id.clone(), r)).unwrap();
        assert_eq!((moved.x, moved.y, moved.w, moved.h), (display.rect.x + 10, display.rect.y + 20, 30, 40));
        assert_eq!(source_rect(&Source::Window(0xDEAD_BEEF)), None);
    }

    #[test]
    fn a_window_has_its_icon_and_one_that_refuses_pictures_gives_none() {
        // A window of this test that is never shown.
        let icon = unsafe { LoadIconW(None, IDI_INFORMATION) }.unwrap();
        let (class, zero) = (w!("OPR icon test"), Default::default());
        let window = unsafe {
            RegisterClassW(&WNDCLASSW {
                lpszClassName: class,
                lpfnWndProc: Some(answer),
                hIcon: icon,
                ..Default::default()
            });
            CreateWindowExW(zero, class, w!("icon"), WS_POPUP, 0, 0, 64, 48, None, None, None, None).unwrap()
        };
        unsafe extern "system" fn answer(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            unsafe { DefWindowProcW(hwnd, msg, w, l) }
        }
        let id = window.0 as u64;
        let picture = window_icon(id).unwrap();
        let alpha = |x: usize, y: usize| picture.data[(y * 32 + x) * 4 + 3];
        assert_eq!((picture.w, picture.h, alpha(0, 0), alpha(16, 16) > 250), (32, 32, 0, true), "a round sign");
        assert!(window_icon(0xDEAD_BEEF).is_none());

        unsafe { SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE) }.unwrap();
        assert!(matches!(window_picture(id), Err(Error::Unsupported(_))));
        unsafe { DestroyWindow(window) }.unwrap();
    }

    /// Only on a CI machine: were the guard broken, this would read the windows of whoever ran it.
    #[cfg(feature = "test-devices")]
    #[test]
    fn the_driven_application_sees_no_window_of_anybody_else_on_windows() {
        if std::env::var_os("GITHUB_ACTIONS").is_none() {
            return eprintln!("skipped: runs on a CI machine");
        }
        let theirs = unsafe { GetDesktopWindow() };
        assert!(!may_see(theirs) && window_icon(theirs.0 as u64).is_none());
        assert!(window_picture(theirs.0 as u64).is_err() && screenshot(&displays().unwrap()[0].id).is_err());
        assert!(windows().unwrap().is_empty() && pointer().is_none());
    }

    #[test]
    fn listed_windows_have_titles_and_rects() {
        // A desktop session always has Explorer or a terminal; skip on a headless runner.
        let windows = windows().unwrap();
        for w in &windows {
            assert!(!w.title.is_empty());
            assert!(source_rect(&Source::Window(w.id)).is_none_or(|r| r.w > 0));
        }
    }
}
