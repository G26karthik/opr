//! The floating camera bubble: a layered window that can be dragged and that the screen capture does not see.

use super::sources::{Dib, Physical};
use crate::{
    Error, Result,
    camera::{CameraLayout, CameraRenderer},
    frame::{Layer, Rect},
    preview::{drag, toggle_large, zoom},
    video::{Camera, CameraFrame},
};
use std::{
    sync::{Arc, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM},
        Graphics::Gdi::{AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture, SetCapture, VK_MENU},
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

/// How often the camera is looked at; the thread sleeps in between.
const FRAME_POLL: u32 = 16;
/// How often the recorded area is looked at, so the bubble follows a moving window.
const AREA_POLL: Duration = Duration::from_millis(250);

/// The camera picture in a bubble above the recorded area, which the user drags, resizes and
/// toggles with the mouse. Every change reaches `changed` and so the recording. Dropping closes it.
pub struct Preview {
    layouts: Option<mpsc::Sender<CameraLayout>>,
    thread: Option<JoinHandle<()>>,
}

impl Preview {
    /// `area` is the recorded region on the desktop in physical pixels, polled a few times per
    /// second; the bubble hides while it returns `None`. Fails with `Unsupported` where Windows
    /// cannot keep the bubble out of the recording (before Windows 10 version 2004).
    pub fn open(
        camera: Arc<dyn Camera>,
        layout: CameraLayout,
        area: Box<dyn Fn() -> Option<Rect> + Send>,
        changed: Box<dyn Fn(CameraLayout) + Send>,
    ) -> Result<Self> {
        let (layouts, incoming) = mpsc::channel();
        let (ready, opened) = mpsc::sync_channel(1);
        let thread = thread::Builder::new().name("camera preview".into()).spawn(move || {
            let _physical = Physical::enter();
            match Bubble::new(camera, layout, area, changed, incoming) {
                Ok(mut bubble) => {
                    let _ = ready.send(Ok(()));
                    bubble.run();
                }
                Err(e) => {
                    let _ = ready.send(Err(e));
                }
            }
        })?;
        let preview = Self { layouts: Some(layouts), thread: Some(thread) };
        opened
            .recv()
            .unwrap_or_else(|_| Err(Error::platform("Opening the camera preview", "the window thread ended")))?;
        Ok(preview)
    }

    /// Adopts a layout chosen elsewhere, e.g. in the settings; it does not call `changed`.
    pub fn set_layout(&self, layout: CameraLayout) {
        if let Some(layouts) = &self.layouts {
            let _ = layouts.send(layout);
        }
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.layouts = None; // the thread sees the closed channel within one poll
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Bubble {
    hwnd: HWND,
    camera: Arc<dyn Camera>,
    area: Box<dyn Fn() -> Option<Rect> + Send>,
    changed: Box<dyn Fn(CameraLayout) + Send>,
    incoming: mpsc::Receiver<CameraLayout>,
    layout: CameraLayout,
    /// The recorded region as of the last poll.
    region: Option<Rect>,
    polled: Instant,
    renderer: CameraRenderer,
    frame: Option<(u64, Arc<CameraFrame>)>,
    /// The layout or the region changed since the sprite was drawn.
    stale: bool,
    sprite: Option<Dib>,
    /// Top left of the window on the desktop.
    at: (i32, i32),
    shown: bool,
    /// Where in the bubble the mouse button went down, while dragging.
    grab: Option<(i32, i32)>,
    /// The size to return to after a double click enlarged the bubble.
    restore: Option<f32>,
}

impl Bubble {
    fn new(
        camera: Arc<dyn Camera>,
        layout: CameraLayout,
        area: Box<dyn Fn() -> Option<Rect> + Send>,
        changed: Box<dyn Fn(CameraLayout) + Send>,
        incoming: mpsc::Receiver<CameraLayout>,
    ) -> Result<Self> {
        let fail = |e| Error::platform("Creating the camera preview", e);
        let mut renderer = CameraRenderer::new((1, 1));
        renderer.set_layout(&layout)?;
        let hwnd = create_window().map_err(fail)?;
        // Without this the recording would contain the bubble twice: as the sprite and as a window.
        if let Err(e) = unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) } {
            let _ = unsafe { DestroyWindow(hwnd) };
            return Err(Error::Unsupported(format!(
                "the camera preview cannot be hidden from the recording before Windows 10 version 2004 ({e})"
            )));
        }
        Ok(Self {
            hwnd,
            camera,
            area,
            changed,
            incoming,
            layout,
            region: None,
            polled: Instant::now().checked_sub(AREA_POLL).unwrap_or_else(Instant::now),
            renderer,
            frame: None,
            stale: true,
            sprite: None,
            at: (0, 0),
            shown: false,
            grab: None,
            restore: None,
        })
    }

    fn run(&mut self) {
        loop {
            unsafe { MsgWaitForMultipleObjects(None, false, FRAME_POLL, QS_ALLINPUT) };
            let mut msg = MSG::default();
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                if !self.mouse(&msg) {
                    unsafe {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
            }
            loop {
                match self.incoming.try_recv() {
                    Ok(layout) => {
                        // A bad layout leaves the previous one in force, as in the recorder.
                        if self.renderer.set_layout(&layout).is_ok() {
                            self.layout = layout;
                            self.stale = true;
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => return,
                }
            }
            self.refresh();
        }
    }

    /// Looks at the recorded area and the camera and redraws what changed.
    fn refresh(&mut self) {
        if self.grab.is_none() && self.polled.elapsed() >= AREA_POLL {
            self.polled = Instant::now();
            let region = (self.area)();
            if region != self.region {
                if let Some(r) = region.filter(|r| self.region.is_none_or(|old| (old.w, old.h) != (r.w, r.h))) {
                    self.renderer = CameraRenderer::new((r.w, r.h));
                    let _ = self.renderer.set_layout(&self.layout);
                }
                self.region = region;
                self.stale = true;
            }
        }
        let latest = self.camera.latest();
        let fresh = latest.as_ref().map(|l| l.0) != self.frame.as_ref().map(|f| f.0);
        if !fresh && !self.stale {
            return;
        }
        self.frame = latest;
        self.stale = false;
        let layer = self.region.zip(self.frame.as_ref()).and_then(|(_, (_, f))| self.renderer.render(&f.view()));
        match layer {
            Some(layer) => self.show(&layer),
            None => self.hide(),
        }
    }

    fn show(&mut self, layer: &Layer) {
        let Some(region) = self.region else { return };
        let (w, h) = (layer.image.w, layer.image.h);
        if self.sprite.as_ref().is_none_or(|s| s.size() != (w, h)) {
            match Dib::new(w, h) {
                Ok(dib) => self.sprite = Some(dib),
                Err(_) => return,
            }
        }
        let Some(sprite) = &mut self.sprite else { return };
        sprite.pixels().copy_from_slice(&layer.image.data);
        self.at = (region.x + layer.x, region.y + layer.y);
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
            ..Default::default()
        };
        let _ = unsafe {
            UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&POINT { x: self.at.0, y: self.at.1 }),
                Some(&SIZE { cx: w as i32, cy: h as i32 }),
                Some(sprite.dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
        };
        if !self.shown {
            self.shown = true;
            let _ = unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
        }
    }

    fn hide(&mut self) {
        if self.shown {
            self.shown = false;
            let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        }
    }

    /// Handles the mouse messages of the bubble; false for anything else.
    fn mouse(&mut self, msg: &MSG) -> bool {
        if msg.hwnd != self.hwnd {
            return false;
        }
        let (x, y) = (msg.lParam.0 as i16 as i32, (msg.lParam.0 >> 16) as i16 as i32);
        match msg.message {
            WM_LBUTTONDOWN => {
                self.grab = Some((x, y));
                unsafe { SetCapture(self.hwnd) };
            }
            WM_MOUSEMOVE => {
                if let Some(grab) = self.grab {
                    self.drag_to((self.at.0 + x - grab.0, self.at.1 + y - grab.1));
                }
            }
            WM_LBUTTONUP => {
                self.grab = None;
                let _ = unsafe { ReleaseCapture() };
            }
            WM_LBUTTONDBLCLK => self.edit(toggle_large),
            WM_MOUSEWHEEL => {
                let notches = (msg.wParam.0 >> 16) as i16 as f32 / 120.0;
                self.edit(|layout, _, _| zoom(layout, notches));
            }
            _ => return false,
        }
        true
    }

    /// Moves the window with the mouse at once and the layout, and so the recording, after it.
    fn drag_to(&mut self, top_left: (i32, i32)) {
        let (Some(region), Some(sprite)) = (self.region, &self.sprite) else { return };
        let (w, h) = sprite.size();
        let center = ((top_left.0 - region.x) as f32 + w as f32 / 2.0, (top_left.1 - region.y) as f32 + h as f32 / 2.0);
        let snap = unsafe { GetKeyState(VK_MENU.0 as i32) } >= 0; // Alt turns the snapping off
        drag(&mut self.layout, (region.w, region.h), (w, h), center, snap);
        self.at = (
            region.x + (self.layout.center.0 * region.w as f32 - w as f32 / 2.0).round() as i32,
            region.y + (self.layout.center.1 * region.h as f32 - h as f32 / 2.0).round() as i32,
        );
        let _ = unsafe {
            SetWindowPos(self.hwnd, None, self.at.0, self.at.1, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE)
        };
        self.notify();
    }

    fn edit(&mut self, change: impl FnOnce(&mut CameraLayout, (u32, u32), &mut Option<f32>)) {
        let Some(region) = self.region else { return };
        change(&mut self.layout, (region.w, region.h), &mut self.restore);
        self.notify();
    }

    fn notify(&mut self) {
        // Moving only shifts the cached sprite; resizing redraws it.
        let _ = self.renderer.set_layout(&self.layout);
        self.stale = true;
        (self.changed)(self.layout.clone());
    }
}

impl Drop for Bubble {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}

fn create_window() -> windows::core::Result<HWND> {
    let instance = unsafe { GetModuleHandleW(None)? }.into();
    let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: CS_DBLCLKS,
        lpfnWndProc: Some(window_proc),
        hInstance: instance,
        hCursor: unsafe { LoadCursorW(None, IDC_SIZEALL)? },
        lpszClassName: w!("OprCameraBubble"),
        ..Default::default()
    };
    // Fails harmlessly when an earlier preview in this process registered the class already.
    unsafe { RegisterClassExW(&class) };
    unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("OprCameraBubble"),
            w!("OPR camera"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(instance),
            None,
        )
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::PixelFormat;
    use windows::Win32::{
        Foundation::RECT,
        UI::WindowsAndMessaging::{GetWindowDisplayAffinity, GetWindowRect, IsWindowVisible, PostMessageW},
    };

    const AREA: Rect = Rect { x: 100, y: 80, w: 800, h: 600 };

    struct Fixed(Arc<CameraFrame>);

    impl Camera for Fixed {
        fn latest(&self) -> Option<(u64, Arc<CameraFrame>)> {
            Some((1, self.0.clone()))
        }
    }

    fn window() -> Option<HWND> {
        unsafe { FindWindowW(w!("OprCameraBubble"), None) }.ok()
    }

    fn wait<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
        for _ in 0..200 {
            if let Some(v) = ready() {
                return v;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("timed out waiting for {what}");
    }

    fn until(what: &str, mut ready: impl FnMut() -> bool) {
        wait(what, || ready().then_some(()));
    }

    fn rect(hwnd: HWND) -> Rect {
        let mut r = RECT::default();
        unsafe { GetWindowRect(hwnd, &mut r) }.unwrap();
        Rect { x: r.left, y: r.top, w: (r.right - r.left) as u32, h: (r.bottom - r.top) as u32 }
    }

    fn post(hwnd: HWND, message: u32, wparam: usize, (x, y): (i32, i32)) {
        let lparam = LPARAM(((y as u16 as isize) << 16) | x as u16 as isize);
        unsafe { PostMessageW(Some(hwnd), message, WPARAM(wparam), lparam) }.unwrap();
    }

    fn near(a: i32, b: i32) -> bool {
        (a - b).abs() <= 1
    }

    #[test]
    fn follows_the_area_and_edits_the_layout_with_the_mouse() {
        let _physical = Physical::enter();
        let (w, h) = (640, 360);
        let frame = CameraFrame {
            format: PixelFormat::Nv12,
            w,
            h,
            stride: w as usize,
            data: vec![120; (w * h * 3 / 2) as usize],
        };
        let area = Arc::new(std::sync::Mutex::new(Some(AREA)));
        let (changes, changed) = mpsc::channel();
        let preview = {
            let area = area.clone();
            Preview::open(
                Arc::new(Fixed(Arc::new(frame))),
                CameraLayout::default(),
                Box::new(move || *area.lock().unwrap()),
                Box::new(move |layout| changes_send(&changes, layout)),
            )
        }
        .unwrap();
        let hwnd = wait("the bubble", || window().filter(|&h| unsafe { IsWindowVisible(h) }.as_bool()));
        let centre = |r: Rect| (r.x + r.w as i32 / 2 - AREA.x, r.y + r.h as i32 / 2 - AREA.y);
        let at = rect(hwnd);
        // 28% of 600 lines, centred at 89% and 81% of the area.
        assert_eq!((at.w, at.h), (168, 168));
        assert!(near(centre(at).0, 712) && near(centre(at).1, 486), "{at:?}");
        let mut affinity = 0;
        unsafe { GetWindowDisplayAffinity(hwnd, &mut affinity) }.unwrap();
        assert_eq!(affinity, WDA_EXCLUDEFROMCAPTURE.0);

        // Drag by (-300, -200): the window follows at once and the layout reaches the app.
        post(hwnd, WM_LBUTTONDOWN, 1, (50, 50));
        post(hwnd, WM_MOUSEMOVE, 1, (50 - 300, 50 - 200));
        let layout = changed.recv_timeout(Duration::from_secs(2)).unwrap();
        post(hwnd, WM_LBUTTONUP, 0, (0, 0));
        assert!(
            near((layout.center.0 * 800.0) as i32, 412) && near((layout.center.1 * 600.0) as i32, 286),
            "{layout:?}"
        );
        let moved = wait("the window to move", || Some(rect(hwnd)).filter(|r| r.x != at.x));
        assert!(near(centre(moved).0, 412) && near(centre(moved).1, 286), "{moved:?}");
        // The next redraw from the camera must keep it there.
        thread::sleep(Duration::from_millis(150));
        assert_eq!(rect(hwnd), moved);

        // One wheel notch up, then a double click.
        post(hwnd, WM_MOUSEWHEEL, 120 << 16, (0, 0));
        assert!((changed.recv_timeout(Duration::from_secs(2)).unwrap().size - 0.308).abs() < 1e-4);
        until("the larger sprite", || rect(hwnd).h == 185);
        post(hwnd, WM_LBUTTONDBLCLK, 1, (50, 50));
        assert_eq!(changed.recv_timeout(Duration::from_secs(2)).unwrap().size, 0.6);
        until("the large sprite", || rect(hwnd).h == 360);

        // A layout from the app takes effect without being reported back.
        preview.set_layout(CameraLayout { size: 0.2, ..CameraLayout::default() });
        until("the app's layout", || rect(hwnd).h == 120);
        assert!(changed.try_recv().is_err());

        // The window moves with the recorded area and hides when it is gone.
        *area.lock().unwrap() = Some(Rect { x: 0, y: 0, ..AREA });
        until("the bubble to follow", || rect(hwnd).x < 800);
        *area.lock().unwrap() = None;
        until("the bubble to hide", || !unsafe { IsWindowVisible(hwnd) }.as_bool());
        drop(preview);
        assert!(window().is_none());
    }

    fn changes_send(to: &mpsc::Sender<CameraLayout>, layout: CameraLayout) {
        let _ = to.send(layout);
    }
}
