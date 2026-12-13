//! The floating camera bubble: a transparent panel above the recorded area that the user drags, resizes and
//! toggles with the mouse, as on Windows. The recording leaves it out (`display_filter`, and the panel is marked as
//! not to be shared), so the camera is in the file once, composed.
//!
//! Everything that touches AppKit runs on the main thread, where the application opens the preview: a timer
//! draws the camera, the mouse events arrive at the view. A helper thread asks where the recorded area is,
//! because that can take a while for ScreenCaptureKit.

use crate::{
    Error, Result,
    camera::{CameraLayout, CameraRenderer},
    frame::{Image, Layer, Rect},
    platform::macos_logic::{from_appkit, placement, to_appkit},
    preview::{drag, toggle_large, zoom},
    video::{Camera, CameraFrame},
};
use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSEvent, NSEventModifierFlags, NSPanel, NSStatusWindowLevel, NSView, NSWindow,
    NSWindowCollectionBehavior, NSWindowSharingType, NSWindowStyleMask,
};
use objc2_core_foundation::{CFData, CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage, CGImageAlphaInfo,
    CGImageByteOrderInfo, kCGColorSpaceSRGB,
};
use objc2_foundation::{NSRunLoop, NSRunLoopCommonModes, NSTimer};
use std::{
    cell::RefCell,
    ptr::{self, NonNull},
    sync::{Arc, Mutex, PoisonError, mpsc},
    thread,
    time::Duration,
};

/// How often the camera is looked at; pictures are drawn only when there is a new one.
const FRAME_POLL: f64 = 1.0 / 60.0;
/// How often the recorded area is looked at, so the bubble follows a moving window.
const AREA_POLL: Duration = Duration::from_millis(250);
/// A trackpad reports points, a wheel notches; this many points count as one notch.
const POINTS_PER_NOTCH: f64 = 12.0;

/// The recorded area on the desktop in pixels, with what turns pixels into AppKit points.
#[derive(Clone, Copy, PartialEq)]
struct Placed {
    area: Rect,
    scale: f64,
    main: f64,
}

struct Bubble {
    camera: Arc<dyn Camera>,
    changed: Box<dyn Fn(CameraLayout) + Send>,
    /// The helper thread's latest answer.
    polled: Arc<Mutex<Option<Placed>>>,
    placed: Option<Placed>,
    layout: CameraLayout,
    renderer: CameraRenderer,
    frame: Option<(u64, Arc<CameraFrame>)>,
    /// The layout or the area changed since the sprite was drawn.
    stale: bool,
    /// The sprite on the panel, in desktop pixels; `None` while the panel is hidden.
    shown: Option<Rect>,
    /// Where in the panel the mouse button went down, in points, while dragging.
    grab: Option<(f64, f64)>,
    /// The size to return to after a double click enlarged the bubble.
    restore: Option<f32>,
}

impl Bubble {
    /// Looks at the area and the camera and redraws what changed.
    fn refresh(&mut self, panel: &NSWindow, view: &NSView) {
        if self.grab.is_none() {
            let placed = *self.polled.lock().unwrap_or_else(PoisonError::into_inner);
            if placed != self.placed {
                if let Some(p) =
                    placed.filter(|p| self.placed.is_none_or(|o| (o.area.w, o.area.h) != (p.area.w, p.area.h)))
                {
                    self.renderer = CameraRenderer::new((p.area.w, p.area.h));
                    let _ = self.renderer.set_layout(&self.layout);
                }
                self.placed = placed;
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
        let layer = self.frame.as_ref().and_then(|(_, f)| self.renderer.render(&f.view()));
        match (layer, self.placed) {
            (Some(layer), Some(placed)) => self.show(&layer, placed, panel, view),
            _ => self.hide(panel),
        }
    }

    fn show(&mut self, layer: &Layer, placed: Placed, panel: &NSWindow, view: &NSView) {
        let (w, h) = (layer.image.w, layer.image.h);
        let at = Rect { x: placed.area.x + layer.x, y: placed.area.y + layer.y, w, h };
        let (Some(image), Some(backing)) = (cg_image(&layer.image), view.layer()) else { return };
        // SAFETY: a layer shows a CGImage; this is the view's own layer, on the main thread.
        unsafe { backing.setContents(Some(image.as_ref())) };
        if self.shown != Some(at) {
            let (x, y) = to_appkit((at.x, at.y), (w, h), placed.scale, placed.main);
            panel.setFrame_display(
                CGRect::new(CGPoint::new(x, y), CGSize::new(w as f64 / placed.scale, h as f64 / placed.scale)),
                false,
            );
        }
        if self.shown.is_none() {
            panel.orderFrontRegardless();
        }
        self.shown = Some(at);
    }

    fn hide(&mut self, panel: &NSWindow) {
        if self.shown.take().is_some() {
            panel.orderOut(None);
        }
    }

    fn press(&mut self, panel: &NSWindow, clicks: isize) {
        let (mouse, origin) = (NSEvent::mouseLocation(), panel.frame().origin);
        self.grab = Some((mouse.x - origin.x, mouse.y - origin.y));
        if clicks == 2 {
            self.edit(toggle_large);
        }
    }

    /// Moves the bubble so that the panel's origin is where the mouse took it, snapped to the margins.
    fn drag_to(&mut self, origin: (f64, f64), snap: bool) {
        let (Some(p), Some(at)) = (self.placed, self.shown) else { return };
        let top_left = from_appkit(origin, (at.w, at.h), p.scale, p.main);
        let centre =
            (top_left.0 - p.area.x as f64 + at.w as f64 / 2.0, top_left.1 - p.area.y as f64 + at.h as f64 / 2.0);
        drag(&mut self.layout, (p.area.w, p.area.h), (at.w, at.h), (centre.0 as f32, centre.1 as f32), snap);
        self.notify();
    }

    fn edit(&mut self, change: impl FnOnce(&mut CameraLayout, (u32, u32), &mut Option<f32>)) {
        let Some(p) = self.placed else { return };
        change(&mut self.layout, (p.area.w, p.area.h), &mut self.restore);
        self.notify();
    }

    fn notify(&mut self) {
        let _ = self.renderer.set_layout(&self.layout);
        self.stale = true;
        (self.changed)(self.layout.clone());
    }
}

define_class!(
    /// Shows the sprite as the contents of its layer and turns the mouse into layout changes.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OprBubbleView"]
    #[ivars = RefCell<Bubble>]
    struct BubbleView;

    impl BubbleView {
        // The first click must move the bubble, not only wake the application.
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            self.with(|b, panel| b.press(panel, event.clickCount()));
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            let (mouse, snap) = (NSEvent::mouseLocation(), !event.modifierFlags().contains(NSEventModifierFlags::Option));
            self.with(|b, _| {
                if let Some((gx, gy)) = b.grab {
                    b.drag_to((mouse.x - gx, mouse.y - gy), snap);
                }
            });
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _: &NSEvent) {
            self.with(|b, _| b.grab = None);
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            let unit = if event.hasPreciseScrollingDeltas() { POINTS_PER_NOTCH } else { 1.0 };
            let notches = (event.scrollingDeltaY() / unit) as f32;
            self.with(|b, _| b.edit(|layout, _, _| zoom(layout, notches)));
        }
    }
);

impl BubbleView {
    fn new(mtm: MainThreadMarker, bubble: Bubble) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(RefCell::new(bubble));
        // SAFETY: NSView's designated initialiser.
        unsafe { msg_send![super(this), initWithFrame: CGRect::ZERO] }
    }

    /// Runs `change` on the bubble, then draws what it changed. The `changed` callback of the application only
    /// queues its work, so nothing comes back in while the bubble is borrowed.
    fn with(&self, change: impl FnOnce(&mut Bubble, &NSWindow)) {
        let Some(panel) = self.window() else { return };
        let mut bubble = self.ivars().borrow_mut();
        change(&mut bubble, &panel);
        bubble.refresh(&panel, self);
    }
}

/// The picture as a CGImage: premultiplied BGRA, which is what a little-endian ARGB word is.
fn cg_image(image: &Image) -> Option<CFRetained<CGImage>> {
    let (w, h) = (image.w as usize, image.h as usize);
    let provider = CGDataProvider::with_cf_data(Some(&CFData::from_bytes(&image.data)))?;
    // SAFETY: the constant is a valid colour space name.
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?;
    let info = CGBitmapInfo(CGImageByteOrderInfo::Order32Little.0 | CGImageAlphaInfo::PremultipliedFirst.0);
    // SAFETY: no decode array; the provider holds w * h * 4 bytes.
    unsafe {
        CGImage::new(
            w,
            h,
            8,
            32,
            w * 4,
            Some(&space),
            info,
            Some(&provider),
            ptr::null(),
            false,
            CGColorRenderingIntent::RenderingIntentDefault,
        )
    }
}

/// What the preview owns. AppKit objects are used and released on the main thread only.
struct Parts {
    view: Retained<BubbleView>,
    panel: Retained<NSPanel>,
    timer: Retained<NSTimer>,
    /// The helper thread ends when this is dropped.
    _stop: mpsc::Sender<()>,
}

// SAFETY: see the type's documentation; the preview hands it to the main queue to close.
unsafe impl Send for Parts {}

impl Parts {
    fn close(self) {
        self.timer.invalidate();
        self.panel.orderOut(None);
        self.panel.close();
    }
}

/// The camera picture in a bubble above the recorded area, which the user drags, resizes and toggles with the mouse.
/// Every change reaches `changed` and so the recording. Dropping closes it.
pub struct Preview(Option<Parts>);

impl Preview {
    /// `area` is the recorded region on the desktop in physical pixels, polled a few times per second; the bubble
    /// hides while it returns `None`. Must be called on the main thread.
    pub fn open(
        camera: Arc<dyn Camera>,
        layout: CameraLayout,
        area: Box<dyn Fn() -> Option<Rect> + Send>,
        changed: Box<dyn Fn(CameraLayout) + Send>,
    ) -> Result<Self> {
        let fail = |e| Error::platform("Creating the camera preview", e);
        let mtm = MainThreadMarker::new().ok_or_else(|| fail("not on the main thread"))?;
        let mut renderer = CameraRenderer::new((1, 1));
        renderer.set_layout(&layout)?;

        let polled = Arc::new(Mutex::new(None));
        let (stop, stopped) = mpsc::channel::<()>();
        let answer = polled.clone();
        thread::Builder::new().name("camera preview".into()).spawn(move || {
            let mut last: Option<Placed> = None;
            while let Err(mpsc::RecvTimeoutError::Timeout) = stopped.recv_timeout(AREA_POLL) {
                let area = area();
                if area != last.map(|p| p.area) {
                    last = area.map(|area| {
                        let (scale, main) = placement(&super::displays().unwrap_or_default(), area);
                        Placed { area, scale, main }
                    });
                    *answer.lock().unwrap_or_else(PoisonError::into_inner) = last;
                }
            }
        })?;

        let bubble = Bubble {
            camera,
            changed,
            polled,
            placed: None,
            layout,
            renderer,
            frame: None,
            stale: true,
            shown: None,
            grab: None,
            restore: None,
        };
        let view = BubbleView::new(mtm, bubble);
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            mtm.alloc(),
            CGRect::ZERO,
            NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        // SAFETY: this side owns the panel and releases it when the parts drop; AppKit must not do it on close too.
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setLevel(NSStatusWindowLevel);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(false);
        panel.setHidesOnDeactivate(false);
        // The application filter does not cover a process that had no window when the recording began (measured on
        // macOS 15: the bubble was in the file), and sharing none keeps it out of every capture.
        panel.setSharingType(NSWindowSharingType::None);
        panel.setContentView(Some(&view));
        view.setWantsLayer(true);

        let drawn = view.clone();
        let tick = RcBlock::new(move |_: NonNull<NSTimer>| drawn.with(|_, _| {}));
        // SAFETY: the timer fires on this thread's run loop, the main thread's, where the block may use the view.
        let timer = unsafe {
            let timer = NSTimer::timerWithTimeInterval_repeats_block(FRAME_POLL, true, &tick);
            NSRunLoop::currentRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
            timer
        };
        Ok(Self(Some(Parts { view, panel, timer, _stop: stop })))
    }

    /// Adopts a layout chosen elsewhere, e.g. in the settings; it does not call `changed`. Main thread only.
    pub fn set_layout(&self, layout: CameraLayout) {
        let Some(parts) = &self.0 else { return };
        parts.view.with(|b, _| {
            if b.renderer.set_layout(&layout).is_ok() {
                b.layout = layout;
                b.stale = true;
            }
        });
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        let Some(parts) = self.0.take() else { return };
        if MainThreadMarker::new().is_some() {
            parts.close();
        } else {
            DispatchQueue::main().exec_async(move || parts.close());
        }
    }
}
