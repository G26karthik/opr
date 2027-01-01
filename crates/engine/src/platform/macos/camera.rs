//! Webcams through AVFoundation.

use super::{
    Unchecked, access,
    capture::{Capture, Media},
};
use crate::{
    Error, Result,
    frame::PixelFormat,
    platform::{Device, guard, now},
    video::{Camera, CameraFrame, Latest, capture_time, free_frame},
};
use objc2::rc::Retained;
use objc2_av_foundation::AVCaptureDevice;
use objc2_core_media::CMSampleBuffer;
use objc2_core_video::{
    CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight, CVPixelBufferGetWidth,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
};
use objc2_foundation::NSString;
use std::{
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

/// How often the camera's connection is checked, and a lost camera is looked for again.
const POLL: Duration = Duration::from_millis(500);

/// The devices of one media type, the default first.
pub(super) fn devices(media: Media) -> Vec<Retained<AVCaptureDevice>> {
    if !guard::devices() {
        return Vec::new();
    }
    // SAFETY: plain class methods. The discovery-session API would add iPhones and virtual devices
    // but needs constants newer than macOS 13, whose absence would stop the app from launching there.
    #[allow(deprecated)]
    let mut list: Vec<_> = unsafe { AVCaptureDevice::devicesWithMediaType(media.av()) }
        .iter()
        .filter(|d| unsafe { d.isConnected() })
        .collect();
    if let Some(default) = unsafe { AVCaptureDevice::defaultDeviceWithMediaType(media.av()) } {
        list.sort_by_key(|d| *d != default);
    }
    list
}

pub(super) fn list(media: Media) -> Vec<Device> {
    // SAFETY: plain property reads.
    devices(media)
        .iter()
        .map(|d| unsafe { Device { id: d.uniqueID().to_string(), name: d.localizedName().to_string() } })
        .collect()
}

/// The device with this id; an empty id is the default one.
pub(super) fn find(media: Media, id: &str, what: &'static str) -> Result<Retained<AVCaptureDevice>> {
    if !guard::devices() {
        return Err(Error::DeviceLost(what));
    }
    access::request_av(media.av(), what)?;
    // SAFETY: plain class methods.
    let device = unsafe {
        if id.is_empty() {
            AVCaptureDevice::defaultDeviceWithMediaType(media.av())
        } else {
            AVCaptureDevice::deviceWithUniqueID(&NSString::from_str(id))
        }
    };
    device.ok_or(Error::DeviceLost(what))
}

pub fn cameras() -> Result<Vec<Device>> {
    Ok(list(Media::Camera))
}

pub fn open_camera(id: &str) -> Result<Arc<dyn Camera>> {
    let device = find(Media::Camera, id, "camera")?;
    // An empty id is resolved here, once: after an unplug the default is another camera.
    // SAFETY: a plain property read.
    let id = unsafe { device.uniqueID() }.to_string();
    let latest = Arc::new(Latest::default());
    let capture = start(device, &latest)?;
    let stop = Arc::new(AtomicBool::new(false));
    let (sink, halt) = (latest.clone(), stop.clone());
    let watch =
        thread::Builder::new().name("opr-camera-watch".into()).spawn(move || watch(capture, &id, &sink, &halt))?;
    Ok(Arc::new(Webcam { latest, stop, watch: Some(watch) }))
}

fn start(device: Retained<AVCaptureDevice>, latest: &Arc<Latest>) -> Result<Unchecked<Capture>> {
    // The capture queue is serial, so the lock is never contended; it only makes the callback `Sync`.
    let (sink, state) = (latest.clone(), Mutex::new((Vec::new(), 0)));
    Capture::start(device, Media::Camera, "camera", move |sample, at| store(&sink, &state, sample, at)).map(Unchecked)
}

/// Owns the session: when the camera disconnects the session ends, and the same camera is opened again
/// once it is back, checked every `POLL`.
// shortcut: polls isConnected instead of observing AVCaptureDeviceWasDisconnectedNotification; up to 0.5 s later, no observer to manage.
// A session interrupted while the device stays connected (another app took it) is not restarted; its pictures stop and go stale.
fn watch(capture: Unchecked<Capture>, id: &str, latest: &Arc<Latest>, stop: &AtomicBool) {
    let mut capture = Some(capture);
    while !stop.load(Relaxed) {
        thread::sleep(POLL);
        match &capture {
            // SAFETY: a plain property read.
            Some(c) if !unsafe { c.0.device.isConnected() } => {
                capture = None;
                latest.clear();
            }
            Some(_) => {}
            None => {
                let back = find(Media::Camera, id, "camera").ok().filter(|d| unsafe { d.isConnected() });
                capture = back.and_then(|d| start(d, latest).ok());
            }
        }
    }
}

/// Runs on the capture queue. `stamp` is the sample's presentation time on the host clock, which is `now()`'s.
fn store(latest: &Latest, state: &Mutex<(Vec<Arc<CameraFrame>>, i64)>, sample: &CMSampleBuffer, stamp: i64) {
    let arrival = now();
    // SAFETY: the pixel buffer belongs to the sample and stays valid for this call; its memory
    // is read only between the lock and the unlock.
    let frame = unsafe {
        let Some(image) = sample.image_buffer() else { return };
        if CVPixelBufferLockBaseAddress(&image, CVPixelBufferLockFlags::ReadOnly) != 0 {
            return;
        }
        let (w, h, stride) =
            (CVPixelBufferGetWidth(&image), CVPixelBufferGetHeight(&image), CVPixelBufferGetBytesPerRow(&image));
        let base = CVPixelBufferGetBaseAddress(&image);
        let frame = (!base.is_null()).then(|| {
            let (pool, last) = &mut *state.lock().unwrap_or_else(PoisonError::into_inner);
            let slot = free_frame(pool, PixelFormat::Bgra, w as u32, h as u32, stride);
            let picture = Arc::get_mut(slot).expect("free_frame returns a frame nobody else holds");
            picture.at = capture_time(Some(stamp), arrival, last);
            picture.data.clear();
            picture.data.extend_from_slice(std::slice::from_raw_parts(base.cast::<u8>(), stride * h));
            slot.clone()
        });
        CVPixelBufferUnlockBaseAddress(&image, CVPixelBufferLockFlags::ReadOnly);
        frame
    };
    if let Some(frame) = frame {
        latest.publish(frame);
    }
}

struct Webcam {
    latest: Arc<Latest>,
    stop: Arc<AtomicBool>,
    /// Holds the session; ending it stops the session.
    watch: Option<JoinHandle<()>>,
}

impl Drop for Webcam {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(watch) = self.watch.take() {
            let _ = watch.join();
        }
        self.latest.clear();
    }
}

impl Camera for Webcam {
    fn latest(&self) -> Option<(u64, Arc<CameraFrame>)> {
        self.latest.get()
    }
    fn delay(&self) -> Option<i64> {
        self.latest.delay()
    }
}
