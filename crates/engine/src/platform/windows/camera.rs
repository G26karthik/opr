//! Webcams through a Media Foundation source reader that runs on a thread of its own.

use super::{MediaFoundation, pack};
use crate::{
    Error, Result,
    frame::{PixelFormat, Yuv},
    platform::{Device, guard, now},
    video::{Camera, CameraFrame, Latest, capture_time},
};
use std::{
    ptr, slice,
    sync::{Arc, mpsc},
    thread::{self, JoinHandle},
    time::Duration,
};
use windows::{
    Win32::{Foundation::E_ACCESSDENIED, Media::MediaFoundation::*, System::Com::CoTaskMemFree},
    core::{GUID, Interface, PWSTR},
};

/// How often a lost camera is tried again.
const RETRY: Duration = Duration::from_secs(1);
const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

pub fn cameras() -> Result<Vec<Device>> {
    if !guard::devices() {
        return Ok(Vec::new());
    }
    let _startup = startup()?;
    let name = |d: &IMFActivate| text(d, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME);
    Ok(devices()?.iter().map(|d| Device { id: symlink(d), name: name(d) }).collect())
}

/// Opens the camera and waits for its first picture, so that permission and availability
/// problems are reported here. An empty `id` is the first camera. Afterwards the camera is
/// reopened by itself whenever it disappears or is taken over, until the last `Arc` is dropped; only the camera
/// opened first comes back.
pub fn open_camera(id: &str) -> Result<Arc<dyn Camera>> {
    if !guard::devices() {
        return Err(Error::DeviceLost("camera"));
    }
    let shared = Arc::new(Latest::default());
    let (stop, stopped) = mpsc::channel();
    let (first, opened) = mpsc::sync_channel(1);
    let thread = {
        let (mut id, shared) = (id.to_owned(), shared.clone());
        thread::Builder::new().name("camera".into()).spawn(move || match startup() {
            Ok(_startup) => run(|| Stream::open(&mut id), &shared, &stopped, first, RETRY),
            Err(e) => drop(first.send(Err(e))),
        })?
    };
    // Dropping `webcam` on the error path stops and joins the thread.
    let webcam = Webcam { shared, stop: Some(stop), thread: Some(thread) };
    opened.recv().unwrap_or_else(|_| Err(Error::platform("Opening the camera", "the camera thread ended")))?;
    Ok(Arc::new(webcam))
}

struct Webcam {
    shared: Arc<Latest>,
    /// Dropping the sender ends the thread.
    stop: Option<mpsc::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Camera for Webcam {
    fn latest(&self) -> Option<(u64, Arc<CameraFrame>)> {
        self.shared.get()
    }
    fn delay(&self) -> Option<i64> {
        self.shared.delay()
    }
}

impl Drop for Webcam {
    fn drop(&mut self) {
        self.stop = None;
        // The thread notices within one frame interval and releases the device on its way out.
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Delivers pictures from whatever `open` makes until `stopped` is disconnected. A failure after
/// the first picture is not reported; the camera is opened again every `retry` until it works.
fn run<R: Reader>(
    mut open: impl FnMut() -> Result<R>,
    shared: &Latest,
    stopped: &mpsc::Receiver<()>,
    first: mpsc::SyncSender<Result<()>>,
    retry: Duration,
) {
    let mut first = Some(first);
    let (mut stream, mut pool) = (None, Vec::new());
    loop {
        let picture = match &mut stream {
            Some(stream) => Ok(stream),
            None => open().map(|opened| stream.insert(opened)),
        }
        .and_then(|stream: &mut R| stream.next(&mut pool));
        match picture {
            Ok(Some(frame)) => {
                shared.publish(frame);
                if let Some(first) = first.take() {
                    let _ = first.send(Ok(()));
                }
            }
            Ok(None) => {}
            Err(e) => {
                if let Some(first) = first.take() {
                    let _ = first.send(Err(e));
                    return;
                }
                // Releases the device now, and hides the overlay instead of freezing it.
                stream = None;
                shared.clear();
                // Sleeping on the channel ends the wait the moment the camera is dropped.
                if matches!(stopped.recv_timeout(retry), Err(mpsc::RecvTimeoutError::Disconnected)) {
                    return;
                }
            }
        }
        if matches!(stopped.try_recv(), Err(mpsc::TryRecvError::Disconnected)) {
            return;
        }
    }
}

/// A source of pictures that can fail at any time.
trait Reader {
    /// Waits for the next picture. `None` is a gap in the stream, not an error.
    fn next(&mut self, pool: &mut Vec<Arc<CameraFrame>>) -> Result<Option<Arc<CameraFrame>>>;
}

fn startup() -> Result<MediaFoundation> {
    MediaFoundation::start(MFSTARTUP_FULL).map_err(|e| Error::platform("Starting Media Foundation", e))
}

/// What the reader delivers.
struct Output {
    format: PixelFormat,
    color: Yuv,
    w: u32,
    h: u32,
    /// Bytes from one row to the next when the buffer does not say; negative for bottom-up pictures.
    pitch: isize,
}

/// An open camera with its format negotiated.
struct Stream {
    reader: IMFSourceReader,
    source: IMFMediaSource,
    activate: IMFActivate,
    out: Output,
    /// The last capture time taken from the device.
    last: i64,
}

impl Stream {
    fn open(id: &mut String) -> Result<Self> {
        let devices = devices()?;
        let ids: Vec<String> = devices.iter().map(symlink).collect();
        let activate = choose(&ids, id).and_then(|i| devices.into_iter().nth(i)).ok_or(Error::DeviceLost("camera"))?;
        let source: IMFMediaSource = unsafe { activate.ActivateObject() }.map_err(to_error)?;
        match negotiate(&source) {
            Ok((reader, out)) => Ok(Self { reader, source, activate, out, last: 0 }),
            Err(e) => {
                let _ = unsafe { source.Shutdown() };
                let _ = unsafe { activate.ShutdownObject() };
                Err(to_error(e))
            }
        }
    }
}

impl Reader for Stream {
    /// Copies the next picture into a free frame of `pool`.
    fn next(&mut self, pool: &mut Vec<Arc<CameraFrame>>) -> Result<Option<Arc<CameraFrame>>> {
        let (mut flags, mut sample) = (0, None);
        unsafe { self.reader.ReadSample(VIDEO, 0, None, Some(&mut flags), None, Some(&mut sample)) }
            .map_err(to_error)?;
        if flags & (MF_SOURCE_READERF_ERROR.0 | MF_SOURCE_READERF_ENDOFSTREAM.0) as u32 != 0 {
            return Err(Error::DeviceLost("camera"));
        }
        if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
            self.out = current(&self.reader).map_err(to_error)?;
        }
        let Some(sample) = sample else { return Ok(None) };
        let arrival = now();
        // Capture sources put the driver's time on the QPC clock into the attribute; the sample time usually
        // counts from the start of streaming, which `capture_time` rejects. Both are in 100 ns.
        let device = unsafe { sample.GetUINT64(&MFSampleExtension_DeviceTimestamp) }
            .map(|t| t as i64)
            .or_else(|_| unsafe { sample.GetSampleTime() });
        let at = capture_time(device.ok().map(|t| t.saturating_mul(100)), arrival, &mut self.last);
        let buffer = unsafe { sample.ConvertToContiguousBuffer() }.map_err(to_error)?;
        let picture = Locked::new(&buffer, self.out.pitch).map_err(to_error)?;

        let Output { format, w, h, .. } = self.out;
        let (w, h) = (w as usize, h as usize);
        let stride = if format == PixelFormat::Yuy2 { w * 2 } else { w };
        let rows = if format == PixelFormat::Nv12 { h + h / 2 } else { h };
        let Some(luma_rows) = luma_rows(format, h, picture.len / picture.pitch.unsigned_abs().max(1)) else {
            return Ok(None); // a truncated buffer
        };
        let i = free_frame(pool, &self.out, stride * rows);
        let frame = Arc::get_mut(&mut pool[i]).expect("free_frame returns a frame nobody else holds");
        (frame.at, frame.color) = (at, self.out.color);
        for (row, out) in frame.data.chunks_exact_mut(stride).enumerate() {
            // SAFETY: both rows lie inside the locked buffer, which stays locked until `picture` drops.
            out.copy_from_slice(unsafe { picture.row(if row < h { row } else { luma_rows + row - h }, stride) });
        }
        Ok(Some(pool[i].clone()))
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // Releases the device, and with it the camera light.
        let _ = unsafe { self.source.Shutdown() };
        let _ = unsafe { self.activate.ShutdownObject() };
    }
}

/// Which of the listed cameras to open. An empty `wanted` takes the first and names it, so that a reopen after an
/// unplug finds that camera or none.
fn choose(ids: &[String], wanted: &mut String) -> Option<usize> {
    let i = ids.iter().position(|id| wanted.is_empty() || id == wanted)?;
    wanted.clone_from(&ids[i]);
    Some(i)
}

/// The row where the chroma plane starts, if a buffer of `buffer_rows` rows holds the whole picture. A decoder
/// may pad the luma plane (1080 lines as 1088), and the chroma plane starts after the padding.
fn luma_rows(format: PixelFormat, h: usize, buffer_rows: usize) -> Option<usize> {
    let nv12 = format == PixelFormat::Nv12;
    let luma = if nv12 { (buffer_rows * 2 / 3).max(h) } else { h };
    (buffer_rows >= luma + if nv12 { h / 2 } else { 0 }).then_some(luma)
}

/// A frame of this size that no consumer holds any more, or a new one. Consumers keep at most a
/// couple of frames, so the pool stays at a handful.
fn free_frame(pool: &mut Vec<Arc<CameraFrame>>, out: &Output, len: usize) -> usize {
    let same = |f: &CameraFrame| (f.format, f.w, f.h) == (out.format, out.w, out.h);
    pool.retain(|f| same(f));
    if let Some(i) = pool.iter_mut().position(|f| Arc::get_mut(f).is_some()) {
        return i;
    }
    let stride = if out.format == PixelFormat::Yuy2 { out.w as usize * 2 } else { out.w as usize };
    pool.push(Arc::new(CameraFrame {
        at: 0,
        format: out.format,
        color: Default::default(),
        w: out.w,
        h: out.h,
        stride,
        data: vec![0; len],
    }));
    pool.len() - 1
}

/// A locked picture buffer: the first row, the signed distance between rows and the buffer size.
struct Locked<'a> {
    buffer: &'a IMFMediaBuffer,
    flat: Option<IMF2DBuffer>,
    first: *const u8,
    pitch: isize,
    len: usize,
}

impl<'a> Locked<'a> {
    fn new(buffer: &'a IMFMediaBuffer, default_pitch: isize) -> windows::core::Result<Self> {
        if let Ok(flat) = buffer.cast::<IMF2DBuffer>() {
            let (mut first, mut pitch) = (ptr::null_mut(), 0);
            unsafe { flat.Lock2D(&mut first, &mut pitch)? };
            let len = unsafe { flat.GetContiguousLength() }.unwrap_or(0) as usize;
            return Ok(Self { buffer, flat: Some(flat), first, pitch: pitch as isize, len });
        }
        let (mut first, mut len) = (ptr::null_mut(), 0);
        unsafe { buffer.Lock(&mut first, None, Some(&mut len))? };
        Ok(Self { buffer, flat: None, first, pitch: default_pitch, len: len as usize })
    }

    /// # Safety
    /// `row * pitch + len` must lie inside the buffer.
    unsafe fn row(&self, row: usize, len: usize) -> &[u8] {
        unsafe { slice::from_raw_parts(self.first.offset(row as isize * self.pitch), len) }
    }
}

impl Drop for Locked<'_> {
    fn drop(&mut self) {
        let _ = match &self.flat {
            Some(flat) => unsafe { flat.Unlock2D() },
            None => unsafe { self.buffer.Unlock() },
        };
    }
}

fn negotiate(source: &IMFMediaSource) -> windows::core::Result<(IMFSourceReader, Output)> {
    let mut attributes = None;
    unsafe { MFCreateAttributes(&mut attributes, 1)? };
    let attributes = attributes.expect("MFCreateAttributes fills its output on success");
    // Lets the reader decode MJPEG, or convert whatever else, to the format asked for.
    unsafe { attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)? };
    let reader = unsafe { MFCreateSourceReaderFromMediaSource(source, &attributes)? };
    let natives: Vec<IMFMediaType> = (0..).map_while(|i| unsafe { reader.GetNativeMediaType(VIDEO, i) }.ok()).collect();
    let modes = natives.iter().map(mode).collect::<windows::core::Result<Vec<_>>>()?;
    let best = pick(&modes).ok_or(windows::core::Error::from(MF_E_INVALIDMEDIATYPE))?;
    if modes[best].codec == Codec::Other {
        let wanted = unsafe { MFCreateMediaType()? };
        unsafe {
            wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            wanted.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            wanted.SetUINT64(&MF_MT_FRAME_SIZE, pack(modes[best].w, modes[best].h))?;
            wanted.SetUINT64(&MF_MT_FRAME_RATE, natives[best].GetUINT64(&MF_MT_FRAME_RATE)?)?;
            reader.SetCurrentMediaType(VIDEO, None, &wanted)?;
        }
    } else {
        unsafe { reader.SetCurrentMediaType(VIDEO, None, &natives[best])? };
    }
    let out = current(&reader)?;
    Ok((reader, out))
}

fn current(reader: &IMFSourceReader) -> windows::core::Result<Output> {
    let t = unsafe { reader.GetCurrentMediaType(VIDEO)? };
    let format = match unsafe { t.GetGUID(&MF_MT_SUBTYPE)? } {
        s if s == MFVideoFormat_NV12 => PixelFormat::Nv12,
        s if s == MFVideoFormat_YUY2 => PixelFormat::Yuy2,
        _ => return Err(MF_E_INVALIDMEDIATYPE.into()),
    };
    let size = unsafe { t.GetUINT64(&MF_MT_FRAME_SIZE)? };
    let (w, h) = ((size >> 32) as u32, size as u32);
    let bytes = if format == PixelFormat::Yuy2 { 2 } else { 1 };
    let pitch = unsafe { t.GetUINT32(&MF_MT_DEFAULT_STRIDE) }.map_or(w as isize * bytes, |s| s as i32 as isize);
    // Absent attributes mean what UVC means by saying nothing. Media Foundation's MJPEG decoder states full range.
    let color = Yuv {
        bt709: unsafe { t.GetUINT32(&MF_MT_YUV_MATRIX) }.is_ok_and(|m| m as i32 == MFVideoTransferMatrix_BT709.0),
        full_range: unsafe { t.GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE) }
            .is_ok_and(|r| r as i32 == MFNominalRange_0_255.0),
    };
    Ok(Output { format, color, w, h, pitch })
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Codec {
    Nv12,
    Yuy2,
    /// Decoded or converted to NV12 by Media Foundation.
    Other,
}

#[derive(Clone, Copy, Debug)]
struct Mode {
    codec: Codec,
    w: u32,
    h: u32,
    fps: f32,
}

fn mode(t: &IMFMediaType) -> windows::core::Result<Mode> {
    let subtype = unsafe { t.GetGUID(&MF_MT_SUBTYPE)? };
    let codec = match subtype {
        s if s == MFVideoFormat_NV12 => Codec::Nv12,
        s if s == MFVideoFormat_YUY2 => Codec::Yuy2,
        _ => Codec::Other,
    };
    let size = unsafe { t.GetUINT64(&MF_MT_FRAME_SIZE)? };
    let rate = unsafe { t.GetUINT64(&MF_MT_FRAME_RATE) }.unwrap_or(0);
    Ok(Mode { codec, w: (size >> 32) as u32, h: size as u32, fps: (rate >> 32) as f32 / (rate as u32).max(1) as f32 })
}

/// The mode closest to 1280x720 at 30 fps. NV12 and YUY2 are preferred, because they need no
/// conversion, unless only a compressed mode reaches 720 lines at 24 fps.
fn pick(modes: &[Mode]) -> Option<usize> {
    let key = |m: &Mode| {
        let (w, h, fps) = (m.w as f32, m.h as f32, m.fps.max(0.1));
        let good = m.h >= 720 && m.fps >= 24.0;
        let cost = (w * h / (1280.0 * 720.0)).ln().abs()
            + (fps / 30.0).ln().abs()
            + 0.5 * (w / h / (16.0 / 9.0)).ln().abs()
            + if m.codec == Codec::Yuy2 { 0.02 } else { 0.0 }; // NV12 is what the compositor wants
        (!good, m.codec == Codec::Other, (cost * 1000.0) as u32)
    };
    (0..modes.len()).filter(|&i| modes[i].w > 0 && modes[i].h > 0).min_by_key(|&i| key(&modes[i]))
}

fn devices() -> Result<Vec<IMFActivate>> {
    let fail = |e| Error::platform("Listing cameras", e);
    let mut attributes = None;
    unsafe { MFCreateAttributes(&mut attributes, 1) }.map_err(fail)?;
    let attributes = attributes.expect("MFCreateAttributes fills its output on success");
    unsafe { attributes.SetGUID(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID) }
        .map_err(fail)?;
    let (mut list, mut count) = (ptr::null_mut(), 0);
    unsafe { MFEnumDeviceSources(&attributes, &mut list, &mut count) }.map_err(fail)?;
    // SAFETY: on success `list` holds `count` activates in COM task memory that we now own.
    let devices = (0..count as usize).filter_map(|i| unsafe { (*list.add(i)).take() }).collect();
    unsafe { CoTaskMemFree(Some(list.cast())) };
    Ok(devices)
}

fn symlink(device: &IMFActivate) -> String {
    text(device, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK)
}

fn text(device: &IMFActivate, key: &GUID) -> String {
    let (mut text, mut len) = (PWSTR::null(), 0);
    if unsafe { device.GetAllocatedString(key, &mut text, &mut len) }.is_err() {
        return String::new();
    }
    let string = unsafe { text.to_string() }.unwrap_or_default();
    unsafe { CoTaskMemFree(Some(text.0.cast())) };
    string
}

fn to_error(e: windows::core::Error) -> Error {
    match e.code() {
        E_ACCESSDENIED => Error::PermissionDenied("camera"),
        MF_E_VIDEO_RECORDING_DEVICE_INVALIDATED
        | MF_E_VIDEO_RECORDING_DEVICE_PREEMPTED
        | MF_E_HW_MFT_FAILED_START_STREAMING
        | MF_E_NOT_FOUND => Error::DeviceLost("camera"),
        _ => Error::platform("The camera", e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reopen_keeps_to_the_camera_that_was_the_default_at_the_start() {
        let ids = ["external".to_owned(), "built-in".to_owned()];
        let mut wanted = String::new();
        assert_eq!(choose(&ids, &mut wanted), Some(0));
        assert_eq!(choose(&ids[1..], &mut wanted), None, "unplugged: no other camera takes its place");
        assert_eq!(choose(&ids, &mut wanted), Some(0));
    }
    use std::time::Instant;

    fn m(codec: Codec, w: u32, h: u32, fps: f32) -> Mode {
        Mode { codec, w, h, fps }
    }

    #[test]
    fn picks_the_mode_closest_to_720p30_and_converts_only_when_needed() {
        use Codec::*;
        let pick = |modes: &[Mode]| pick(modes).unwrap();
        assert_eq!(pick(&[m(Nv12, 640, 480, 30.0), m(Nv12, 1280, 720, 30.0), m(Nv12, 640, 360, 30.0)]), 1);
        assert_eq!(pick(&[m(Yuy2, 1280, 720, 30.0), m(Nv12, 1280, 720, 30.0)]), 1);
        // MJPEG at 1080p is farther away than raw 720p.
        assert_eq!(pick(&[m(Other, 1920, 1080, 30.0), m(Yuy2, 1280, 720, 30.0)]), 1);
        // Raw YUY2 only reaches 5 fps at 720p, so MJPEG wins.
        assert_eq!(pick(&[m(Yuy2, 1280, 720, 5.0), m(Yuy2, 640, 480, 30.0), m(Other, 1280, 720, 30.0)]), 2);
        // Nothing reaches 720p at 24 fps: closest wins, raw first.
        assert_eq!(pick(&[m(Other, 640, 480, 30.0), m(Nv12, 640, 480, 30.0)]), 1);
        assert_eq!(pick(&[m(Other, 3840, 2160, 30.0), m(Other, 1920, 1080, 60.0)]), 1);
        assert_eq!(super::pick(&[]), None);
    }

    #[test]
    fn a_buffer_must_hold_the_chroma_rows_too() {
        use PixelFormat::*;
        assert_eq!(luma_rows(Nv12, 1080, 1620), Some(1080));
        assert_eq!(luma_rows(Nv12, 1080, 1632), Some(1088), "padded luma");
        assert_eq!(luma_rows(Nv12, 1080, 1080), None, "luma only");
        assert_eq!(luma_rows(Nv12, 720, 1079), None);
        assert_eq!(luma_rows(Yuy2, 720, 720), Some(720));
        assert_eq!(luma_rows(Yuy2, 720, 719), None);
    }

    /// The only device here is the laptop camera; without one (CI) the test has nothing to check.
    fn camera() -> Option<Arc<dyn Camera>> {
        match open_camera("") {
            Ok(c) => Some(c),
            Err(Error::DeviceLost("camera")) | Err(Error::PermissionDenied("camera")) => None,
            Err(e) => panic!("{e}"),
        }
    }

    #[test]
    #[ignore = "switches the real camera on"]
    fn delivers_numbered_pictures_with_correct_geometry_and_stops_on_drop() {
        let Some(camera) = camera() else { return };
        let (first, frame) = camera.latest().expect("open waits for the first picture");
        assert_eq!(frame.format, PixelFormat::Nv12);
        assert!(frame.h >= 360 && frame.stride == frame.w as usize);
        assert_eq!(frame.data.len(), frame.w as usize * frame.h as usize * 3 / 2);
        let mut seen = vec![first];
        let end = Instant::now() + Duration::from_secs(2);
        while Instant::now() < end {
            let (n, _) = camera.latest().unwrap();
            if seen.last() != Some(&n) {
                seen.push(n);
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(seen.windows(2).all(|w| w[1] > w[0]) && seen.len() >= 5, "{seen:?}");
        let begin = Instant::now();
        drop(camera);
        // Stopping the stream takes the driver 0.3 to 0.5 s; the camera light goes out with it.
        assert!(begin.elapsed() < Duration::from_millis(1500), "{:?}", begin.elapsed());
        // The device is free again at once.
        assert!(open_camera("").is_ok());
    }

    #[test]
    fn a_lost_camera_hides_the_picture_and_comes_back_by_itself() {
        // Three pictures, then the device vanishes; the first reopening fails, the second works.
        struct Fake(u32);
        impl Reader for Fake {
            fn next(&mut self, _: &mut Vec<Arc<CameraFrame>>) -> Result<Option<Arc<CameraFrame>>> {
                thread::sleep(Duration::from_millis(5));
                self.0 = self.0.checked_sub(1).ok_or(Error::DeviceLost("camera"))?;
                let frame = CameraFrame {
                    at: 0,
                    format: PixelFormat::Nv12,
                    color: Default::default(),
                    w: 2,
                    h: 2,
                    stride: 2,
                    data: vec![0; 6],
                };
                Ok(Some(Arc::new(frame)))
            }
        }
        let shared = Arc::new(Latest::default());
        let (stop, stopped) = mpsc::channel();
        let (first, opened) = mpsc::sync_channel(1);
        let mut attempts = 0;
        let worker = {
            let shared = shared.clone();
            thread::spawn(move || {
                let open = || {
                    attempts += 1;
                    match attempts {
                        2 => Err(Error::DeviceLost("camera")),
                        1 => Ok(Fake(3)),
                        _ => Ok(Fake(u32::MAX)),
                    }
                };
                run(open, &shared, &stopped, first, Duration::from_millis(50));
            })
        };
        opened.recv().unwrap().unwrap();
        let webcam = Webcam { shared, stop: Some(stop), thread: None };
        let numbers = |until: fn(Option<u64>) -> bool| {
            let end = Instant::now() + Duration::from_secs(3);
            while Instant::now() < end {
                let n = webcam.latest().map(|l| l.0);
                if until(n) {
                    return n;
                }
                thread::sleep(Duration::from_millis(2));
            }
            panic!("timed out");
        };
        numbers(|n| n.is_none()); // after three pictures the overlay disappears
        // Numbering goes on where it stopped instead of starting again.
        assert!(numbers(|n| n.is_some()).unwrap() > 3);
        drop(webcam); // closes the channel
        worker.join().unwrap();
    }

    #[test]
    fn lists_the_cameras_and_an_unknown_id_is_lost() {
        let names = cameras().unwrap();
        assert!(names.iter().all(|d| !d.id.is_empty() && !d.name.is_empty()), "{names:?}");
        assert!(matches!(open_camera("no-such-camera"), Err(Error::DeviceLost("camera"))));
    }
}
