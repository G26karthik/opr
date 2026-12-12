//! One AVCaptureSession with one device and one data output, for cameras and microphones. The
//! sample buffers go to a closure on the session's queue, stamped with the host clock.

use super::{Unchecked, nanos};
use crate::{Error, Result};
use dispatch2::DispatchQueue;
use objc2::{
    AllocAnyThread, DefinedClass, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, ProtocolObject},
};
use objc2_av_foundation::{
    AVCaptureAudioDataOutput, AVCaptureAudioDataOutputSampleBufferDelegate, AVCaptureConnection, AVCaptureDevice,
    AVCaptureDeviceInput, AVCaptureOutput, AVCaptureSession, AVCaptureSessionPreset1280x720, AVCaptureVideoDataOutput,
    AVCaptureVideoDataOutputSampleBufferDelegate, AVMediaType, AVMediaTypeAudio, AVMediaTypeVideo,
};
use objc2_avf_audio::{
    AVFormatIDKey, AVLinearPCMBitDepthKey, AVLinearPCMIsBigEndianKey, AVLinearPCMIsFloatKey,
    AVLinearPCMIsNonInterleaved, AVNumberOfChannelsKey, AVSampleRateKey,
};
use objc2_core_audio_types::kAudioFormatLinearPCM;
use objc2_core_media::{CMClock, CMSampleBuffer, CMSyncConvertTime, CMTime};
use objc2_core_video::{kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_32BGRA};
use objc2_foundation::{NSDictionary, NSNumber, NSObject, NSObjectProtocol, NSString};
use std::sync::{Arc, OnceLock};

#[derive(Clone, Copy, PartialEq)]
pub enum Media {
    Camera,
    Microphone,
}

impl Media {
    pub fn av(self) -> &'static AVMediaType {
        // SAFETY: AVFoundation defines both constants on every macOS version this code runs on.
        unsafe { if self == Media::Camera { AVMediaTypeVideo } else { AVMediaTypeAudio } }
            .expect("AVFoundation media types")
    }
}

type OnSample = Box<dyn Fn(&CMSampleBuffer) + Send + Sync>;

define_class!(
    /// The delegate of both kinds of data output: they share one selector.
    #[unsafe(super(NSObject))]
    #[name = "OprCaptureSink"]
    #[ivars = OnSample]
    struct CaptureSink;

    unsafe impl NSObjectProtocol for CaptureSink {}

    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for CaptureSink {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        unsafe fn did_output(
            &self,
            _output: &AVCaptureOutput,
            sample: &CMSampleBuffer,
            _connection: &AVCaptureConnection,
        ) {
            (self.ivars())(sample);
        }
    }

    unsafe impl AVCaptureAudioDataOutputSampleBufferDelegate for CaptureSink {}
);

impl CaptureSink {
    fn new(on_sample: OnSample) -> Retained<Self> {
        let this = Self::alloc().set_ivars(on_sample);
        // SAFETY: NSObject's designated initialiser.
        unsafe { msg_send![super(this), init] }
    }
}

pub struct Capture {
    pub device: Retained<AVCaptureDevice>,
    session: Retained<AVCaptureSession>,
    _output: Retained<AVCaptureOutput>,
    _sink: Retained<CaptureSink>,
}

impl Capture {
    /// Starts the capture. `on_sample` gets each buffer with the host time of its first sample, in
    /// nanoseconds. Camera frames are BGRA; microphone blocks are 48 kHz stereo 32-bit float.
    pub fn start(
        device: Retained<AVCaptureDevice>,
        media: Media,
        what: &'static str,
        on_sample: impl Fn(&CMSampleBuffer, i64) + Send + Sync + 'static,
    ) -> Result<Self> {
        // The session's clock is only known once it runs; until then stamps are taken as host time.
        let clock = Arc::new(OnceLock::<Unchecked<Retained<CMClock>>>::new());
        let seen = clock.clone();
        let sink = CaptureSink::new(Box::new(move |sample| {
            // SAFETY: plain reads of the sample buffer and the clocks.
            let stamp = unsafe { sample.presentation_time_stamp() };
            on_sample(sample, host_nanos(stamp, seen.get().map(|c| &*c.0)));
        }));
        let lost = |_| Error::DeviceLost(what);
        // SAFETY: plain AVFoundation setup calls; the delegate is retained by this struct for as long as the output may call it.
        unsafe {
            let session = AVCaptureSession::new();
            let input = AVCaptureDeviceInput::deviceInputWithDevice_error(&device).map_err(lost)?;
            if !session.canAddInput(&input) {
                return Err(Error::DeviceLost(what));
            }
            session.addInput(&input);
            let queue = DispatchQueue::new("opr.capture", None);
            let output: Retained<AVCaptureOutput> = if media == Media::Camera {
                // 720p is plenty for an overlay, and external cameras at 4K would only cost CPU.
                if session.canSetSessionPreset(AVCaptureSessionPreset1280x720) {
                    session.setSessionPreset(AVCaptureSessionPreset1280x720);
                }
                let output = AVCaptureVideoDataOutput::new();
                // BGRA: AVFoundation converts the camera's own format and applies its colour matrix.
                let key: &NSString = &*(kCVPixelBufferPixelFormatTypeKey as *const _ as *const NSString);
                let format = NSNumber::new_u32(kCVPixelFormatType_32BGRA);
                output.setVideoSettings(Some(&NSDictionary::from_slices(&[key], &[&*format as &AnyObject])));
                output.setAlwaysDiscardsLateVideoFrames(true);
                output.setSampleBufferDelegate_queue(Some(ProtocolObject::from_ref(&*sink)), Some(&queue));
                Retained::into_super(output)
            } else {
                let output = AVCaptureAudioDataOutput::new();
                output.setAudioSettings(Some(&pcm_settings()));
                output.setSampleBufferDelegate_queue(Some(ProtocolObject::from_ref(&*sink)), Some(&queue));
                Retained::into_super(output)
            };
            if !session.canAddOutput(&output) {
                return Err(Error::DeviceLost(what));
            }
            session.addOutput(&output);
            session.startRunning();
            if let Some(c) = session.synchronizationClock() {
                let _ = clock.set(Unchecked(c));
            }
            Ok(Self { device, session, _output: output, _sink: sink })
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        // SAFETY: stopRunning may be called from any thread; it returns when the queue is idle.
        unsafe { self.session.stopRunning() };
    }
}

/// 48 kHz stereo interleaved 32-bit float: what the engine mixes, so AVFoundation does the conversion.
fn pcm_settings() -> Retained<NSDictionary<NSString, AnyObject>> {
    let (id, rate, channels, bits) = (
        NSNumber::new_u32(kAudioFormatLinearPCM),
        NSNumber::new_u32(48_000),
        NSNumber::new_i32(2),
        NSNumber::new_i32(32),
    );
    let (yes, no) = (NSNumber::new_bool(true), NSNumber::new_bool(false));
    // SAFETY: the keys are constants of AVFoundation.
    let keys = unsafe {
        [
            AVFormatIDKey,
            AVSampleRateKey,
            AVNumberOfChannelsKey,
            AVLinearPCMBitDepthKey,
            AVLinearPCMIsFloatKey,
            AVLinearPCMIsNonInterleaved,
            AVLinearPCMIsBigEndianKey,
        ]
    }
    .map(|k| k.expect("AVFoundation audio setting keys"));
    NSDictionary::from_slices(&keys, &[&*id as &AnyObject, &rate, &channels, &bits, &yes, &no, &no])
}

/// Nanoseconds of the host clock for a sample time given in the session's clock.
fn host_nanos(time: CMTime, from: Option<&CMClock>) -> i64 {
    // SAFETY: both clocks are valid for the call.
    nanos(from.map_or(time, |clock| unsafe { CMSyncConvertTime(time, clock, &CMClock::host_time_clock()) }))
}
