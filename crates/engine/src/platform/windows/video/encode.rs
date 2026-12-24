//! H.264 (or AV1) through Media Foundation: the hardware encoder fed with NV12 textures of the GPU that
//! composes, or the Microsoft software encoder fed from system memory.

use super::{
    capture::Screen,
    compose::Target,
    device::{Gpu, fail},
    thumb::Reader,
};
use crate::{
    Error, Result,
    frame::{Nv12, Rect},
    platform::{
        setting_for,
        windows::{MediaFoundation, pack},
    },
    refs::{Action, KEPT, Refs},
    video::{Change, FrameHint, PacketSink, VideoCodec, VideoPacket},
};
use std::{
    collections::VecDeque,
    mem::ManuallyDrop,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{RECT, S_FALSE, S_OK},
        Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D},
        Media::MediaFoundation::*,
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree},
            Variant::VARIANT,
        },
    },
    core::{GUID, HRESULT, Interface},
};

/// Textures that can be at the encoder at once, plus the one being drawn. Three on AMD H.264 saves an NV12 picture
/// (about 4 MB at 1080p, 14 MB at 4K) with no more dropped frames (docs/research/memory-camera-audio.md); an
/// encoder that wants more inputs before its first output would stall, so unmeasured ones keep four.
fn slots(vendor: u32, format: VideoCodec) -> usize {
    if vendor == AMD && format == VideoCodec::H264 { 3 } else { SLOTS }
}
const SLOTS: usize = 4;
/// An encoder that holds all of fewer than `SLOTS` textures for this long gets another.
const HOLDING: Duration = Duration::from_millis(150);

/// A texture to draw into, and the sample around it that goes to the encoder.
fn slot(dev: &ID3D11Device, size: (u32, u32)) -> Result<(Target, IMFSample)> {
    let err = fail("Starting the video encoder");
    let target = Target::new(dev, size, None)?;
    unsafe {
        let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &target.tex, 0, false).map_err(&err)?;
        buffer.SetCurrentLength(size.0 * size.1 * 3 / 2).map_err(&err)?;
        let sample = MFCreateSample().map_err(&err)?;
        sample.AddBuffer(&buffer).map_err(&err)?;
        Ok((target, sample))
    }
}
/// The quantisers of the self-check in `test`: the scheduler's finest, and one well into its range under load.
const FINE_QP: u8 = 16;
const COARSE_QP: u8 = 40;
/// How long a stalled encoder is waited for.
const STALL: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_micros(300);
/// 100 ns units per nanosecond.
const UNIT: i64 = 100;
const BT709: u32 = 1;
/// The pixel rate (1080p60) up to which the software encoder was measured to stay real time with the
/// effort below. The hardware encoders were measured to 2160p60 and need no limit (windows.md, G).
const EFFORT_BUDGET: u32 = 1920 * 1080 * 60;
const HIGH_PROFILE: u32 = 100;
const NVIDIA: u32 = 0x10DE;
const AMD: u32 = 0x1002;

/// Long-term reference frames in use: which pictures to keep and which to predict from (see `refs`).
pub(super) struct Ltr {
    refs: Refs,
    pub(super) reader: Reader,
    /// What the next frame handed to the encoder does.
    next: Action,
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
    /// It stopped responding: no call may wait for it again.
    stalled: bool,
    /// The same for everyone on its device (`Gpu::stalled`).
    device_stalled: Option<Arc<AtomicBool>>,
    /// The encoder takes the quantiser per frame; otherwise a quality level stands in for it.
    cqp: bool,
    pub format: VideoCodec,
    size: (u32, u32),
    duration: i64,
    pub name: String,
    /// Set where the hardware encoder reported long-term references; cleared for good at the first
    /// call that fails, which leaves the encoder to code every frame as usual.
    pub(super) ltr: Option<Ltr>,
    /// The encoder was told to take a region of interest per sample (hardware H.264 on NVIDIA only: the AMD
    /// encoder takes it and ignores it, measured; the others are not measured).
    roi: bool,
    camera: Option<Rect>,
    _manager: Option<IMFDXGIDeviceManager>,
    _startup: MediaFoundation,
}

/// The area to code at another quantiser: the camera clipped to the picture, where the scheduler asks for a
/// difference (`FrameHint::camera`).
fn camera_area(camera: Option<Rect>, size: (u32, u32), delta: i8) -> Option<ROI_AREA> {
    let r = camera.filter(|_| delta != 0)?.intersect(Rect { x: 0, y: 0, w: size.0, h: size.1 })?;
    let (right, bottom) = (r.x.saturating_add_unsigned(r.w), r.y.saturating_add_unsigned(r.h));
    Some(ROI_AREA { rect: RECT { left: r.x, top: r.y, right, bottom }, QPDelta: delta.into() })
}

fn subtype(format: VideoCodec) -> GUID {
    match format {
        VideoCodec::H264 => MFVideoFormat_H264,
        VideoCodec::Av1 => MFVideoFormat_AV1,
    }
}

fn candidates(gpu: Option<&Gpu>, format: VideoCodec) -> Result<Vec<IMFActivate>> {
    let err = fail("Looking for a video encoder");
    let h264 = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: subtype(format) };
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

/// Whether the adapter has a hardware AV1 encoder; without one the AV1 output is not offered.
/// Known limit: the AMD encoder codes 1920x1080 as 1920x1082 (two black rows below the picture, which
/// decoders report); the MP4 says 1080. Smaller sizes such as 1280x720 come out exact.
pub fn has_av1(gpu: &Gpu) -> bool {
    let Ok(_startup) = MediaFoundation::start(MFSTARTUP_FULL) else { return false };
    candidates(Some(gpu), VideoCodec::Av1).is_ok_and(|list| !list.is_empty())
}

/// Turns on the long-term reference buffer of a hardware encoder that reports it can mark and use frames.
fn long_term(codec: &ICodecAPI, gpu: Option<&Gpu>, format: VideoCodec) -> Option<Ltr> {
    // AV1 only where measured (AMD 780M: every frame decodes, 13 % smaller); other AV1 encoders are untested.
    let gpu = gpu.filter(|g| format == VideoCodec::H264 || g.vendor == 0x1002)?;
    // Slots in the low half, trust mode 1 in the high half (what NVIDIA and AMD accept, measured).
    set(codec, &CODECAPI_AVEncVideoLTRBufferControl, KEPT | (1 << 16)).ok()?;
    // The wrapper turns S_FALSE ("not supported") into Ok, so the answers are read raw.
    let yes = |key| unsafe { (Interface::vtable(codec).IsSupported)(Interface::as_raw(codec), key) } == S_OK;
    if !(yes(&CODECAPI_AVEncVideoMarkLTRFrame) && yes(&CODECAPI_AVEncVideoUseLTRFrame)) {
        return None;
    }
    // shortcut: the AMD rule (a use drops the slots it does not name) is known for this driver only, and
    // it is assumed for every AMD GPU; upgrade when another driver is measured.
    Some(Ltr { refs: Refs::new(KEPT as usize, gpu.vendor == 0x1002), reader: Reader::default(), next: Action::None })
}

fn set(codec: &ICodecAPI, key: &GUID, value: impl Into<VARIANT>) -> windows::core::Result<()> {
    unsafe { codec.SetValue(key, &value.into()) }
}

/// Low latency mode. On AMD each frame then waits for the one before: under full load about 31 ms at 1080p,
/// enough for 30 frames a second but not 60, and 4K takes 12-19 ms to encode alone. Off costs about 2.4 times
/// the video engine's busy time for the same bytes. AV1 was not measured live (docs/research/windows.md).
fn low_latency(amd: bool, format: VideoCodec, fps: u32, size: (u32, u32)) -> bool {
    !amd || (format == VideoCodec::H264 && fps <= 30 && size.0 * size.1 <= 2880 * 1800)
}

/// The encoder may take a quantiser per frame: it supports the property (only S_OK says so) and does not
/// say it is fixed. E_NOTIMPL from IsModifiable is no answer: the AMD encoder gives it and follows the
/// quantiser (measured), so only S_FALSE rules it out.
fn quantiser_usable(supported: HRESULT, modifiable: HRESULT) -> bool {
    supported == S_OK && modifiable != S_FALSE
}

/// The quantiser changed the size, as one tells at a glance: the sizes of one picture at a fine, then a
/// coarse quantiser. An encoder that takes the property and ignores it gives sizes that stay alike.
fn honours(sizes: &[usize]) -> bool {
    matches!(sizes, [fine, coarse, ..] if *fine > coarse * 3 / 2)
}

/// A picture that is expensive to encode where it is noise and nothing elsewhere: it exposes a quantiser
/// that is ignored, in a corner small enough to keep `test` quick.
fn busy((w, h): (u32, u32)) -> Nv12 {
    let mut picture = Nv12::new(w, h);
    let mut x = 0x9E37_79B9u32;
    for row in picture.data.chunks_mut(w as usize).take(h.min(256) as usize) {
        for luma in row.iter_mut().take(256) {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            *luma = (x >> 24) as u8;
        }
    }
    picture
}

/// Added to the name when the encoder steers by a quality level because it does not follow the quantiser.
pub(super) const QUALITY_SCALE: &str = ", quality scale";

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
            if subtype == MFVideoFormat_H264 {
                t.SetUINT32(&MF_MT_MPEG2_PROFILE, HIGH_PROFILE)?;
            }
        }
        Ok(t)
    }
}

/// How much work an encoder may spend per frame (AVEncCommonQualityVsSpeed, 0..=100): at the same
/// quantiser it makes smaller files of the same quality (docs/research/windows.md, section G). Each
/// value is the cheapest setting of the best band measured (at 1080p60, and 1440p60 to 2160p60 on AMD and NVIDIA); `None` leaves an encoder at its default.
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
    setting_for(&[(16, 100.0), (19, 90.0), (24, 70.0), (30, 50.0), (36, 30.0), (41, 10.0)], qp).round() as u32
}

impl Encoder {
    /// Opens the first encoder that accepts the settings: the hardware encoder of `gpu`, fed with its
    /// textures, or without a GPU the software encoder, fed from memory. `cheaper` leaves the software
    /// encoder at the effort it has by default, which takes less time per frame.
    pub fn open(gpu: Option<&Gpu>, format: VideoCodec, size: (u32, u32), fps: u32, cheaper: bool) -> Result<Self> {
        Self::open_with(gpu, format, size, fps, cheaper, &|_| {})
    }

    /// `open`, where `setup` may set more static properties before the output type is chosen.
    pub fn open_with(
        gpu: Option<&Gpu>,
        format: VideoCodec,
        size: (u32, u32),
        fps: u32,
        cheaper: bool,
        setup: &dyn Fn(&ICodecAPI),
    ) -> Result<Self> {
        // Before the search, whose functions also come from the Media Foundation libraries.
        let _startup = MediaFoundation::start(MFSTARTUP_FULL).map_err(fail("Starting the video encoder"))?;
        let mut last = Error::Unsupported(format!("there is no {format:?} encoder"));
        for activate in candidates(gpu, format)? {
            match Self::configure(gpu, format, &activate, size, fps, cheaper, setup) {
                Ok(encoder) => return Ok(encoder),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    fn configure(
        gpu: Option<&Gpu>,
        format: VideoCodec,
        activate: &IMFActivate,
        size: (u32, u32),
        fps: u32,
        cheaper: bool,
        setup: &dyn Fn(&ICodecAPI),
    ) -> Result<Self> {
        let err = fail("Starting the video encoder");
        let startup = MediaFoundation::start(MFSTARTUP_FULL).map_err(&err)?;
        let mut name = windows::core::PWSTR::null();
        let mut len = 0;
        let name = match unsafe { activate.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut name, &mut len) } {
            Ok(()) => unsafe {
                let text = name.to_string().unwrap_or_default();
                CoTaskMemFree(Some(name.0.cast()));
                text
            },
            Err(_) => format!("{format:?}"),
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
        if low_latency(gpu.is_some_and(|g| g.vendor == AMD), format, fps, size) {
            let _ = set(&codec, &CODECAPI_AVLowLatencyMode, true);
        }
        if format == VideoCodec::H264 {
            let _ = set(&codec, &CODECAPI_AVEncH264CABACEnable, true);
        }
        // Only the scheduler makes key frames.
        let _ = set(&codec, &CODECAPI_AVEncMPVGOPSize, u32::MAX);
        let real_time = gpu.is_some() || size.0 * size.1 * fps <= EFFORT_BUDGET;
        if let (Some(effort), true) = (effort(gpu), real_time && !cheaper) {
            let _ = set(&codec, &CODECAPI_AVEncCommonQualityVsSpeed, effort);
        }
        let ltr = long_term(&codec, gpu, format);
        // Only before the output type: set later, the encoder accepts the area and ignores it (measured).
        let roi = cqp
            && format == VideoCodec::H264
            && gpu.is_some_and(|g| g.vendor == NVIDIA)
            && set(&codec, &CODECAPI_AVEncVideoROIEnabled, 1u32).is_ok();
        setup(&codec);
        unsafe {
            mft.SetOutputType(0, &media_type(subtype(format), size, fps, false).map_err(&err)?, 0).map_err(&err)?;
            mft.SetInputType(0, &media_type(MFVideoFormat_NV12, size, fps, true).map_err(&err)?, 0).map_err(&err)?;
        }
        let (supported, modifiable) = unsafe {
            // The wrapper turns S_FALSE ("not supported") into Ok, so the answer is read raw.
            let supported =
                (Interface::vtable(&codec).IsSupported)(Interface::as_raw(&codec), &CODECAPI_AVEncVideoEncodeQP);
            (supported, codec.IsModifiable(&CODECAPI_AVEncVideoEncodeQP))
        };
        let cqp =
            cqp && quantiser_usable(supported, modifiable) && set(&codec, &CODECAPI_AVEncVideoEncodeQP, 26u64).is_ok();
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
            // The pictures of `test`, which compares the sizes of two quantisers on them.
            // Copied from one texture that is then dropped: each texture created with initial data kept
            // about 1.2 MB of driver memory at 1080p (measured, 5 MB in all).
            let seed = Target::new(&gpu.dev, size, Some(&busy(size).data))?;
            for _ in 0..slots(gpu.vendor, format) {
                let (target, sample) = slot(&gpu.dev, size)?;
                unsafe { gpu.ctx.CopyResource(&target.tex, &seed.tex) };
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
            stalled: false,
            device_stalled: gpu.map(|g| g.stalled.clone()),
            cqp,
            format,
            size,
            duration: 10_000_000 / i64::from(fps.max(1)),
            name,
            ltr,
            roi,
            camera: None,
            _manager: manager,
            _startup: startup,
        })
    }

    /// Where the camera is in the next frames; its region is coded finer while the quantiser is raised.
    pub(super) fn camera(&mut self, camera: Option<Rect>) {
        self.camera = camera;
    }

    fn is_hardware(&self) -> bool {
        !self.targets.is_empty()
    }

    /// Hands over the packets that are finished. A software encoder has none left between two pictures.
    pub fn collect(&mut self, sink: PacketSink) -> Result<()> {
        if self.stalled { Ok(()) } else { self.pump(sink) }
    }

    /// The texture to draw the next frame into. Waits while the encoder still holds all of them.
    pub fn acquire(&mut self, sink: PacketSink) -> Result<&Target> {
        // One that wants a fourth picture before it returns the first would wait for ever: it gets one.
        if self.free.is_empty() && self.targets.len() < SLOTS {
            let begin = Instant::now();
            while self.free.is_empty() && begin.elapsed() < HOLDING {
                self.pump(&mut *sink)?;
                thread::sleep(POLL);
            }
            if self.free.is_empty() {
                let dev = unsafe { self.targets[0].tex.GetDevice() }.map_err(fail("Encoding video"))?;
                let (target, sample) = slot(&dev, self.size)?;
                self.free.push(self.targets.len());
                self.targets.push(target);
                self.samples.push(sample);
            }
        }
        self.wait_until(sink, |e| !e.free.is_empty())?;
        let slot = self.free.pop().expect("waited for a free slot");
        self.slot = Some(slot);
        Ok(&self.targets[slot])
    }

    /// Decides what the frame drawn from `screen` does with long-term references. `change` is what the screen
    /// did since the last frame. Call after drawing and before `submit`.
    pub fn retain(&mut self, gpu: &Gpu, screen: &Screen, change: Option<Change>, key: bool) {
        if let Some(Ltr { refs, reader, next }) = &mut self.ltr {
            *next = refs.step(change, key, &mut || reader.look(gpu, screen).ok());
        }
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
            // AV1 takes the same numbers unchanged: on AMD, offline scenes came out 30-60 % smaller than H.264
            // at the same SSIM (measured, all four quality modes), so no mapping is needed.
            set(&self.codec, &CODECAPI_AVEncVideoEncodeQP, u64::from(hint.qp)).map_err(&err)?;
        } else {
            set(&self.codec, &CODECAPI_AVEncCommonQuality, quality_for(hint.qp)).map_err(&err)?;
        }
        if let Some(ltr) = &mut self.ltr {
            let done = match std::mem::replace(&mut ltr.next, Action::None) {
                Action::None => Ok(()),
                Action::Mark(k) => set(&self.codec, &CODECAPI_AVEncVideoMarkLTRFrame, k as u32),
                // The flag in bit 16 has to be 1: the NVIDIA encoder refuses 0.
                Action::Use(k) => set(&self.codec, &CODECAPI_AVEncVideoUseLTRFrame, (1u32 << k) | (1 << 16)),
            };
            if let Err(e) = done {
                eprintln!("long-term references are off: {e}");
                self.ltr = None;
            }
        }
        if let (true, Some(area)) = (self.roi, camera_area(self.camera, self.size, hint.camera)) {
            // SAFETY: ROI_AREA is plain data.
            let bytes = unsafe { std::slice::from_raw_parts((&raw const area).cast::<u8>(), size_of::<ROI_AREA>()) };
            unsafe { sample.SetBlob(&MFSampleExtension_ROIRectangle, bytes) }.map_err(&err)?;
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
        if self.stalled {
            return Ok(()); // reported when it happened
        }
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
                self.stalled = true;
                if let Some(device) = &self.device_stalled {
                    device.store(true, Relaxed);
                }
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

    /// Encodes test frames and checks that packets come out and that the quantiser changes their size,
    /// then returns to the state of a new encoder. The first two frames are one picture at a fine and a
    /// coarse quantiser; an encoder that ignores the quantiser steers by a quality level from here on.
    pub fn test(&mut self) -> Result<()> {
        let mut sizes = Vec::new();
        let mut sink = |p: VideoPacket| {
            sizes.push(p.data.len());
            Ok(())
        };
        let hint = |i: i64| FrameHint {
            key: true,
            qp: [FINE_QP, COARSE_QP].get(i as usize).copied().unwrap_or(30),
            camera: 0,
        };
        if self.is_hardware() {
            // As many as there are at first; `acquire` adds to them for an encoder that keeps them all.
            for i in 0..self.targets.len() as i64 {
                self.acquire(&mut sink)?;
                self.submit(i * self.duration * UNIT, hint(i), &mut sink)?;
            }
        } else {
            let picture = busy(self.size);
            for i in 0..2 {
                self.submit_memory(&picture, i * self.duration * UNIT, hint(i), &mut sink)?;
            }
        }
        self.finish(&mut sink)?;
        if sizes.is_empty() {
            return Err(Error::platform("Starting the video encoder", "it accepted a picture and returned nothing"));
        }
        if self.cqp && !honours(&sizes) {
            self.cqp = false;
        }
        if !self.cqp {
            self.name.push_str(QUALITY_SCALE);
        }
        self.restart()
    }

    /// Returns to the state of a new encoder after a drain.
    fn restart(&mut self) -> Result<()> {
        let err = fail("Starting the video encoder");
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
    fn only_a_plain_yes_to_the_quantiser_counts() {
        let (yes, no, unknown) = (HRESULT(0), HRESULT(1), HRESULT(0x80004001u32 as i32));
        assert!(quantiser_usable(yes, yes));
        // The AMD encoder answers E_NOTIMPL here and still follows the quantiser (measured).
        assert!(quantiser_usable(yes, unknown));
        assert!(!quantiser_usable(yes, no));
        // S_FALSE and E_NOTIMPL both mean "not supported", and the crate folds S_FALSE into Ok.
        assert!(!quantiser_usable(no, yes));
        assert!(!quantiser_usable(unknown, yes));
    }

    #[test]
    fn only_the_measured_amd_h264_encoder_gets_three_textures() {
        assert_eq!(slots(AMD, VideoCodec::H264), 3);
        assert_eq!(slots(AMD, VideoCodec::Av1), 4);
        assert_eq!(slots(NVIDIA, VideoCodec::H264), 4);
        assert_eq!(slots(0x8086, VideoCodec::H264), 4);
    }

    #[test]
    fn amd_uses_low_latency_only_for_h264_up_to_30_fps_and_2880_x_1800() {
        use VideoCodec::{Av1, H264};
        assert!(low_latency(true, H264, 30, (1920, 1080)));
        assert!(low_latency(true, H264, 30, (2880, 1800)));
        assert!(!low_latency(true, H264, 31, (1920, 1080)));
        assert!(!low_latency(true, H264, 60, (1920, 1080)));
        assert!(!low_latency(true, H264, 30, (2881, 1800)));
        assert!(!low_latency(true, H264, 30, (3840, 2160)));
        assert!(!low_latency(true, Av1, 30, (1920, 1080)));
        // Other vendors always.
        for (format, fps, size) in [(H264, 60, (3840, 2160)), (Av1, 120, (7680, 2160))] {
            assert!(low_latency(false, format, fps, size));
        }
    }

    #[test]
    fn a_quantiser_that_is_ignored_leaves_the_sizes_alike() {
        assert!(honours(&[2000, 500]));
        assert!(!honours(&[2000, 1900]));
        assert!(!honours(&[500, 2000]));
        assert!(!honours(&[2000]));
    }

    #[test]
    fn the_camera_area_carries_the_schedulers_delta() {
        let camera = Some(Rect { x: 1800, y: 900, w: 300, h: 200 });
        let area = |camera, delta| camera_area(camera, (1920, 1080), delta).map(|a| (a.rect, a.QPDelta));
        // Clipped to the picture.
        assert_eq!(area(camera, -6), Some((RECT { left: 1800, top: 900, right: 1920, bottom: 1080 }, -6)));
        assert_eq!(area(camera, 4).map(|a| a.1), Some(4));
        assert_eq!(area(camera, 0), None);
        assert_eq!(area(None, -6), None);
        assert_eq!(area(Some(Rect { x: 1920, y: 0, w: 10, h: 10 }), -6), None);
    }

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
