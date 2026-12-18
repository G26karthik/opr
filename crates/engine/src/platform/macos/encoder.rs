//! H.264 through VideoToolbox: the Mac's hardware encoder, or Apple's software one when it has none
//! or when the caller asks for it.

use crate::{
    Error, Result,
    frame::Nv12,
    platform::macos_logic::{avcc_to_annexb, cm_nanos, push_parameter_sets, qp_to_quality},
    video::{FrameHint, Nv12Encoder, PacketSink, VideoPacket},
};
use block2::RcBlock;
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_media::{
    CMSampleBuffer, CMTime, kCMFormatDescriptionColorPrimaries_ITU_R_709_2,
    kCMFormatDescriptionTransferFunction_ITU_R_709_2, kCMFormatDescriptionYCbCrMatrix_ITU_R_709_2,
    kCMSampleAttachmentKey_NotSync, kCMTimeInvalid, kCMVideoCodecType_H264,
};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferPool, CVPixelBufferUnlockBaseAddress,
    kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_video_toolbox::{
    VTCompressionSession, VTEncodeInfoFlags, VTSessionCopyProperty, VTSessionSetProperty,
    kVTCompressionPropertyKey_AllowFrameReordering, kVTCompressionPropertyKey_AverageBitRate,
    kVTCompressionPropertyKey_ColorPrimaries, kVTCompressionPropertyKey_ExpectedFrameRate,
    kVTCompressionPropertyKey_MaxFrameDelayCount, kVTCompressionPropertyKey_MaxKeyFrameInterval,
    kVTCompressionPropertyKey_ProfileLevel, kVTCompressionPropertyKey_Quality, kVTCompressionPropertyKey_RealTime,
    kVTCompressionPropertyKey_SupportsBaseFrameQP, kVTCompressionPropertyKey_TransferFunction,
    kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder, kVTCompressionPropertyKey_YCbCrMatrix,
    kVTEncodeFrameOptionKey_BaseFrameQP, kVTEncodeFrameOptionKey_ForceKeyFrame, kVTProfileLevel_H264_High_AutoLevel,
    kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder,
};
use std::{
    ffi::c_void,
    ptr::{self, NonNull},
    slice,
    sync::{Arc, Condvar, Mutex, PoisonError},
    time::Duration,
};

/// Frames handed to the encoder and not yet returned. Beyond this `encode` blocks, which is how the
/// session learns that the encoder is slow.
pub const IN_FLIGHT: usize = 3;
const STALL: Duration = Duration::from_secs(3);
/// A hardware encoder that has not returned a frame after this long holds it back until it has more.
const HELD: Duration = Duration::from_millis(250);

#[derive(Default)]
struct State {
    packets: Vec<VideoPacket>,
    in_flight: usize,
    error: Option<String>,
}

/// Where VideoToolbox's callback threads leave their results for the calling thread.
#[derive(Default)]
struct Output {
    state: Mutex<State>,
    returned: Condvar,
}

impl Output {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One frame came back: encoded, dropped or failed.
    fn returned(&self, status: i32, sample: Option<&CMSampleBuffer>) {
        let mut state = self.lock();
        state.in_flight = state.in_flight.saturating_sub(1);
        match (status, sample) {
            (0, Some(sample)) => match packet(sample) {
                Ok(p) => state.packets.push(p),
                Err(e) => state.error = Some(e.to_string()),
            },
            (0, None) => {} // dropped by the encoder: the next frame carries on
            (status, _) => state.error = Some(format!("VideoToolbox error {status}")),
        }
        self.returned.notify_all();
    }
}

pub struct VideoToolbox {
    session: CFRetained<VTCompressionSession>,
    pool: CFRetained<CVPixelBufferPool>,
    output: Arc<Output>,
    size: (u32, u32),
    fps: i32,
    /// The encoder takes a quantiser per frame (macOS 12 and later, not every encoder); otherwise
    /// the quantiser is mapped to the quality property, which is set when it changes.
    frame_qp: bool,
    quality: Option<f32>,
    hardware: bool,
}

// SAFETY: a compression session may be driven from any thread, one call at a time, and the
// callbacks only touch `Output`, which is behind a mutex.
unsafe impl Send for VideoToolbox {}

fn property_failed(name: &str, status: i32) -> Error {
    Error::platform("Starting the video encoder", format!("{name}: VideoToolbox error {status}"))
}

fn set(session: &VTCompressionSession, key: &CFString, value: &CFType) -> i32 {
    // SAFETY: both references are valid for the call.
    unsafe { VTSessionSetProperty(session, key, Some(value)) }
}

impl VideoToolbox {
    pub fn new(size: (u32, u32), fps: u32, software: bool) -> Result<Self> {
        let fps = fps.clamp(1, 240) as i32;
        let spec = CFDictionary::from_slices(
            &[unsafe { kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder }],
            &[CFBoolean::new(!software)],
        );
        // What `buffer_of` writes; an encoder would otherwise choose the format of its pool.
        let format = CFNumber::new_i32(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange as i32);
        let source = CFDictionary::from_slices(&[unsafe { kCVPixelBufferPixelFormatTypeKey }], &[&*format]);
        let mut raw = ptr::null_mut();
        // SAFETY: the output is written on success; no callback is registered because frames carry
        // their own output handler.
        let status = unsafe {
            VTCompressionSession::create(
                None,
                size.0 as i32,
                size.1 as i32,
                kCMVideoCodecType_H264,
                Some(spec.as_opaque()),
                Some(source.as_opaque()),
                None,
                None,
                ptr::null_mut(),
                NonNull::from(&mut raw),
            )
        };
        let session = NonNull::new(raw).filter(|_| status == 0).ok_or_else(|| property_failed("create", status))?;
        // SAFETY: Create returns a retained session.
        let session = unsafe { CFRetained::from_raw(session) };

        let (frame_rate, key_distance) = (CFNumber::new_i32(fps), CFNumber::new_i32(i32::MAX));
        let settings: [(&CFString, &CFType, &str); 8] = [
            // Only the scheduler makes key frames; left alone, the encoder made one every 30 frames or so.
            (unsafe { kVTCompressionPropertyKey_MaxKeyFrameInterval }, key_distance.as_ref(), "MaxKeyFrameInterval"),
            (unsafe { kVTCompressionPropertyKey_RealTime }, CFBoolean::new(true).as_ref(), "RealTime"),
            // No B-frames: presentation and decode order agree, which the muxer relies on.
            (
                unsafe { kVTCompressionPropertyKey_AllowFrameReordering },
                CFBoolean::new(false).as_ref(),
                "AllowFrameReordering",
            ),
            (
                unsafe { kVTCompressionPropertyKey_ProfileLevel },
                unsafe { kVTProfileLevel_H264_High_AutoLevel }.as_ref(),
                "ProfileLevel",
            ),
            (unsafe { kVTCompressionPropertyKey_ExpectedFrameRate }, frame_rate.as_ref(), "ExpectedFrameRate"),
            // The picture is BT.709 limited range, which the stream has to say for players to match the colours.
            (
                unsafe { kVTCompressionPropertyKey_ColorPrimaries },
                unsafe { kCMFormatDescriptionColorPrimaries_ITU_R_709_2 }.as_ref(),
                "ColorPrimaries",
            ),
            (
                unsafe { kVTCompressionPropertyKey_TransferFunction },
                unsafe { kCMFormatDescriptionTransferFunction_ITU_R_709_2 }.as_ref(),
                "TransferFunction",
            ),
            (
                unsafe { kVTCompressionPropertyKey_YCbCrMatrix },
                unsafe { kCMFormatDescriptionYCbCrMatrix_ITU_R_709_2 }.as_ref(),
                "YCbCrMatrix",
            ),
        ];
        for (key, value, name) in settings {
            let status = set(&session, key, value);
            if status != 0 {
                return Err(property_failed(name, status));
            }
        }
        // Frames are wanted at once; an encoder that does not know this is asked for them when it holds them back.
        set(&session, unsafe { kVTCompressionPropertyKey_MaxFrameDelayCount }, CFNumber::new_i32(0).as_ref());
        // SAFETY: plain calls on the session created above.
        let status = unsafe { session.prepare_to_encode_frames() };
        if status != 0 {
            return Err(property_failed("prepare", status));
        }
        let pool = unsafe { session.pixel_buffer_pool() }.ok_or_else(|| property_failed("pixel buffer pool", 0))?;
        let (hardware, frame_qp) = unsafe {
            (
                flag(&session, kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder),
                flag(&session, kVTCompressionPropertyKey_SupportsBaseFrameQP),
            )
        };
        Ok(Self { session, pool, output: Arc::default(), size, fps, frame_qp, quality: None, hardware })
    }

    /// A pool buffer holding the picture; the pool's buffers are what the encoder reads fastest.
    fn buffer_of(&self, frame: &Nv12) -> Result<CFRetained<CVPixelBuffer>> {
        let (w, h) = (frame.w as usize, frame.h as usize);
        let (luma, chroma) = frame.data.split_at(w * h);
        self.pool_buffer(|y, uv| {
            copy_plane(y, (luma, w), w, h);
            copy_plane(uv, (chroma, w), w, h / 2);
        })
    }

    /// A pool buffer whose planes `fill` writes, each given with its row stride.
    pub fn pool_buffer(
        &self,
        fill: impl FnOnce((&mut [u8], usize), (&mut [u8], usize)),
    ) -> Result<CFRetained<CVPixelBuffer>> {
        let fail = |what: &str| Error::platform("Encoding video", what.to_string());
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        let mut raw = ptr::null_mut();
        // SAFETY: the output is written on success; the buffer is locked while its planes are written, each plane holds
        // its rows of `stride` bytes, the last one at least `w` long, and the slices are not used after the unlock.
        unsafe {
            if CVPixelBufferPool::create_pixel_buffer(None, &self.pool, NonNull::from(&mut raw)) != 0 {
                return Err(fail("no pixel buffer"));
            }
            let buffer = CFRetained::from_raw(NonNull::new(raw).ok_or_else(|| fail("no pixel buffer"))?);
            if CVPixelBufferLockBaseAddress(&buffer, CVPixelBufferLockFlags(0)) != 0 {
                return Err(fail("pixel buffer lock"));
            }
            let plane = |i: usize, rows: usize| {
                let base = CVPixelBufferGetBaseAddressOfPlane(&buffer, i).cast::<u8>();
                let stride = CVPixelBufferGetBytesPerRowOfPlane(&buffer, i);
                (!base.is_null()).then(|| (slice::from_raw_parts_mut(base, (rows - 1) * stride + w), stride))
            };
            let planes = plane(0, h).zip(plane(1, h / 2));
            let filled = planes.map(|(y, uv)| fill(y, uv));
            CVPixelBufferUnlockBaseAddress(&buffer, CVPixelBufferLockFlags(0));
            filled.ok_or_else(|| fail("pixel buffer without planes"))?;
            Ok(buffer)
        }
    }

    /// Waits until the encoder has returned enough frames to take another one, or has failed.
    fn has_room(&self, limit: Duration) -> bool {
        let full = |s: &mut State| s.in_flight >= IN_FLIGHT && s.error.is_none();
        let waited = self.output.returned.wait_timeout_while(self.output.lock(), limit, full);
        !waited.unwrap_or_else(PoisonError::into_inner).1.timed_out()
    }

    /// Hands the finished packets to `sink` and reports a failure of the encoder.
    fn drain(&self, sink: PacketSink) -> Result<()> {
        let (packets, error) = {
            let mut state = self.output.lock();
            (std::mem::take(&mut state.packets), state.error.take())
        };
        for p in packets {
            sink(p)?;
        }
        error.map_or(Ok(()), |e| Err(Error::platform("Encoding video", e)))
    }
}

/// Copies `rows` rows of `w` bytes between planes with their own row strides.
pub(super) fn copy_plane(
    (dst, dst_stride): (&mut [u8], usize),
    (src, src_stride): (&[u8], usize),
    w: usize,
    rows: usize,
) {
    for r in 0..rows {
        dst[r * dst_stride..][..w].copy_from_slice(&src[r * src_stride..][..w]);
    }
}

/// A boolean property of the session; false when the encoder does not know it.
unsafe fn flag(session: &VTCompressionSession, key: &CFString) -> bool {
    let mut value: *const CFBoolean = ptr::null();
    // SAFETY: the out pointer receives a retained CFBoolean on success.
    let status = unsafe { VTSessionCopyProperty(session, key, None, ptr::from_mut(&mut value).cast::<c_void>()) };
    NonNull::new(value.cast_mut()).filter(|_| status == 0).is_some_and(|v| unsafe { CFRetained::from_raw(v) }.value())
}

impl Nv12Encoder for VideoToolbox {
    fn encode(&mut self, frame: &Nv12, pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        debug_assert_eq!((frame.w, frame.h), self.size);
        self.make_room()?;
        let buffer = self.buffer_of(frame)?;
        self.submit(&buffer, pts, hint, sink)
    }

    fn finish(&mut self, sink: PacketSink) -> Result<()> {
        // SAFETY: an invalid time completes every frame.
        let status = unsafe { self.session.complete_frames(kCMTimeInvalid) };
        self.drain(sink)?;
        if status != 0 {
            return Err(Error::platform("Encoding video", format!("VideoToolbox error {status}")));
        }
        Ok(())
    }

    fn name(&self) -> String {
        format!("VideoToolbox H.264 ({})", if self.hardware { "hardware" } else { "software" })
    }
}

impl VideoToolbox {
    /// Encodes a screen picture as it came from ScreenCaptureKit: no copy, the session reads the capture surface.
    /// It must be 420v at the session's size, which `logic::surface_capture` and the capture's own checks ensure.
    pub fn encode_surface(
        &mut self,
        buffer: &CVPixelBuffer,
        pts: i64,
        hint: FrameHint,
        sink: PacketSink,
    ) -> Result<()> {
        self.make_room()?;
        self.submit(buffer, pts, hint, sink)
    }

    /// Blocks until the encoder can take another frame.
    fn make_room(&self) -> Result<()> {
        // Apple's software encoder always holds frames back until it is asked for them.
        if !self.has_room(if self.hardware { HELD } else { Duration::ZERO }) {
            // SAFETY: an invalid time completes every frame.
            unsafe { self.session.complete_frames(kCMTimeInvalid) };
            if !self.has_room(STALL) {
                return Err(Error::platform("Encoding video", "the encoder stopped answering"));
            }
        }
        Ok(())
    }

    fn submit(&mut self, buffer: &CVPixelBuffer, pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        // Per-frame properties; with a frame quantiser the encoder's own rate control is off, so every frame needs one.
        let (force, qp) = (CFBoolean::new(true), CFNumber::new_i32(hint.qp.into()));
        let (mut keys, mut values): (Vec<&CFString>, Vec<&CFType>) = (Vec::new(), Vec::new());
        if hint.key {
            keys.push(unsafe { kVTEncodeFrameOptionKey_ForceKeyFrame });
            values.push(force.as_ref());
        }
        if self.frame_qp {
            keys.push(unsafe { kVTEncodeFrameOptionKey_BaseFrameQP });
            values.push(qp.as_ref());
        } else {
            let quality = qp_to_quality(hint.qp);
            if self.quality != Some(quality) {
                self.quality = Some(quality);
                let value = CFNumber::new_f32(quality);
                if set(&self.session, unsafe { kVTCompressionPropertyKey_Quality }, value.as_ref()) != 0 {
                    // Apple's software encoder knows bit rates only.
                    let rate = CFNumber::new_i32((self.size.0 * self.size.1) as i32 / 10 * self.fps.min(60));
                    set(&self.session, unsafe { kVTCompressionPropertyKey_AverageBitRate }, rate.as_ref());
                }
            }
        }
        let properties = CFDictionary::from_slices(&keys, &values);
        let output = self.output.clone();
        let handler = RcBlock::new(move |status: i32, _flags: VTEncodeInfoFlags, sample: *mut CMSampleBuffer| {
            // SAFETY: null or valid for the call.
            output.returned(status, unsafe { sample.as_ref() });
        });
        self.output.lock().in_flight += 1;
        let mut flags = VTEncodeInfoFlags::empty();
        // SAFETY: the buffer, the dictionary and the handler are valid for the call, and VideoToolbox copies the handler.
        let status = unsafe {
            self.session.encode_frame_with_output_handler(
                buffer,
                CMTime::new(pts, 1_000_000_000),
                CMTime::new(1, self.fps),
                Some(properties.as_opaque()),
                &mut flags,
                RcBlock::as_ptr(&handler),
            )
        };
        if status != 0 {
            self.output.lock().in_flight -= 1;
            return Err(Error::platform("Encoding video", format!("VideoToolbox error {status}")));
        }
        self.drain(sink)
    }
}

impl Drop for VideoToolbox {
    fn drop(&mut self) {
        // SAFETY: after this no callback runs, and the session is released with the field.
        unsafe { self.session.invalidate() };
    }
}

/// One encoded frame as Annex B: SPS and PPS first on key frames, then the NAL units with start codes.
fn packet(sample: &CMSampleBuffer) -> Result<VideoPacket> {
    let fail = |what: &str| Error::platform("Encoding video", what.to_string());
    // SAFETY: plain reads of the sample buffer, which is valid for the call.
    unsafe {
        let key = !not_sync(sample);
        let mut data = Vec::new();
        let (mut length_size, mut count) = (0, 0);
        if key {
            let format = sample.format_description().ok_or_else(|| fail("no format description"))?;
            // The parameter sets are read until the count the first call reports is reached.
            let mut sets = Vec::new();
            let mut index = 0;
            loop {
                let (mut set, mut size) = (ptr::null(), 0);
                let status = objc2_core_media::CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                    &format,
                    index,
                    &mut set,
                    &mut size,
                    &mut count,
                    &mut length_size,
                );
                if status != 0 || set.is_null() {
                    return Err(fail("no parameter sets"));
                }
                sets.push(std::slice::from_raw_parts(set, size));
                index += 1;
                if index >= count {
                    break;
                }
            }
            push_parameter_sets(&sets, &mut data);
        }
        if length_size == 0 {
            length_size = 4; // what VideoToolbox always writes; parameter sets confirm it on key frames
        }
        let block = sample.data_buffer().ok_or_else(|| fail("no data"))?;
        let mut avcc = vec![0_u8; block.data_length()];
        if let Some(dest) = NonNull::new(avcc.as_mut_ptr().cast::<c_void>()).filter(|_| !avcc.is_empty())
            && block.copy_data_bytes(0, avcc.len(), dest) != 0
        {
            return Err(fail("unreadable data"));
        }
        avcc_to_annexb(&avcc, length_size as usize, &mut data)?;
        let time = sample.presentation_time_stamp();
        Ok(VideoPacket { pts: cm_nanos(time.value, time.timescale), key, data })
    }
}

/// Key frames lack the NotSync attachment that every other frame carries.
unsafe fn not_sync(sample: &CMSampleBuffer) -> bool {
    // SAFETY: the attachments array holds dictionaries.
    unsafe {
        let Some(list) = sample.sample_attachments_array(false) else { return false };
        let Some(first) = list.cast_unchecked::<CFDictionary>().get(0) else { return false };
        let value = first.value(kCMSampleAttachmentKey_NotSync as *const _ as *const _);
        value.cast::<CFBoolean>().as_ref().is_some_and(CFBoolean::value)
    }
}
