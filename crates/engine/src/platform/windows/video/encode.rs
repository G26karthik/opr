//! H.264 through Media Foundation: the hardware encoder fed with NV12 textures of the GPU that
//! composes, or the Microsoft software encoder fed from a readback of the same texture.

use super::{
    compose::Target,
    device::{Gpu, fail},
};
use crate::{
    Error, Result,
    frame::Nv12,
    platform::windows::init_com,
    video::{FrameHint, PacketSink, VideoPacket},
};
use std::{
    collections::VecDeque,
    mem::ManuallyDrop,
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Graphics::Direct3D11::ID3D11Texture2D,
        Media::MediaFoundation::*,
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree},
            Variant::VARIANT,
        },
    },
    core::{GUID, Interface},
};

/// Textures that can be at the encoder at once, plus the one being drawn.
const SLOTS: usize = 4;
/// How long a stalled encoder is waited for.
const STALL: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_micros(300);
/// 100 ns units per nanosecond.
const UNIT: i64 = 100;
const BT709: u32 = 1;
/// The pixel rate (1080p60) up to which the encoders were measured to stay real time with the effort below.
const EFFORT_BUDGET: u32 = 1920 * 1080 * 60;
const HIGH_PROFILE: u32 = 100;

struct Startup;

impl Startup {
    fn new() -> Result<Self> {
        init_com();
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) }.map_err(fail("Starting Media Foundation"))?;
        Ok(Self)
    }
}

impl Drop for Startup {
    fn drop(&mut self) {
        let _ = unsafe { MFShutdown() };
    }
}

pub(super) struct Encoder {
    mft: IMFTransform,
    codec: ICodecAPI,
    /// Asynchronous encoders announce what they want and what they have through events.
    events: Option<IMFMediaEventGenerator>,
    /// Hardware: textures to draw into, and a sample around each. Software: none.
    targets: Vec<Target>,
    samples: Vec<IMFSample>,
    /// The buffer for packets, for encoders that do not provide their own.
    out: Option<IMFSample>,
    free: Vec<usize>,
    /// The slot being drawn.
    slot: Option<usize>,
    /// Frames the encoder has not returned yet: their exact pts and the slot they occupy.
    flight: VecDeque<(i64, Option<usize>)>,
    credits: u32,
    drained: bool,
    /// The encoder takes the quantiser per frame; otherwise a quality level stands in for it.
    cqp: bool,
    size: (u32, u32),
    duration: i64,
    pub name: String,
    _manager: Option<IMFDXGIDeviceManager>,
    _startup: Startup,
}

fn pack(a: u32, b: u32) -> u64 {
    u64::from(a) << 32 | u64::from(b)
}

fn candidates(gpu: Option<&Gpu>) -> Result<Vec<IMFActivate>> {
    let err = fail("Looking for an H.264 encoder");
    let h264 = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_H264 };
    let (mut found, mut count) = (std::ptr::null_mut(), 0);
    unsafe {
        if let Some(luid) = gpu.and_then(|g| g.luid) {
            // Only the encoder of the adapter that composes can read its textures.
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 1).map_err(&err)?;
            let attributes = attributes.expect("set on success");
            let bytes = u64::from(luid.HighPart as u32) << 32 | u64::from(luid.LowPart);
            attributes.SetBlob(&MFT_ENUM_ADAPTER_LUID, &bytes.to_le_bytes()).map_err(&err)?;
            let flags = MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER;
            MFTEnum2(MFT_CATEGORY_VIDEO_ENCODER, flags, None, Some(&h264), &attributes, &mut found, &mut count)
        } else {
            let flags = MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER;
            MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER, flags, None, Some(&h264), &mut found, &mut count)
        }
    }
    .map_err(&err)?;
    let list = (0..count as usize).filter_map(|i| unsafe { (*found.add(i)).take() }).collect();
    unsafe { CoTaskMemFree(Some(found.cast())) };
    Ok(list)
}

fn set(codec: &ICodecAPI, key: &GUID, value: impl Into<VARIANT>) -> windows::core::Result<()> {
    unsafe { codec.SetValue(key, &value.into()) }
}

fn media_type(subtype: GUID, (w, h): (u32, u32), fps: u32, input: bool) -> windows::core::Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, &subtype)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h))?;
        t.SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1))?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        if input {
            // Written into the stream's VUI by the encoders that do so: BT.709, limited range.
            t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
            t.SetUINT32(&MF_MT_YUV_MATRIX, BT709)?;
            t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
            t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        } else {
            // Ignored while the quantiser is fixed; encoders insist on a value.
            t.SetUINT32(&MF_MT_AVG_BITRATE, (w * h / 10 * fps.max(1)).max(100_000))?;
            t.SetUINT32(&MF_MT_MPEG2_PROFILE, HIGH_PROFILE)?;
        }
        Ok(t)
    }
}

/// How much work an encoder may spend per frame (AVEncCommonQualityVsSpeed, 0..=100): at the same
/// quantiser it makes smaller files of the same quality (docs/research/windows.md, section G). Each
/// value is the cheapest setting of the best band measured; `None` leaves an encoder at its default.
fn effort(gpu: Option<&Gpu>) -> Option<u32> {
    match gpu.map(|g| g.vendor) {
        Some(0x1002) => Some(66),  // AMD: -11 % on scrolling
        Some(0x10DE) => Some(100), // NVIDIA: -10 %
        None => Some(50),          // Microsoft software encoder: -62 %
        Some(_) => None,
    }
}

/// The quality setting (0..=100) of the Microsoft encoder that gives a quantiser, measured at 1080p.
fn quality_for(qp: u8) -> u32 {
    const TABLE: [(u8, u32); 6] = [(16, 100), (19, 90), (24, 70), (30, 50), (36, 30), (41, 10)];
    let at = TABLE.partition_point(|&(q, _)| q <= qp);
    match (at.checked_sub(1).map(|i| TABLE[i]), TABLE.get(at)) {
        (Some((q0, v0)), Some(&(q1, v1))) => {
            let t = (qp - q0) as f32 / (q1 - q0) as f32;
            (v0 as f32 + t * (v1 as f32 - v0 as f32)).round() as u32
        }
        (Some((_, v)), None) | (None, Some(&(_, v))) => v,
        (None, None) => unreachable!("the table is not empty"),
    }
}

impl Encoder {
    /// Opens the first encoder that accepts the settings: the hardware encoder of `gpu`, fed with its
    /// textures, or without a GPU the software encoder, fed from memory.
    pub fn open(gpu: Option<&Gpu>, size: (u32, u32), fps: u32) -> Result<Self> {
        let mut last = Error::Unsupported("there is no H.264 encoder".into());
        for activate in candidates(gpu)? {
            match Self::configure(gpu, &activate, size, fps) {
                Ok(encoder) => return Ok(encoder),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    fn configure(gpu: Option<&Gpu>, activate: &IMFActivate, size: (u32, u32), fps: u32) -> Result<Self> {
        let err = fail("Starting the H.264 encoder");
        let startup = Startup::new()?;
        let mut name = windows::core::PWSTR::null();
        let mut len = 0;
        let name = match unsafe { activate.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut name, &mut len) } {
            Ok(()) => unsafe {
                let text = name.to_string().unwrap_or_default();
                CoTaskMemFree(Some(name.0.cast()));
                text
            },
            Err(_) => "H.264".into(),
        };
        // Creating it from the class id skips the activation object, which costs 140 ms and would hand the
        // same instance, with its settings, to the next session.
        let clsid = unsafe { activate.GetGUID(&MFT_TRANSFORM_CLSID_Attribute) }.map_err(&err)?;
        let mft: IMFTransform = unsafe { CoCreateInstance(&clsid, None, CLSCTX_INPROC_SERVER) }.map_err(&err)?;
        let attributes = unsafe { mft.GetAttributes() }.ok();
        let asynchronous =
            attributes.as_ref().is_some_and(|a| unsafe { a.GetUINT32(&MF_TRANSFORM_ASYNC) }.unwrap_or(0) == 1);
        if let (true, Some(a)) = (asynchronous, &attributes) {
            unsafe { a.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1) }.map_err(&err)?;
        }
        let manager = if let Some(gpu) = gpu {
            let (mut token, mut manager) = (0, None);
            unsafe {
                MFCreateDXGIDeviceManager(&mut token, &mut manager).map_err(&err)?;
                let manager = manager.expect("set on success");
                manager.ResetDevice(&gpu.dev, token).map_err(&err)?;
                mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, Interface::as_raw(&manager) as usize).map_err(&err)?;
                Some(manager)
            }
        } else {
            None
        };

        let codec = mft.cast::<ICodecAPI>().map_err(&err)?;
        // Quality mode honours a quantiser per frame; the default modes steer by bitrate and ignore it.
        let cqp =
            set(&codec, &CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_Quality.0 as u32).is_ok();
        // Best effort: the encoders differ in which of these they know, and all default to something usable.
        let _ = set(&codec, &CODECAPI_AVEncMPVDefaultBPictureCount, 0u32);
        let _ = set(&codec, &CODECAPI_AVLowLatencyMode, true);
        let _ = set(&codec, &CODECAPI_AVEncH264CABACEnable, true);
        // Only the scheduler makes key frames.
        let _ = set(&codec, &CODECAPI_AVEncMPVGOPSize, u32::MAX);
        if let (Some(effort), true) = (effort(gpu), size.0 * size.1 * fps <= EFFORT_BUDGET) {
            let _ = set(&codec, &CODECAPI_AVEncCommonQualityVsSpeed, effort);
        }
        unsafe {
            mft.SetOutputType(0, &media_type(MFVideoFormat_H264, size, fps, false).map_err(&err)?, 0).map_err(&err)?;
            mft.SetInputType(0, &media_type(MFVideoFormat_NV12, size, fps, true).map_err(&err)?, 0).map_err(&err)?;
        }
        let cqp = cqp && set(&codec, &CODECAPI_AVEncVideoEncodeQP, 26u64).is_ok();
        let info = unsafe { mft.GetOutputStreamInfo(0) }.map_err(&err)?;
        let provided = MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0;
        let out = if info.dwFlags & provided as u32 != 0 {
            None
        } else {
            let sample = unsafe { MFCreateSample() }.map_err(&err)?;
            unsafe { sample.AddBuffer(&MFCreateMemoryBuffer(info.cbSize).map_err(&err)?) }.map_err(&err)?;
            Some(sample)
        };
        unsafe {
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0).map_err(&err)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0).map_err(&err)?;
        }

        let mut targets = Vec::new();
        let mut samples = Vec::new();
        if let Some(gpu) = gpu {
            for _ in 0..SLOTS {
                let target = Target::new(gpu, size)?;
                let buffer =
                    unsafe { MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &target.tex, 0, false) }.map_err(&err)?;
                unsafe { buffer.SetCurrentLength(size.0 * size.1 * 3 / 2) }.map_err(&err)?;
                let sample = unsafe { MFCreateSample() }.map_err(&err)?;
                unsafe { sample.AddBuffer(&buffer) }.map_err(&err)?;
                targets.push(target);
                samples.push(sample);
            }
        }
        Ok(Self {
            events: if asynchronous { mft.cast().ok() } else { None },
            mft,
            codec,
            free: (0..targets.len()).collect(),
            targets,
            samples,
            out,
            slot: None,
            flight: VecDeque::new(),
            credits: 0,
            drained: false,
            cqp,
            size,
            duration: 10_000_000 / i64::from(fps.max(1)),
            name,
            _manager: manager,
            _startup: startup,
        })
    }

    fn is_hardware(&self) -> bool {
        !self.targets.is_empty()
    }

    /// The texture to draw the next frame into. Waits while the encoder still holds all of them.
    pub fn acquire(&mut self, sink: PacketSink) -> Result<&Target> {
        self.wait_until(sink, |e| !e.free.is_empty())?;
        let slot = self.free.pop().expect("waited for a free slot");
        self.slot = Some(slot);
        Ok(&self.targets[slot])
    }

    /// Encodes what was drawn into the texture from `acquire`.
    pub fn submit(&mut self, pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        let slot = self.slot.take().expect("acquire comes first");
        let sample = self.samples[slot].clone();
        self.wait_until(sink, |e| e.credits > 0)?;
        self.feed(&sample, pts, hint)?;
        self.flight.push_back((pts, Some(slot)));
        self.pump(sink)
    }

    /// Encodes a picture in system memory with a software encoder.
    pub fn submit_memory(&mut self, frame: &Nv12, pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        let err = fail("Encoding video");
        let sample = unsafe {
            let buffer = MFCreateMemoryBuffer(frame.data.len() as u32).map_err(&err)?;
            let mut dst = std::ptr::null_mut();
            buffer.Lock(&mut dst, None, None).map_err(&err)?;
            std::ptr::copy_nonoverlapping(frame.data.as_ptr(), dst, frame.data.len());
            buffer.Unlock().map_err(&err)?;
            buffer.SetCurrentLength(frame.data.len() as u32).map_err(&err)?;
            let sample = MFCreateSample().map_err(&err)?;
            sample.AddBuffer(&buffer).map_err(&err)?;
            sample
        };
        self.feed(&sample, pts, hint)?;
        self.flight.push_back((pts, None));
        while self.pull(&mut *sink)? {}
        Ok(())
    }

    fn feed(&mut self, sample: &IMFSample, pts: i64, hint: FrameHint) -> Result<()> {
        let err = fail("Encoding video");
        if hint.key {
            set(&self.codec, &CODECAPI_AVEncVideoForceKeyFrame, 1u32).map_err(&err)?;
        }
        if self.cqp {
            set(&self.codec, &CODECAPI_AVEncVideoEncodeQP, u64::from(hint.qp)).map_err(&err)?;
        } else {
            set(&self.codec, &CODECAPI_AVEncCommonQuality, quality_for(hint.qp)).map_err(&err)?;
        }
        unsafe {
            sample.SetSampleTime(pts / UNIT).map_err(&err)?;
            sample.SetSampleDuration(self.duration).map_err(&err)?;
            self.mft.ProcessInput(0, sample, 0).map_err(&err)?;
        }
        self.credits = self.credits.saturating_sub(1);
        Ok(())
    }

    pub fn finish(&mut self, sink: PacketSink) -> Result<()> {
        unsafe { self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0) }.map_err(fail("Finishing the video"))?;
        if self.events.is_some() {
            self.wait_until(sink, |e| e.drained)
        } else {
            while self.pull(&mut *sink)? {}
            Ok(())
        }
    }

    fn wait_until(&mut self, sink: PacketSink, ready: fn(&Self) -> bool) -> Result<()> {
        let start = Instant::now();
        loop {
            self.pump(&mut *sink)?;
            if ready(self) {
                return Ok(());
            }
            if start.elapsed() > STALL {
                return Err(Error::platform("Encoding video", "the encoder stopped responding"));
            }
            thread::sleep(POLL);
        }
    }

    /// Handles the events that are waiting.
    #[allow(non_upper_case_globals)] // the Media Foundation event names
    fn pump(&mut self, sink: PacketSink) -> Result<()> {
        let Some(events) = self.events.clone() else { return Ok(()) };
        let err = fail("Encoding video");
        loop {
            let event = match unsafe { events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(event) => event,
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(()),
                Err(e) => return Err(err(e)),
            };
            match MF_EVENT_TYPE(unsafe { event.GetType() }.map_err(&err)? as i32) {
                METransformNeedInput => self.credits += 1,
                METransformHaveOutput => drop(self.pull(&mut *sink)?),
                METransformDrainComplete => self.drained = true,
                MEError => {
                    return Err(err(unsafe { event.GetStatus() }.err().unwrap_or_else(|| MF_E_UNEXPECTED.into())));
                }
                _ => {}
            }
        }
    }

    /// Takes one packet from the encoder; false if it has none.
    fn pull(&mut self, sink: PacketSink) -> Result<bool> {
        let err = fail("Encoding video");
        let mut data = [MFT_OUTPUT_DATA_BUFFER { pSample: ManuallyDrop::new(self.out.clone()), ..Default::default() }];
        let mut status = 0;
        let result = unsafe { self.mft.ProcessOutput(0, &mut data, &mut status) };
        let [MFT_OUTPUT_DATA_BUFFER { pSample, pEvents, .. }] = data;
        let sample = ManuallyDrop::into_inner(pSample);
        drop(ManuallyDrop::into_inner(pEvents));
        match result {
            Ok(()) => {}
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(false),
            Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => return Err(Error::StreamChanged),
            Err(e) => return Err(err(e)),
        }
        let sample = sample.ok_or_else(|| Error::platform("Encoding video", "the encoder returned no picture"))?;
        let (time, key, data) = unsafe {
            let buffer = sample.ConvertToContiguousBuffer().map_err(&err)?;
            let (mut bytes, mut len) = (std::ptr::null_mut(), 0);
            buffer.Lock(&mut bytes, None, Some(&mut len)).map_err(&err)?;
            let data = std::slice::from_raw_parts(bytes, len as usize).to_vec();
            buffer.Unlock().map_err(&err)?;
            let key = sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0;
            (sample.GetSampleTime().map_err(&err)?, key, data)
        };
        // Frames leave in the order they went in; the queue restores the exact pts and frees the textures.
        let pts = loop {
            match self.flight.pop_front() {
                Some((pts, slot)) => {
                    self.free.extend(slot);
                    if pts / UNIT == time {
                        break pts;
                    }
                }
                None => break time * UNIT,
            }
        };
        sink(VideoPacket { pts, key, data })?;
        Ok(true)
    }

    /// Encodes test frames and checks that packets come out, then returns to the state of a new encoder.
    pub fn test(&mut self) -> Result<()> {
        let mut packets = 0;
        let mut sink = |_: VideoPacket| {
            packets += 1;
            Ok(())
        };
        let hint = FrameHint { key: true, qp: 30 };
        if self.is_hardware() {
            // As many as are ever in flight: an encoder that wants more before it answers would stall.
            for i in 0..SLOTS as i64 {
                self.acquire(&mut sink)?;
                self.submit(i * self.duration * UNIT, hint, &mut sink)?;
            }
        } else {
            self.submit_memory(&Nv12::new(self.size.0, self.size.1), 0, hint, &mut sink)?;
        }
        self.finish(&mut sink)?;
        if packets == 0 {
            return Err(Error::platform("Starting the H.264 encoder", "it accepted a picture and returned nothing"));
        }
        let err = fail("Starting the H.264 encoder");
        unsafe {
            self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0).map_err(&err)?;
            // Requests from before the flush are void.
            while self.events.as_ref().is_some_and(|e| e.GetEvent(MF_EVENT_FLAG_NO_WAIT).is_ok()) {}
            self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0).map_err(&err)?;
        }
        (self.credits, self.drained) = (0, false);
        self.flight.clear();
        self.free = (0..self.targets.len()).collect();
        Ok(())
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quality_follows_the_measured_quantisers() {
        assert_eq!(quality_for(30), 50);
        assert_eq!(quality_for(16), 100);
        assert_eq!(quality_for(10), 100);
        assert_eq!(quality_for(51), 10);
        let steps: Vec<u32> = (16..=41).map(quality_for).collect();
        assert!(steps.windows(2).all(|w| w[0] >= w[1]), "{steps:?}");
    }
}
