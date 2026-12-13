//! Webcams through AVFoundation.

use super::{
    Unchecked, access,
    capture::{Capture, Media},
};
use crate::{
    Error, Result,
    frame::PixelFormat,
    platform::Device,
    video::{Camera, CameraFrame, Latest},
};
use objc2::rc::Retained;
use objc2_av_foundation::AVCaptureDevice;
use objc2_core_media::CMSampleBuffer;
use objc2_core_video::{
    CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight, CVPixelBufferGetWidth,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
};
use objc2_foundation::NSString;
use std::sync::Arc;

/// The devices of one media type, the default first.
pub(super) fn devices(media: Media) -> Vec<Retained<AVCaptureDevice>> {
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
    let latest = Arc::new(Latest::default());
    let sink = latest.clone();
    let capture = Capture::start(device, Media::Camera, "camera", move |sample, _| store(&sink, sample))?;
    Ok(Arc::new(Webcam { latest, _capture: Unchecked(capture) }))
}

/// Runs on the capture queue.
fn store(latest: &Latest, sample: &CMSampleBuffer) {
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
        let data = (!base.is_null()).then(|| std::slice::from_raw_parts(base.cast::<u8>(), stride * h).to_vec());
        CVPixelBufferUnlockBaseAddress(&image, CVPixelBufferLockFlags::ReadOnly);
        let Some(data) = data else { return };
        CameraFrame { format: PixelFormat::Bgra, w: w as u32, h: h as u32, stride, data }
    };
    latest.publish(Arc::new(frame));
}

struct Webcam {
    latest: Arc<Latest>,
    /// Stops the session when the camera is dropped.
    _capture: Unchecked<Capture>,
}

impl Camera for Webcam {
    fn latest(&self) -> Option<(u64, Arc<CameraFrame>)> {
        self.latest.get()
    }
}
