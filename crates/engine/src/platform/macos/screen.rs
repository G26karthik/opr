//! Screens: what can be captured, and the ScreenCaptureKit capture that feeds the CPU path.

use super::sck::{self, Stream};
use super::{
    Unchecked,
    encoder::{IN_FLIGHT, VideoToolbox},
    surface::SurfacePath,
};
use crate::{
    Error, Result,
    frame::{FrameView, Image, PixelFormat, Rect},
    platform::{
        Display, Source, VideoRequest, Window, locate,
        macos_logic::{
            add_damage, capture_size, damage_rect, from_appkit, pixels, queue_depth, region_points, surface_capture,
        },
    },
    pointer::{LEFT, RIGHT},
    soft::SoftwarePath,
    video::{CpuCapture, Nv12Encoder, VideoPath, output_size, seen_scale},
};
use objc2::{AllocAnyThread, rc::Retained};
use objc2_app_kit::NSEvent;
use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CFRetained, CFType, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayIsBuiltin, CGDisplayMode, CGMainDisplayID,
    CGRectMakeWithDictionaryRepresentation, kCGColorSpaceSRGB, kCGDisplayStreamYCbCrMatrix_ITU_R_709_2,
};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight,
    CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
    CVPixelBufferUnlockBaseAddress, kCVPixelFormatType_32BGRA, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_foundation::NSArray;
use objc2_screen_capture_kit::{
    SCContentFilter, SCDisplay, SCFrameStatus, SCShareableContent, SCStreamConfiguration, SCStreamFrameInfoDirtyRects,
    SCStreamFrameInfoStatus, SCStreamOutputType, SCWindow,
};
use std::{
    sync::{Arc, Condvar, Mutex, PoisonError},
    time::{Duration, Instant},
};

/// Frames ScreenCaptureKit may keep in flight. One is being filled, one waits here for the
/// consumer and one is being read, so more than three only adds memory.
const QUEUE_DEPTH: isize = 4;
const SCREENSHOT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the surface path waits for its first picture before the BGRA path takes over.
const SURFACE_TIMEOUT: Duration = Duration::from_secs(2);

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

/// An opaque copy of the display as it looks now.
pub fn screenshot(display: &str) -> Result<Image> {
    still(&Source::Display(display.into()))
}

/// One picture of the window alone, whatever covers it.
pub fn window_picture(id: u64) -> Result<Image> {
    still(&Source::Window(id))
}

// shortcut: the picker shows the first letter of the application instead; NSRunningApplication has the icon, to be
// added with a Mac to look at it on.
pub fn window_icon(_: u64) -> Option<Image> {
    None
}

/// One frame of a stream, as ScreenCaptureKit's screenshot manager needs macOS 14.
fn still(source: &Source) -> Result<Image> {
    let content = sck::content()?;
    let target = Target::resolve(source, &content)?;
    let mut capture = SckCapture::open(&target, target.pixels, 30, false, false)?;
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
    let (w, h) = output_size(target.pixels, req.quality, req.resolution, req.software, crate::video::VideoCodec::H264);
    let size = capture_size(target.pixels, (w, h));
    let encoder = VideoToolbox::new((w, h), req.fps, req.software)?;
    let scale = seen_scale(target.pixels, (w, h), target.scale as f32);
    if surface_capture(size, (w, h)) {
        // Any failure here, or no picture in time, leaves the BGRA path below, which reports its own errors.
        if let Ok((capture, first)) = SckCapture::open_surface(&target, size, req.fps, req.cursor) {
            return Ok(Box::new(SurfacePath::new(capture, first, encoder, (w, h), scale)));
        }
    }
    let capture = SckCapture::open(&target, size, req.fps, req.cursor, false)?;
    Ok(Box::new(SoftwarePath::new(capture, encoder, w, h).viewed_at(scale)))
}

/// An encoder for the camera's own file.
pub fn camera_encoder(size: (u32, u32), fps: u32) -> Result<Box<dyn Nv12Encoder>> {
    Ok(Box::new(VideoToolbox::new(size, fps, false)?))
}

/// What a stream captures: a filter, the part of it to show, and that part's size in pixels.
struct Target {
    filter: Retained<SCContentFilter>,
    source_rect: Option<CGRect>,
    pixels: (u32, u32),
    /// The scale of the display it is on.
    scale: f64,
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
                Ok(Self {
                    filter: display_filter(&display, content),
                    source_rect: None,
                    pixels: pixel_size(&display),
                    scale: scale_of(&display),
                })
            }
            Source::Region(id, r) => {
                let display = find_display(id)?;
                let scale = scale_of(&display);
                let (x, y, w, h) = region_points(*r, scale);
                let rect = CGRect::new(CGPoint::new(x, y), CGSize::new(w, h));
                Ok(Self {
                    filter: display_filter(&display, content),
                    source_rect: Some(rect),
                    pixels: (r.w, r.h),
                    scale,
                })
            }
            Source::Window(id) => {
                let (window, frame, scale) = find_window(content, *id).ok_or(Error::SourceClosed)?;
                let filter =
                    unsafe { SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &window) };
                Ok(Self {
                    filter,
                    source_rect: None,
                    pixels: pixels((frame.size.width, frame.size.height), scale),
                    scale,
                })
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

/// The pointer in desktop pixels, as `Display::rect` counts them, and the buttons held (bit 0 left, bit 1 right).
// shortcut: the scale of the main display for the whole desktop, so a pointer on a display of another scale maps
// wrong; upgrade with `placement` when mixed scales have been tried. Not compiled yet: written without a Mac.
pub fn pointer() -> Option<(i32, i32, u8)> {
    if !crate::platform::guard::screen() {
        return None;
    }
    let main = CGMainDisplayID();
    let mode = CGDisplayCopyDisplayMode(main);
    let points = CGDisplayBounds(main).size;
    let wide = CGDisplayMode::pixel_width(mode.as_deref());
    if wide == 0 || points.width <= 0.0 {
        return None;
    }
    let at = NSEvent::mouseLocation();
    let (x, y) = from_appkit((at.x, at.y), (0, 0), wide as f64 / points.width, points.height);
    let held = NSEvent::pressedMouseButtons();
    let buttons = if held & 1 != 0 { LEFT } else { 0 } | if held & 2 != 0 { RIGHT } else { 0 };
    Some((x.round() as i32, y.round() as i32, buttons))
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

/// The newest picture. BGRA frames are copied out of ScreenCaptureKit's surface as soon as they arrive, so that the
/// surface returns to the pool at once and nothing here depends on the consumer's pace. NV12 frames are kept as
/// they are (a reference, no copy); the stream's queue depth leaves room for that.
#[derive(Default)]
struct Slot {
    surface: Option<Unchecked<CFRetained<CVPixelBuffer>>>,
    pixels: Vec<u8>,
    size: (u32, u32),
    stride: usize,
    fresh: bool,
    /// What changed in the frames that arrived since the last read; `whole` (or no rectangles) means everything.
    dirty: Vec<Rect>,
    whole: bool,
    /// Told of every new picture.
    arrived: Arc<Condvar>,
}

impl Slot {
    /// Notes the changed rectangles of a frame that was just stored, and wakes the reader.
    fn note(&mut self, new: &[Rect]) {
        add_damage(&mut self.dirty, &mut self.whole, new);
        self.arrived.notify_one();
    }

    /// Moves what changed since the last read into `out` (empty: all of it) and starts over.
    fn take_damage(&mut self, out: &mut Vec<Rect>) {
        out.clear();
        if !std::mem::take(&mut self.whole) {
            std::mem::swap(&mut self.dirty, out);
        }
    }
}

pub struct SckCapture {
    slot: Arc<Mutex<Slot>>,
    /// The consumer's buffer, swapped with the slot's so that neither side allocates per frame.
    spare: Vec<u8>,
    /// The changed rectangles of the picture last read, swapped with the slot's like `spare`.
    dirty: Vec<Rect>,
    stream: Stream,
}

impl SckCapture {
    /// `surface`: NV12 frames kept as they are, for the encoder to read; otherwise BGRA copied into memory.
    fn open(target: &Target, size: (u32, u32), fps: u32, cursor: bool, surface: bool) -> Result<Self> {
        let config = unsafe { SCStreamConfiguration::new() };
        unsafe {
            config.setWidth(size.0 as usize);
            config.setHeight(size.1 as usize);
            if surface {
                // The encoder session takes video-range 420v tagged BT.709 (see `VideoToolbox::new`); the same
                // format and matrix here make the surface a valid input as it is.
                config.setPixelFormat(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
                config.setColorMatrix(kCGDisplayStreamYCbCrMatrix_ITU_R_709_2);
                config.setQueueDepth(queue_depth(IN_FLIGHT));
            } else {
                config.setPixelFormat(kCVPixelFormatType_32BGRA);
                config.setQueueDepth(QUEUE_DEPTH);
            }
            // The pipeline assumes sRGB; the default would be the display's own colour space.
            config.setColorSpaceName(kCGColorSpaceSRGB);
            config.setMinimumFrameInterval(CMTime::new(1, fps.max(1) as i32));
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
            move |sample, _| store(&sink, sample, surface.then_some(size)),
        )?;
        Ok(Self { slot, spare: Vec::new(), dirty: Vec::new(), stream })
    }

    /// Opens an NV12 stream and waits for its first picture, which proves that the format and size were honoured.
    fn open_surface(
        target: &Target,
        size: (u32, u32),
        fps: u32,
        cursor: bool,
    ) -> Result<(Self, Unchecked<CFRetained<CVPixelBuffer>>)> {
        let mut capture = Self::open(target, size, fps, cursor, true)?;
        let deadline = Instant::now() + SURFACE_TIMEOUT;
        loop {
            if let Some(first) = capture.surface()? {
                return Ok((capture, first));
            }
            if Instant::now() > deadline {
                return Err(Error::platform("Capturing the screen", "no NV12 picture arrived"));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The picture that arrived since the last call, if any.
    pub(super) fn surface(&mut self) -> Result<Option<Unchecked<CFRetained<CVPixelBuffer>>>> {
        if let Some(e) = self.stream.failure() {
            return Err(e);
        }
        let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
        let picture = slot.surface.take().filter(|_| std::mem::take(&mut slot.fresh));
        if picture.is_some() {
            slot.take_damage(&mut self.dirty);
        }
        Ok(picture)
    }

    /// Waits for a new picture, at most `still`.
    pub(super) fn wait(&self, still: Duration) {
        let slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
        let arrived = slot.arrived.clone();
        drop(arrived.wait_timeout_while(slot, still, |s| !s.fresh));
    }

    /// What the picture last returned by `surface` changed; empty means all of it.
    pub(super) fn dirty(&self) -> &[Rect] {
        &self.dirty
    }
}

impl CpuCapture for SckCapture {
    fn latest(&mut self, lend: &mut dyn FnMut(FrameView)) -> Result<bool> {
        if let Some(e) = self.stream.failure() {
            return Err(e);
        }
        let (size, stride) = {
            let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
            if !slot.fresh {
                return Ok(false);
            }
            slot.fresh = false;
            std::mem::swap(&mut slot.pixels, &mut self.spare);
            slot.take_damage(&mut self.dirty);
            (slot.size, slot.stride)
        };
        let (data, dirty) = (&self.spare[..], &self.dirty[..]);
        lend(FrameView {
            format: PixelFormat::Bgra,
            color: Default::default(),
            w: size.0,
            h: size.1,
            stride,
            data,
            dirty,
        });
        Ok(true)
    }

    fn wait(&mut self, _: Duration, still: Duration) {
        Self::wait(self, still);
    }

    fn name(&self) -> String {
        "ScreenCaptureKit".into()
    }
}

/// Runs on ScreenCaptureKit's queue for every sample buffer.
/// `surface` is the size of the NV12 pictures to keep, or `None` to copy BGRA ones.
fn store(slot: &Mutex<Slot>, sample: &CMSampleBuffer, surface: Option<(u32, u32)>) {
    // Idle means that nothing changed; blank, suspended and stopped frames carry no picture.
    if let Some(SCFrameStatus::Idle | SCFrameStatus::Blank | SCFrameStatus::Suspended | SCFrameStatus::Stopped) =
        frame_status(sample)
    {
        return;
    }
    if let Some(want) = surface {
        // SAFETY: plain reads of the sample's buffer, which the slot then keeps a reference to.
        unsafe {
            let Some(image) = sample.image_buffer() else { return };
            let size = (CVPixelBufferGetWidth(&image) as u32, CVPixelBufferGetHeight(&image) as u32);
            if CVPixelBufferGetPixelFormatType(&image) == kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
                && size == want
            {
                let damage = dirty_rects(sample, size);
                let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
                (slot.surface, slot.fresh) = (Some(Unchecked(image)), true);
                slot.note(&damage);
            }
        }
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
            let pixels = std::slice::from_raw_parts(base.cast::<u8>(), stride * size.1 as usize);
            let damage = dirty_rects(sample, size);
            let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
            slot.pixels.clear();
            slot.pixels.extend_from_slice(pixels);
            (slot.size, slot.stride, slot.fresh) = (size, stride, true);
            slot.note(&damage);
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

/// The rectangles ScreenCaptureKit lists as changed since the previous frame, cut to the picture of `size`. Empty
/// when the frame lists none or one that cannot be read, which counts as all of it. Measured on a hosted Mac (scale 1,
/// `listed_rect_units`): they are in the delivered picture's pixels, follow its scaling, start at the region's corner
/// and are cut to it; the first frame lists one empty rectangle.
fn dirty_rects(sample: &CMSampleBuffer, size: (u32, u32)) -> Vec<Rect> {
    let listed = listed_rects(sample).unwrap_or_default();
    listed.iter().filter_map(|r| damage_rect((r.origin.x, r.origin.y, r.size.width, r.size.height), size)).collect()
}

/// The rectangles as ScreenCaptureKit lists them; `None` when the frame lists none or one that cannot be read.
fn listed_rects(sample: &CMSampleBuffer) -> Option<Vec<CGRect>> {
    let info = frame_info(sample)?;
    // SAFETY: the dirty rectangles are stored as a CFArray under this key; its items are checked below.
    let list =
        unsafe { info.value(SCStreamFrameInfoDirtyRects as *const _ as *const _).cast::<CFArray<CFType>>().as_ref() }?;
    (0..list.len())
        .map(|i| {
            let mut r = CGRect::ZERO;
            let item = list.get(i);
            let dict = item.as_deref().and_then(|v| v.downcast_ref::<CFDictionary>());
            // SAFETY: `r` is a valid pointer for the call.
            dict.is_some_and(|d| unsafe { CGRectMakeWithDictionaryRepresentation(Some(d), &mut r) }).then_some(r)
        })
        .collect()
}

fn frame_status(sample: &CMSampleBuffer) -> Option<SCFrameStatus> {
    let info = frame_info(sample)?;
    // SAFETY: the status is stored as a CFNumber under this key.
    let status = unsafe { info.value(SCStreamFrameInfoStatus as *const _ as *const _) };
    let status = unsafe { status.cast::<CFNumber>().as_ref() }?;
    status.as_i64().map(|n| SCFrameStatus(n as isize))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Prints the changed rectangles ScreenCaptureKit lists, as they come, next to the picture sizes, to settle their
    /// unit and origin: the whole display, the display scaled to half, and its top-left quarter as a region. Needs
    /// screen recording and something moving on screen, which the macOS recording workflow provides.
    #[test]
    #[ignore]
    fn listed_rect_units() {
        let content = sck::content().unwrap();
        let display = unsafe { content.displays() }.firstObject().unwrap();
        let id = unsafe { display.displayID() }.to_string();
        let full = pixel_size(&display);
        let points = unsafe { (display.width(), display.height()) };
        println!("display {id}: {full:?} pixels, {points:?} points, scale {}", scale_of(&display));
        let half = ((full.0 / 2) & !1, (full.1 / 2) & !1);
        let quarter = Rect { x: 0, y: 0, w: half.0, h: half.1 };
        let cases = [
            ("display", Source::Display(id.clone()), full),
            ("display at half size", Source::Display(id.clone()), half),
            ("top-left quarter region", Source::Region(id, quarter), half),
        ];
        for (name, source, size) in cases {
            let target = Target::resolve(&source, &content).unwrap();
            let config = unsafe { SCStreamConfiguration::new() };
            unsafe {
                config.setWidth(size.0 as usize);
                config.setHeight(size.1 as usize);
                config.setPixelFormat(kCVPixelFormatType_32BGRA);
                config.setMinimumFrameInterval(CMTime::new(1, 30));
                if let Some(rect) = target.source_rect {
                    config.setSourceRect(rect);
                }
            }
            let seen = Arc::new(Mutex::new(Vec::new()));
            let sink = seen.clone();
            let stream = Stream::start(
                &target.filter,
                &config,
                &[(SCStreamOutputType::Screen, "opr.probe")],
                || Error::SourceClosed,
                move |sample, _| {
                    if frame_status(sample) != Some(SCFrameStatus::Complete) {
                        return;
                    }
                    // SAFETY: a plain read of the sample's buffer.
                    let image = unsafe { sample.image_buffer() };
                    let got = image.map(|i| (CVPixelBufferGetWidth(&i), CVPixelBufferGetHeight(&i)));
                    sink.lock().unwrap().push((got, listed_rects(sample)));
                },
            )
            .unwrap();
            std::thread::sleep(Duration::from_secs(3));
            drop(stream);
            let seen = seen.lock().unwrap();
            println!("{name}: asked {size:?}, {} complete frames", seen.len());
            let (mut right, mut bottom) = (0f64, 0f64);
            for (i, (got, rects)) in seen.iter().enumerate() {
                for r in rects.iter().flatten() {
                    right = right.max(r.origin.x + r.size.width);
                    bottom = bottom.max(r.origin.y + r.size.height);
                }
                if i < 4 || i + 2 > seen.len() {
                    let list: Vec<_> =
                        rects.iter().flatten().map(|r| (r.origin.x, r.origin.y, r.size.width, r.size.height)).collect();
                    println!("  frame {i}: picture {got:?}, rects {list:?}");
                }
            }
            println!("  furthest right {right}, furthest down {bottom}");
        }
    }
}
