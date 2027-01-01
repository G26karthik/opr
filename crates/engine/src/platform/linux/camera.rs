//! Webcams through V4L2. Raw YUYV and NV12 are used as they come; MJPEG, which most cameras need
//! for 720p at 15 frames per second or more over USB 2, is decoded here.

use crate::{
    Error, Result,
    frame::{PixelFormat, Yuv},
    platform::{Device, guard, now},
    video::{Camera, CameraFrame, Latest, capture_time, free_frame},
};
use std::{
    cmp::Reverse,
    io::ErrorKind,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use v4l::{
    Device as V4l, FourCC,
    buffer::{Flags, Type},
    framesize::FrameSizeEnum,
    io::{mmap::Stream, traits::CaptureStream},
    video::Capture,
};
use zune_jpeg::{
    JpegDecoder,
    zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
};

/// The picture a camera overlay needs: sharp enough for a large overlay, cheap to convert.
const MIN_HEIGHT: u32 = 720;
const MIN_FPS: u32 = 15;
const MAX_FPS: u32 = 30;
/// A stalled camera is noticed this often, which also bounds how long closing it takes.
const POLL: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Nv12,
    Yuyv,
    Mjpeg,
}

impl Kind {
    fn fourcc(self) -> FourCC {
        FourCC::new(match self {
            Self::Nv12 => b"NV12",
            Self::Yuyv => b"YUYV",
            Self::Mjpeg => b"MJPG",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Mode {
    kind: Kind,
    w: u32,
    h: u32,
    fps: u32,
}

/// Raw formats at the smallest size that is good enough, MJPEG at the same measure when no raw
/// format is, else the largest mode that still moves.
fn choose(modes: &[Mode]) -> Option<Mode> {
    let enough = |m: &&Mode| m.h >= MIN_HEIGHT && m.fps >= MIN_FPS;
    let smallest = |raw: bool| {
        let rank = |m: &&Mode| (m.w * m.h, Reverse(m.fps), m.kind);
        modes.iter().filter(enough).filter(|m| (m.kind != Kind::Mjpeg) == raw).min_by_key(rank)
    };
    let moving = modes.iter().filter(|m| m.fps >= MIN_FPS);
    smallest(true)
        .or_else(|| smallest(false))
        .or_else(|| moving.max_by_key(|m| m.w * m.h))
        .or_else(|| modes.iter().max_by_key(|m| m.w * m.h))
        .copied()
}

/// What the camera at `dev` offers in the formats that are used.
fn modes(dev: &V4l) -> Vec<Mode> {
    let mut modes = Vec::new();
    for kind in [Kind::Nv12, Kind::Yuyv, Kind::Mjpeg] {
        let sizes = dev.enum_framesizes(kind.fourcc()).unwrap_or_default();
        for size in sizes.into_iter().map(|s| s.size) {
            let candidates = match size {
                FrameSizeEnum::Discrete(d) => vec![(d.width, d.height)],
                // Continuous ranges are rare; 720p if it fits, else the largest.
                FrameSizeEnum::Stepwise(s) => {
                    let fits =
                        (s.min_width..=s.max_width).contains(&1280) && (s.min_height..=s.max_height).contains(&720);
                    vec![if fits { (1280, 720) } else { (s.max_width, s.max_height) }]
                }
            };
            for (w, h) in candidates {
                let intervals = dev.enum_frameintervals(kind.fourcc(), w, h).unwrap_or_default();
                let fastest = intervals.iter().filter_map(|i| match &i.interval {
                    v4l::frameinterval::FrameIntervalEnum::Discrete(f) if f.numerator > 0 => {
                        Some(f.denominator / f.numerator)
                    }
                    _ => None,
                });
                modes.push(Mode { kind, w, h, fps: fastest.max().unwrap_or(MAX_FPS).min(MAX_FPS) });
            }
        }
    }
    modes
}

pub fn cameras() -> Result<Vec<Device>> {
    if !guard::devices() {
        return Ok(Vec::new());
    }
    let mut nodes = v4l::context::enum_devices();
    nodes.sort_by_key(v4l::context::Node::index);
    Ok(nodes
        .into_iter()
        .filter_map(|node| {
            let dev = V4l::with_path(node.path()).ok()?;
            // A camera has a second node for metadata, which lists no picture formats.
            if modes(&dev).is_empty() {
                return None;
            }
            Some(Device { id: node.path().to_str()?.to_owned(), name: dev.query_caps().ok()?.card })
        })
        .collect())
}

/// An empty `id` is the first camera.
pub fn open_camera(id: &str) -> Result<Arc<dyn Camera>> {
    if !guard::devices() {
        return Err(Error::DeviceLost("camera"));
    }
    let id = if id.is_empty() {
        cameras()?.into_iter().next().ok_or(Error::DeviceLost("camera"))?.id
    } else {
        id.to_owned()
    };
    let shared = Arc::new(Latest::default());
    let stop = Arc::new(AtomicBool::new(false));
    let (ready, started) = mpsc::channel();
    let thread = {
        let (shared, stop) = (shared.clone(), stop.clone());
        thread::Builder::new().name("opr-camera".into()).spawn(move || run(&id, &shared, &stop, &ready))?
    };
    match started.recv() {
        Ok(Ok(())) => Ok(Arc::new(Webcam { latest: shared, stop, thread: Some(thread) })),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(Error::platform("Opening the camera", "the camera thread ended")),
    }
}

struct Webcam {
    latest: Arc<Latest>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Camera for Webcam {
    fn latest(&self) -> Option<(u64, Arc<CameraFrame>)> {
        self.latest.get()
    }
    fn delay(&self) -> Option<i64> {
        self.latest.delay()
    }
}

impl Drop for Webcam {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn io_error(e: std::io::Error) -> Error {
    match e.kind() {
        ErrorKind::PermissionDenied => Error::PermissionDenied("camera"),
        ErrorKind::NotFound | ErrorKind::ResourceBusy => Error::DeviceLost("camera"),
        _ => Error::platform("Opening the camera", e),
    }
}

/// Opens the camera, reports the outcome, then delivers pictures until told to stop. A camera that
/// disappears leaves no picture behind, so its overlay disappears, and is reopened when it returns.
fn run(path: &str, latest: &Latest, stop: &AtomicBool, ready: &mpsc::Sender<Result<()>>) {
    let (mut stream, mut kind, mut format) = match open(path) {
        Ok(opened) => opened,
        Err(e) => return drop(ready.send(Err(e))),
    };
    let _ = ready.send(Ok(()));
    let (mut pool, mut last) = (Vec::new(), 0);
    while !stop.load(Relaxed) {
        let lost = match stream.next() {
            Ok((data, meta)) => {
                // CLOCK_MONOTONIC is `now()`; a driver that stamps with another clock, or none, is not believed.
                let t = meta.timestamp;
                let device =
                    meta.flags.contains(Flags::TIMESTAMP_MONOTONIC).then(|| t.sec * 1_000_000_000 + t.usec * 1000);
                let at = capture_time(device, now(), &mut last);
                let data = &data[..(meta.bytesused as usize).min(data.len())];
                // A corrupt picture is skipped; the next one follows within a frame time.
                let (w, h, stride) = (format.width, format.height, format.stride as usize);
                if let Some(frame) = picture(&mut pool, kind, (color(&format), at), data, w, h, stride) {
                    latest.publish(frame);
                }
                false
            }
            Err(e) => e.kind() != ErrorKind::TimedOut,
        };
        if lost {
            latest.clear();
            drop(stream);
            match reopen(path, stop) {
                Some(opened) => (stream, kind, format) = opened,
                None => break,
            }
        }
    }
    latest.clear();
}

/// Tries the same device node again every `POLL` until it opens or the camera is closed.
// shortcut: a camera that returns under another /dev/video node stays closed; match by bus info if users hit it.
fn reopen(path: &str, stop: &AtomicBool) -> Option<(Stream<'static>, Kind, v4l::Format)> {
    while !stop.load(Relaxed) {
        thread::sleep(POLL);
        if let Ok(opened) = open(path) {
            return Some(opened);
        }
    }
    None
}

fn open(path: &str) -> Result<(Stream<'static>, Kind, v4l::Format)> {
    let dev = V4l::with_path(path).map_err(io_error)?;
    let mode = choose(&modes(&dev)).ok_or_else(|| Error::Unsupported("the camera offers no usable format".into()))?;
    let format = dev.set_format(&v4l::Format::new(mode.w, mode.h, mode.kind.fourcc())).map_err(io_error)?;
    let kind = [Kind::Nv12, Kind::Yuyv, Kind::Mjpeg].into_iter().find(|k| k.fourcc() == format.fourcc);
    let kind = kind.ok_or_else(|| Error::Unsupported(format!("the camera switched to {}", format.fourcc)))?;
    // The frame rate is a request: some drivers keep their own.
    let _ = dev.set_params(&v4l::video::capture::Parameters::with_fps(mode.fps));
    let mut stream = Stream::with_buffers(&dev, Type::VideoCapture, 4).map_err(io_error)?;
    stream.set_timeout(POLL);
    Ok((stream, kind, format))
}

/// What a raw picture of this format holds; unstated means BT.601 limited range, as UVC has it.
// shortcut: the v4l crate drops `ycbcr_enc`, so BT.709 is seen only where the colour space says it.
fn color(format: &v4l::Format) -> Yuv {
    Yuv {
        bt709: matches!(format.colorspace, v4l::format::Colorspace::Rec709),
        full_range: matches!(format.quantization, v4l::format::Quantization::FullRange),
    }
}

/// The picture in `data` as a frame from `pool`; `None` for a corrupt one.
fn picture(
    pool: &mut Vec<Arc<CameraFrame>>,
    kind: Kind,
    (color, at): (Yuv, i64),
    data: &[u8],
    w: u32,
    h: u32,
    stride: usize,
) -> Option<Arc<CameraFrame>> {
    let format = match kind {
        Kind::Yuyv => PixelFormat::Yuy2,
        Kind::Nv12 => PixelFormat::Nv12,
        Kind::Mjpeg => {
            let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::BGRA);
            let mut decoder = JpegDecoder::new_with_options(ZCursor::new(data), options);
            decoder.decode_headers().ok()?;
            let (w, h) = decoder.dimensions()?;
            let slot = free_frame(pool, PixelFormat::Bgra, w as u32, h as u32, w * 4);
            let frame = Arc::get_mut(slot).expect("free_frame returns a frame nobody else holds");
            frame.data.resize(decoder.output_buffer_size()?, 0);
            decoder.decode_into(&mut frame.data).ok()?;
            frame.at = at;
            return Some(slot.clone());
        }
    };
    let slot = free_frame(pool, format, w, h, stride);
    let frame = Arc::get_mut(slot).expect("free_frame returns a frame nobody else holds");
    (frame.at, frame.color) = (at, color);
    frame.data.clear();
    frame.data.extend_from_slice(data);
    Some(slot.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn reopen_keeps_trying_a_missing_camera_until_closed() {
        let stop = Arc::new(AtomicBool::new(false));
        let closer = {
            let stop = stop.clone();
            thread::spawn(move || {
                thread::sleep(POLL * 3);
                stop.store(true, Relaxed);
            })
        };
        let started = std::time::Instant::now();
        assert!(reopen("/dev/opr-missing-camera", &stop).is_none());
        assert!(started.elapsed() >= POLL * 3);
        closer.join().unwrap();
    }

    fn mode(kind: Kind, w: u32, h: u32, fps: u32) -> Mode {
        Mode { kind, w, h, fps }
    }

    #[test]
    fn raw_formats_win_when_they_are_good_enough_else_mjpeg() {
        use Kind::*;
        // A typical USB 2 camera: raw video is slow at 720p, MJPEG is fast.
        let usb2 = [
            mode(Yuyv, 640, 480, 30),
            mode(Yuyv, 1280, 720, 10),
            mode(Mjpeg, 1280, 720, 30),
            mode(Mjpeg, 1920, 1080, 30),
        ];
        assert_eq!(choose(&usb2), Some(mode(Mjpeg, 1280, 720, 30)));
        // A camera with fast raw 720p and 1080p uses the smaller raw size, NV12 before YUYV.
        let fast = [
            mode(Yuyv, 1920, 1080, 30),
            mode(Yuyv, 1280, 720, 30),
            mode(Nv12, 1280, 720, 30),
            mode(Mjpeg, 1280, 720, 30),
        ];
        assert_eq!(choose(&fast), Some(mode(Nv12, 1280, 720, 30)));
        // Nothing reaches 720p15: the largest mode that moves.
        let old = [mode(Yuyv, 320, 240, 30), mode(Yuyv, 640, 480, 30), mode(Yuyv, 800, 600, 5)];
        assert_eq!(choose(&old), Some(mode(Yuyv, 640, 480, 30)));
        assert_eq!(choose(&[]), None);
    }

    #[test]
    fn mjpeg_pictures_decode_to_bgra() {
        let Some(ffmpeg) = crate::testing::tool("ffmpeg") else {
            return eprintln!("skipped: no ffmpeg to make a JPEG with");
        };
        let jpeg = Command::new(ffmpeg)
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=0x2060e0:s=64x48",
                "-frames:v",
                "1",
                "-f",
                "mjpeg",
                "-",
            ])
            .output()
            .unwrap()
            .stdout;
        let mut pool = Vec::new();
        let frame = picture(&mut pool, Kind::Mjpeg, (Yuv::default(), 0), &jpeg, 0, 0, 0).expect("a valid JPEG decodes");
        assert_eq!((frame.format, frame.w, frame.h, frame.stride), (PixelFormat::Bgra, 64, 48, 256));
        let pixel = &frame.data[(24 * 64 + 32) * 4..][..4];
        assert!(pixel[0].abs_diff(0xe0) < 8 && pixel[1].abs_diff(0x60) < 8 && pixel[2].abs_diff(0x20) < 8, "{pixel:?}");
        assert!(picture(&mut pool, Kind::Mjpeg, (Yuv::default(), 0), b"not a jpeg", 0, 0, 0).is_none());
        // A second picture lands in the frame the first one left behind.
        let first = frame.data.as_ptr();
        drop(frame);
        let again = picture(&mut pool, Kind::Mjpeg, (Yuv::default(), 0), &jpeg, 0, 0, 0).unwrap();
        assert_eq!((again.data.as_ptr(), pool.len()), (first, 1));
    }

    #[test]
    fn raw_pictures_reuse_frames_that_nobody_holds() {
        let mut pool = Vec::new();
        let (a, b) = ([1u8; 8], [2u8; 8]);
        let first = picture(&mut pool, Kind::Yuyv, (Yuv::default(), 0), &a, 2, 2, 4).unwrap();
        let kept = first.data.as_ptr();
        // A frame a reader still holds is not overwritten.
        let second = picture(&mut pool, Kind::Yuyv, (Yuv::default(), 0), &b, 2, 2, 4).unwrap();
        assert_eq!((first.data.as_slice(), second.data.as_slice(), pool.len()), (&a[..], &b[..], 2));
        drop((first, second));
        let third = picture(&mut pool, Kind::Yuyv, (Yuv::default(), 0), &b[..6], 2, 2, 4).unwrap();
        assert_eq!((third.data.as_slice(), pool.len()), (&b[..6], 2));
        assert_eq!(third.data.as_ptr(), kept);
        // A new shape starts a new pool.
        picture(&mut pool, Kind::Nv12, (Yuv::default(), 0), &a, 4, 1, 4).unwrap();
        assert_eq!(pool.len(), 1);
    }
}
