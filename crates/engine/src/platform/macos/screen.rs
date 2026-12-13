//! Screens: what can be captured, and the ScreenCaptureKit capture that feeds the CPU path.

use super::sck::{self, Stream};
use crate::{
    Error, Result,
    frame::{FrameView, Image, PixelFormat, Rect},
    platform::{
        Display, Source, VideoRequest, Window, locate,
        macos_logic::{capture_size, dirty_rect, merge_dirty, pixels, region_points},
    },
    soft::SoftwarePath,
    video::{CpuCapture, VideoPath, output_size},
};
use objc2::{AllocAnyThread, rc::Retained};
use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGDisplayCopyDisplayMode, CGDisplayIsBuiltin, CGDisplayMode, CGMainDisplayID,
    CGRectMakeWithDictionaryRepresentation, kCGColorSpaceSRGB,
};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::{
    CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight, CVPixelBufferGetPixelFormatType,
    CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    kCVPixelFormatType_32BGRA,
};
use objc2_foundation::NSArray;
use objc2_screen_capture_kit::{
    SCContentFilter, SCDisplay, SCFrameStatus, SCShareableContent, SCStreamConfiguration, SCStreamFrameInfoDirtyRects,
    SCStreamFrameInfoStatus, SCStreamOutputType, SCWindow,
};
use std::{
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

/// Frames ScreenCaptureKit may keep in flight. One is being filled, one waits here for the
/// consumer and one is being read, so more than three only adds memory.
const QUEUE_DEPTH: isize = 4;
const SCREENSHOT_TIMEOUT: Duration = Duration::from_secs(5);

pub fn displays() -> Result<Vec<Display>> {
    let content = sck::content()?;
    let main = CGMainDisplayID();
    let mut list: Vec<Display> = unsafe { content.displays() }
        .iter()
        .map(|d| {
            let (id, frame, scale) = unsafe { (d.displayID(), d.frame(), scale_of(&d)) };
            let origin = |v: f64| (v * scale).round() as i32;
            let (w, h) = pixel_size(&d);
            Display {
                id: id.to_string(),
                name: if CGDisplayIsBuiltin(id) { "Built-in display".into() } else { format!("Display {id}") },
                rect: Rect { x: origin(frame.origin.x), y: origin(frame.origin.y), w, h },
                scale: scale as f32,
                primary: id == main,
            }
        })
        .collect();
    list.sort_by_key(|d| !d.primary);
    Ok(list)
}

pub fn windows() -> Result<Vec<Window>> {
    let content = sck::content()?;
    let ours = std::process::id() as i32;
    Ok(unsafe { content.windows() }
        .iter()
        .filter_map(|w| unsafe {
            let (app, title) = (w.owningApplication()?, w.title()?.to_string());
            // Layer 0 is the normal window layer; the rest is menus, the dock and overlays.
            (w.isOnScreen() && w.windowLayer() == 0 && !title.is_empty() && app.processID() != ours).then(|| Window {
                id: w.windowID() as u64,
                title,
                app: app.applicationName().to_string(),
            })
        })
        .collect())
}

/// One frame of the display, as ScreenCaptureKit's screenshot manager needs macOS 14.
pub fn screenshot(display: &str) -> Result<Image> {
    let content = sck::content()?;
    let target = Target::resolve(&Source::Display(display.into()), &content)?;
    let mut capture = SckCapture::open(&target, target.pixels, 30, false)?;
    let deadline = Instant::now() + SCREENSHOT_TIMEOUT;
    loop {
        let mut image = None;
        capture.latest(&mut |frame| image = Some(opaque_copy(&frame)))?;
        if let Some(image) = image {
            return Ok(image);
        }
        if Instant::now() > deadline {
            return Err(Error::platform("Taking a screenshot", "no frame arrived"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn opaque_copy(frame: &FrameView) -> Image {
    let row = frame.w as usize * 4;
    let mut data = Vec::with_capacity(row * frame.h as usize);
    for line in frame.data.chunks(frame.stride).take(frame.h as usize) {
        data.extend_from_slice(&line[..row]);
    }
    data.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
    Image { w: frame.w, h: frame.h, data }
}

pub fn open_video(req: &VideoRequest) -> Result<Box<dyn VideoPath>> {
    let content = sck::content()?;
    let target = Target::resolve(&req.source, &content)?;
    let (w, h) = output_size(target.pixels, req.quality, req.software);
    let capture = SckCapture::open(&target, capture_size(target.pixels, (w, h)), req.fps, req.cursor)?;
    let encoder = super::encoder::VideoToolbox::new((w, h), req.fps, req.software)?;
    Ok(Box::new(SoftwarePath::new(capture, encoder, w, h)))
}

/// What a stream captures: a filter, the part of it to show, and that part's size in pixels.
struct Target {
    filter: Retained<SCContentFilter>,
    source_rect: Option<CGRect>,
    pixels: (u32, u32),
}

impl Target {
    fn resolve(source: &Source, content: &SCShareableContent) -> Result<Self> {
        let find_display = |id: &str| {
            unsafe { content.displays() }
                .iter()
                .find(|d| unsafe { d.displayID() }.to_string() == id)
                .ok_or(Error::SourceClosed)
        };
        match source {
            Source::Display(id) => {
                let display = find_display(id)?;
                Ok(Self { filter: display_filter(&display, content), source_rect: None, pixels: pixel_size(&display) })
            }
            Source::Region(id, r) => {
                let display = find_display(id)?;
                let (x, y, w, h) = region_points(*r, scale_of(&display));
                let rect = CGRect::new(CGPoint::new(x, y), CGSize::new(w, h));
                Ok(Self { filter: display_filter(&display, content), source_rect: Some(rect), pixels: (r.w, r.h) })
            }
            Source::Window(id) => {
                let (window, frame, scale) = find_window(content, *id).ok_or(Error::SourceClosed)?;
                let filter =
                    unsafe { SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &window) };
                Ok(Self { filter, source_rect: None, pixels: pixels((frame.size.width, frame.size.height), scale) })
            }
        }
    }
}

/// A window, its frame in points, and the scale of the display that holds the frame's centre,
/// which decides its pixel size.
fn find_window(content: &SCShareableContent, id: u64) -> Option<(Retained<SCWindow>, CGRect, f64)> {
    let window = unsafe { content.windows() }.iter().find(|w| unsafe { w.windowID() } as u64 == id)?;
    let frame = unsafe { window.frame() };
    let (cx, cy) = (frame.origin.x + frame.size.width / 2.0, frame.origin.y + frame.size.height / 2.0);
    let displays = unsafe { content.displays() };
    let holder = displays.iter().find(|d| {
        let f = unsafe { d.frame() };
        (f.origin.x..f.origin.x + f.size.width).contains(&cx) && (f.origin.y..f.origin.y + f.size.height).contains(&cy)
    });
    let scale = holder.or_else(|| displays.firstObject()).map_or(1.0, |d| scale_of(&d));
    Some((window, frame, scale))
}

/// Where the source is on the desktop in pixels, as `Display::rect` counts them; `None` when a
/// window is not on screen.
pub fn source_rect(source: &Source) -> Option<Rect> {
    let display = |id: &str| displays().ok()?.into_iter().find(|d| d.id == id).map(|d| d.rect);
    let window = |id| {
        let content = sck::content().ok()?;
        let (window, frame, scale) = find_window(&content, id)?;
        let (w, h) = pixels((frame.size.width, frame.size.height), scale);
        let origin = |v: f64| (v * scale).round() as i32;
        unsafe { window.isOnScreen() }.then(|| Rect { x: origin(frame.origin.x), y: origin(frame.origin.y), w, h })
    };
    locate(source, display, window)
}

/// The display without our own windows: the recorder's toolbar and overlays stay out of the picture.
fn display_filter(display: &SCDisplay, content: &SCShareableContent) -> Retained<SCContentFilter> {
    let ours = std::process::id() as i32;
    let apps: Vec<_> = unsafe { content.applications() }.iter().filter(|a| unsafe { a.processID() } == ours).collect();
    unsafe {
        SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(
            SCContentFilter::alloc(),
            display,
            &NSArray::from_retained_slice(&apps),
            &NSArray::new(),
        )
    }
}

/// The size of the display's framebuffer in pixels, which is larger than its size in points on Retina screens.
fn pixel_size(display: &SCDisplay) -> (u32, u32) {
    let mode = CGDisplayCopyDisplayMode(unsafe { display.displayID() });
    let wide = CGDisplayMode::pixel_width(mode.as_deref());
    let high = CGDisplayMode::pixel_height(mode.as_deref());
    if wide > 0 && high > 0 {
        (wide as u32, high as u32)
    } else {
        unsafe { (display.width() as u32, display.height() as u32) }
    }
}

fn scale_of(display: &SCDisplay) -> f64 {
    pixel_size(display).0 as f64 / unsafe { display.width() }.max(1) as f64
}

/// The newest picture, copied out of ScreenCaptureKit's surface as soon as it arrives, so that the
/// surface returns to the pool at once and nothing here depends on the consumer's pace.
#[derive(Default)]
struct Slot {
    pixels: Vec<u8>,
    size: (u32, u32),
    stride: usize,
    /// Changed since the consumer's last look; None when that is unknown or everything.
    dirty: Option<Vec<Rect>>,
    fresh: bool,
}

pub struct SckCapture {
    slot: Arc<Mutex<Slot>>,
    /// The consumer's buffer, swapped with the slot's so that neither side allocates per frame.
    spare: Vec<u8>,
    dirty: Vec<Rect>,
    stream: Stream,
}

impl SckCapture {
    fn open(target: &Target, size: (u32, u32), fps: u32, cursor: bool) -> Result<Self> {
        let config = unsafe { SCStreamConfiguration::new() };
        unsafe {
            config.setWidth(size.0 as usize);
            config.setHeight(size.1 as usize);
            config.setPixelFormat(kCVPixelFormatType_32BGRA);
            // The pipeline assumes sRGB; the default would be the display's own colour space.
            config.setColorSpaceName(kCGColorSpaceSRGB);
            config.setMinimumFrameInterval(CMTime::new(1, fps.max(1) as i32));
            config.setQueueDepth(QUEUE_DEPTH);
            config.setShowsCursor(cursor);
            if let Some(rect) = target.source_rect {
                config.setSourceRect(rect);
            }
        }
        let slot = Arc::new(Mutex::new(Slot::default()));
        let sink = slot.clone();
        let stream = Stream::start(
            &target.filter,
            &config,
            &[(SCStreamOutputType::Screen, "opr.screen")],
            || Error::SourceClosed,
            move |sample, _| store(&sink, sample),
        )?;
        Ok(Self { slot, spare: Vec::new(), dirty: Vec::new(), stream })
    }
}

impl CpuCapture for SckCapture {
    fn latest(&mut self, lend: &mut dyn FnMut(FrameView)) -> Result<bool> {
        if let Some(e) = self.stream.failure() {
            return Err(e);
        }
        let (size, stride, dirty) = {
            let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
            if !slot.fresh {
                return Ok(false);
            }
            slot.fresh = false;
            // Nothing changed, e.g. only the clock of an idle screen was redrawn elsewhere.
            if slot.dirty.as_ref().is_some_and(Vec::is_empty) {
                return Ok(false);
            }
            std::mem::swap(&mut slot.pixels, &mut self.spare);
            let dirty = slot.dirty.replace(Vec::new());
            (slot.size, slot.stride, dirty)
        };
        self.dirty = dirty.unwrap_or_default();
        lend(FrameView {
            format: PixelFormat::Bgra,
            w: size.0,
            h: size.1,
            stride,
            data: &self.spare,
            dirty: &self.dirty,
        });
        Ok(true)
    }

    fn name(&self) -> String {
        "ScreenCaptureKit".into()
    }
}

/// Runs on ScreenCaptureKit's queue for every sample buffer.
fn store(slot: &Mutex<Slot>, sample: &CMSampleBuffer) {
    // Idle means that nothing changed; blank, suspended and stopped frames carry no picture.
    if let Some(SCFrameStatus::Idle | SCFrameStatus::Blank | SCFrameStatus::Suspended | SCFrameStatus::Stopped) =
        frame_status(sample)
    {
        return;
    }
    // SAFETY: the pixel buffer belongs to the sample buffer and stays valid for this call; its
    // base address is read only between the lock and the unlock.
    unsafe {
        let Some(image) = sample.image_buffer() else { return };
        if CVPixelBufferGetPixelFormatType(&image) != kCVPixelFormatType_32BGRA
            || CVPixelBufferLockBaseAddress(&image, CVPixelBufferLockFlags::ReadOnly) != 0
        {
            return;
        }
        let (size, stride) =
            ((CVPixelBufferGetWidth(&image), CVPixelBufferGetHeight(&image)), CVPixelBufferGetBytesPerRow(&image));
        let base = CVPixelBufferGetBaseAddress(&image);
        if !base.is_null() {
            let size = (size.0 as u32, size.1 as u32);
            let dirty = dirty_rects(sample, size);
            let pixels = std::slice::from_raw_parts(base.cast::<u8>(), stride * size.1 as usize);
            let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
            if (slot.size, slot.stride) != (size, stride) {
                slot.dirty = None;
            }
            merge_dirty(&mut slot.dirty, dirty);
            slot.pixels.clear();
            slot.pixels.extend_from_slice(pixels);
            (slot.size, slot.stride, slot.fresh) = (size, stride, true);
        }
        CVPixelBufferUnlockBaseAddress(&image, CVPixelBufferLockFlags::ReadOnly);
    }
}

/// ScreenCaptureKit describes each frame in the first dictionary of the sample's attachments.
fn frame_info(sample: &CMSampleBuffer) -> Option<objc2_core_foundation::CFRetained<CFDictionary>> {
    // SAFETY: the array holds dictionaries.
    unsafe {
        let attachments = sample.sample_attachments_array(false)?;
        attachments.cast_unchecked::<CFDictionary>().get(0)
    }
}

fn frame_status(sample: &CMSampleBuffer) -> Option<SCFrameStatus> {
    let info = frame_info(sample)?;
    // SAFETY: the status is stored as a CFNumber under this key.
    let status = unsafe { info.value(SCStreamFrameInfoStatus as *const _ as *const _) };
    let status = unsafe { status.cast::<CFNumber>().as_ref() }?;
    status.as_i64().map(|n| SCFrameStatus(n as isize))
}

/// The changed rectangles of the frame, or None when ScreenCaptureKit does not say.
fn dirty_rects(sample: &CMSampleBuffer, frame: (u32, u32)) -> Option<Vec<Rect>> {
    let info = frame_info(sample)?;
    // SAFETY: the value is an array of CGRect dictionaries under this key.
    let list = unsafe { info.value(SCStreamFrameInfoDirtyRects as *const _ as *const _).cast::<CFArray>().as_ref() }?;
    let list = unsafe { list.cast_unchecked::<CFDictionary>() };
    let mut rects = Vec::new();
    for i in 0..list.len() {
        let mut rect = CGRect::ZERO;
        if !unsafe { CGRectMakeWithDictionaryRepresentation(list.get(i).as_deref(), &mut rect) } {
            return None;
        }
        rects.extend(dirty_rect(rect.origin.x, rect.origin.y, rect.size.width, rect.size.height, frame));
    }
    Some(rects)
}
