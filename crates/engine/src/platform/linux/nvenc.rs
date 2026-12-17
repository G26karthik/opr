//! Hardware H.264 through NVIDIA's NVENC, loaded at run time (libnvidia-encode.so.1 and libcuda.so.1):
//! the binary links no codec, so the encoder terms are the driver's, as on Windows and macOS.
//! `Nvenc::new` opens a CUDA-device session and validates itself with one blank frame; every failure
//! is `Error::Unsupported`, and the caller falls back to OpenH264.
//!
//! Struct layouts are translated from nv-codec-headers `nvEncodeAPI.h`, tag n11.1.5.3 (NVENC API 11.1,
//! driver 470.57 or newer, MIT licence), and pinned by the size test below. All structs are zeroed
//! first, as the NVENC programming guide requires. The header has no per-frame QP, so a changed QP
//! is applied with `nvEncReconfigureEncoder` (no reset, no IDR) before the frame that wants it.

use crate::{
    Error, Result,
    frame::Nv12,
    video::{FrameHint, Nv12Encoder, PacketSink, VideoPacket},
};
use std::{
    ffi::{CStr, c_char, c_int, c_void},
    ptr::null_mut,
};

type Enc = *mut c_void;
type Ctx = *mut c_void;
type Status = u32;

// Constants from nvEncodeAPI.h.
const API_VERSION: u32 = 11 | (1 << 24);
/// `NVENCAPI_STRUCT_VERSION(v)`, with the `1u << 31` flag the structs that grew by one release carry.
const fn ver(v: u32, ext: bool) -> u32 {
    API_VERSION | (v << 16) | (0x7 << 28) | if ext { 1 << 31 } else { 0 }
}
const CONFIG_VER: u32 = ver(7, true);
const INIT_VER: u32 = ver(5, true);
const PRESET_CONFIG_VER: u32 = ver(4, true);
const PIC_VER: u32 = ver(4, true);
const RECONFIGURE_VER: u32 = ver(1, true);
const STRUCT_VER1: u32 = ver(1, false);
const FUNCTION_LIST_VER: u32 = ver(2, false);
const DEVICE_CUDA: u32 = 1;
const BUFFER_NV12: u32 = 1;
const PIC_STRUCT_FRAME: u32 = 1;
const PIC_TYPE_IDR: u32 = 3;
const PIC_FLAG_FORCEIDR: u32 = 2;
const PIC_FLAG_OUTPUT_SPSPPS: u32 = 4;
const RC_CONSTQP: u32 = 0;
const TUNING_ULTRA_LOW_LATENCY: u32 = 3;
const INFINITE_GOP: u32 = 0xffff_ffff;
const RC_FLAG_AQ: u32 = 1 << 3;
const RC_FLAG_LOOKAHEAD: u32 = 1 << 5;
const RC_FLAG_TEMPORAL_AQ: u32 = 1 << 8;
const H264_FLAG_REPEAT_SPSPPS: u32 = 1 << 12;

#[repr(C)]
#[derive(Clone, Copy)]
struct Guid(u32, u16, u16, [u8; 8]);

const CODEC_H264: Guid = Guid(0x6bc82762, 0x4e63, 0x4ca4, [0xaa, 0x85, 0x1e, 0x50, 0xf3, 0x21, 0xf6, 0xbf]);
const PROFILE_H264_HIGH: Guid = Guid(0xe7cbc309, 0x4f7a, 0x4b89, [0xaf, 0x2a, 0xd5, 0x37, 0xc9, 0x2b, 0xe3, 0x10]);
const PRESET_P4: Guid = Guid(0x90a7b826, 0xdf06, 0x4862, [0xb9, 0xd2, 0xcd, 0x6d, 0x73, 0xa0, 0x86, 0x81]);

#[repr(C)]
#[derive(Clone, Copy)]
struct Qp {
    inter_p: u32,
    inter_b: u32,
    intra: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RcParams {
    version: u32,
    mode: u32,
    const_qp: Qp,
    average_bit_rate: u32,
    max_bit_rate: u32,
    vbv_buffer_size: u32,
    vbv_initial_delay: u32,
    /// enableMinQP, enableMaxQP, enableInitialRCQP, enableAQ, -, enableLookahead, disableIadapt,
    /// disableBadapt, enableTemporalAQ, zeroReorderDelay, ... as bits from 0.
    flags: u32,
    min_qp: Qp,
    max_qp: Qp,
    initial_rc_qp: Qp,
    temporal_layer_idx_mask: u32,
    temporal_layer_qp: [u8; 8],
    target_quality: u8,
    target_quality_lsb: u8,
    lookahead_depth: u16,
    low_delay_key_frame_scale: u8,
    reserved1: [u8; 3],
    qp_map_mode: u32,
    multi_pass: u32,
    alpha_layer_bitrate_ratio: u32,
    cb_qp_index_offset: i8,
    cr_qp_index_offset: i8,
    reserved2: u16,
    reserved: [u32; 4],
}

/// The codec union of `NV_ENC_CONFIG`, as its H.264 member begins: bit flags, level, idrPeriod. The rest
/// is the preset's and is never touched; the union is 1792 bytes because the HEVC member is larger.
#[repr(C, align(8))]
#[derive(Clone, Copy)]
struct CodecConfig {
    flags: u32,
    level: u32,
    idr_period: u32,
    rest: [u32; 445],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Config {
    version: u32,
    profile_guid: Guid,
    gop_length: u32,
    frame_interval_p: i32,
    mono_chrome_encoding: u32,
    frame_field_mode: u32,
    mv_precision: u32,
    rc: RcParams,
    codec: CodecConfig,
    reserved: [u32; 278],
    reserved2: [*mut c_void; 64],
}

#[repr(C)]
struct PresetConfig {
    version: u32,
    config: Config,
    reserved1: [u32; 255],
    reserved2: [*mut c_void; 64],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct InitParams {
    version: u32,
    encode_guid: Guid,
    preset_guid: Guid,
    encode_width: u32,
    encode_height: u32,
    dar_width: u32,
    dar_height: u32,
    frame_rate_num: u32,
    frame_rate_den: u32,
    enable_encode_async: u32,
    enable_ptd: u32,
    flags: u32,
    priv_data_size: u32,
    priv_data: *mut c_void,
    encode_config: *mut Config,
    max_encode_width: u32,
    max_encode_height: u32,
    max_me_hint_counts_per_block: [[u32; 4]; 2],
    tuning_info: u32,
    buffer_format: u32,
    reserved: [u32; 287],
    reserved2: [*mut c_void; 64],
}

#[repr(C)]
struct Reconfigure {
    version: u32,
    init: InitParams,
    /// resetEncoder, forceIDR.
    flags: u32,
}

/// The codec union of `NV_ENC_PIC_PARAMS`; zero means "as the preset says" for H.264 with PTD on.
#[repr(C, align(8))]
struct PicCodec([u32; 384]);

#[repr(C)]
struct PicParams {
    version: u32,
    input_width: u32,
    input_height: u32,
    input_pitch: u32,
    encode_pic_flags: u32,
    frame_idx: u32,
    input_timestamp: u64,
    input_duration: u64,
    input_buffer: *mut c_void,
    output_bitstream: *mut c_void,
    completion_event: *mut c_void,
    buffer_fmt: u32,
    picture_struct: u32,
    picture_type: u32,
    codec: PicCodec,
    me_hint_counts_per_block: [[u32; 4]; 2],
    me_external_hints: *mut c_void,
    reserved1: [u32; 6],
    reserved2: [*mut c_void; 2],
    qp_delta_map: *mut i8,
    qp_delta_map_size: u32,
    reserved_bit_fields: u32,
    me_hint_ref_pic_dist: [u16; 2],
    alpha_buffer: *mut c_void,
    reserved3: [u32; 286],
    reserved4: [*mut c_void; 59],
}

#[repr(C)]
struct CreateInput {
    version: u32,
    width: u32,
    height: u32,
    memory_heap: u32,
    buffer_fmt: u32,
    reserved: u32,
    input_buffer: *mut c_void,
    sys_mem_buffer: *mut c_void,
    reserved1: [u32; 57],
    reserved2: [*mut c_void; 63],
}

#[repr(C)]
struct CreateBitstream {
    version: u32,
    size: u32,
    memory_heap: u32,
    reserved: u32,
    bitstream_buffer: *mut c_void,
    bitstream_buffer_ptr: *mut c_void,
    reserved1: [u32; 58],
    reserved2: [*mut c_void; 64],
}

#[repr(C)]
struct LockBitstream {
    version: u32,
    /// doNotWait.
    flags: u32,
    output_bitstream: *mut c_void,
    slice_offsets: *mut u32,
    frame_idx: u32,
    hw_encode_status: u32,
    num_slices: u32,
    bitstream_size_in_bytes: u32,
    output_timestamp: u64,
    output_duration: u64,
    bitstream_buffer_ptr: *mut c_void,
    picture_type: u32,
    picture_struct: u32,
    frame_avg_qp: u32,
    frame_satd: u32,
    ltr_frame_idx: u32,
    ltr_frame_bitmap: u32,
    temporal_id: u32,
    reserved: [u32; 12],
    intra_mb_count: u32,
    inter_mb_count: u32,
    average_mvx: i32,
    average_mvy: i32,
    alpha_layer_size_in_bytes: u32,
    reserved1: [u32; 218],
    reserved2: [*mut c_void; 64],
}

#[repr(C)]
struct LockInput {
    version: u32,
    /// doNotWait.
    flags: u32,
    input_buffer: *mut c_void,
    buffer_data_ptr: *mut c_void,
    pitch: u32,
    reserved1: [u32; 251],
    reserved2: [*mut c_void; 64],
}

#[repr(C)]
struct OpenParams {
    version: u32,
    device_type: u32,
    device: *mut c_void,
    reserved: *mut c_void,
    api_version: u32,
    reserved1: [u32; 253],
    reserved2: [*mut c_void; 64],
}

type NvFn<A> = Option<unsafe extern "C" fn(Enc, A) -> Status>;

/// `NV_ENCODE_API_FUNCTION_LIST`: slots this file does not call stay untyped.
#[repr(C)]
struct FunctionList {
    version: u32,
    reserved: u32,
    open_session: *const c_void,
    get_encode_guid_count: *const c_void,
    get_encode_profile_guid_count: *const c_void,
    get_encode_profile_guids: *const c_void,
    get_encode_guids: *const c_void,
    get_input_format_count: *const c_void,
    get_input_formats: *const c_void,
    get_encode_caps: *const c_void,
    get_encode_preset_count: *const c_void,
    get_encode_preset_guids: *const c_void,
    get_encode_preset_config: *const c_void,
    initialize: NvFn<*mut InitParams>,
    create_input_buffer: NvFn<*mut CreateInput>,
    destroy_input_buffer: NvFn<*mut c_void>,
    create_bitstream_buffer: NvFn<*mut CreateBitstream>,
    destroy_bitstream_buffer: NvFn<*mut c_void>,
    encode_picture: NvFn<*mut PicParams>,
    lock_bitstream: NvFn<*mut LockBitstream>,
    unlock_bitstream: NvFn<*mut c_void>,
    lock_input_buffer: NvFn<*mut LockInput>,
    unlock_input_buffer: NvFn<*mut c_void>,
    get_encode_stats: *const c_void,
    get_sequence_params: *const c_void,
    register_async_event: *const c_void,
    unregister_async_event: *const c_void,
    map_input_resource: *const c_void,
    unmap_input_resource: *const c_void,
    destroy_encoder: Option<unsafe extern "C" fn(Enc) -> Status>,
    invalidate_ref_frames: *const c_void,
    open_session_ex: Option<unsafe extern "C" fn(*mut OpenParams, *mut Enc) -> Status>,
    register_resource: *const c_void,
    unregister_resource: *const c_void,
    reconfigure_encoder: NvFn<*mut Reconfigure>,
    reserved1: *const c_void,
    create_mv_buffer: *const c_void,
    destroy_mv_buffer: *const c_void,
    run_motion_estimation_only: *const c_void,
    get_last_error_string: Option<unsafe extern "C" fn(Enc) -> *const c_char>,
    set_io_cuda_streams: *const c_void,
    get_encode_preset_config_ex: Option<unsafe extern "C" fn(Enc, Guid, Guid, u32, *mut PresetConfig) -> Status>,
    get_sequence_param_ex: *const c_void,
    reserved2: [*const c_void; 277],
}

/// The entry points used, checked non-null once.
struct Nv {
    open_session_ex: unsafe extern "C" fn(*mut OpenParams, *mut Enc) -> Status,
    preset_config_ex: unsafe extern "C" fn(Enc, Guid, Guid, u32, *mut PresetConfig) -> Status,
    initialize: unsafe extern "C" fn(Enc, *mut InitParams) -> Status,
    create_input: unsafe extern "C" fn(Enc, *mut CreateInput) -> Status,
    destroy_input: unsafe extern "C" fn(Enc, *mut c_void) -> Status,
    create_bitstream: unsafe extern "C" fn(Enc, *mut CreateBitstream) -> Status,
    destroy_bitstream: unsafe extern "C" fn(Enc, *mut c_void) -> Status,
    encode: unsafe extern "C" fn(Enc, *mut PicParams) -> Status,
    lock_bitstream: unsafe extern "C" fn(Enc, *mut LockBitstream) -> Status,
    unlock_bitstream: unsafe extern "C" fn(Enc, *mut c_void) -> Status,
    lock_input: unsafe extern "C" fn(Enc, *mut LockInput) -> Status,
    unlock_input: unsafe extern "C" fn(Enc, *mut c_void) -> Status,
    destroy_encoder: unsafe extern "C" fn(Enc) -> Status,
    reconfigure: unsafe extern "C" fn(Enc, *mut Reconfigure) -> Status,
    last_error: unsafe extern "C" fn(Enc) -> *const c_char,
}

/// CUDA driver API, enough to own one context.
struct Cuda {
    init: unsafe extern "C" fn(u32) -> c_int,
    device_get: unsafe extern "C" fn(*mut c_int, c_int) -> c_int,
    device_name: unsafe extern "C" fn(*mut c_char, c_int, c_int) -> c_int,
    ctx_create: unsafe extern "C" fn(*mut Ctx, u32, c_int) -> c_int,
    ctx_destroy: unsafe extern "C" fn(Ctx) -> c_int,
    ctx_push: unsafe extern "C" fn(Ctx) -> c_int,
    ctx_pop: unsafe extern "C" fn(*mut Ctx) -> c_int,
}

struct Api {
    _encode: libloading::Library,
    _cuda: libloading::Library,
    cuda: Cuda,
    nv: Nv,
}

fn unsupported(why: impl std::fmt::Display) -> Error {
    Error::Unsupported(format!("NVENC: {why}"))
}

/// All-zero value of a C struct made of integers, pointers and optional function pointers.
fn zeroed<T>() -> T {
    // SAFETY: only used for the plain-data structs above, for which all-zero is a valid value.
    unsafe { std::mem::zeroed() }
}

/// # Safety
/// `T` must be the C type of symbol `name` (NUL-terminated) and the library must outlive the copy.
unsafe fn sym<T: Copy>(lib: &libloading::Library, name: &'static [u8]) -> Result<T> {
    // SAFETY: the caller promises the type.
    unsafe { lib.get::<T>(name) }
        .map(|s| *s)
        .map_err(|_| unsupported(format!("no {}", String::from_utf8_lossy(&name[..name.len() - 1]))))
}

fn load() -> Result<Api> {
    let encode = unsafe { libloading::Library::new("libnvidia-encode.so.1") }
        .map_err(|_| unsupported("no libnvidia-encode.so.1"))?;
    let cuda = unsafe { libloading::Library::new("libcuda.so.1") }.map_err(|_| unsupported("no libcuda.so.1"))?;
    // SAFETY: each symbol is declared with the signature of the C header of the same name; the
    // libraries outlive the table (kept in the struct).
    unsafe {
        let create: unsafe extern "C" fn(*mut FunctionList) -> Status = sym(&encode, b"NvEncodeAPICreateInstance\0")?;
        let mut list: FunctionList = zeroed();
        list.version = FUNCTION_LIST_VER;
        let status = create(&mut list);
        if status != 0 {
            return Err(unsupported(format!(
                "NvEncodeAPICreateInstance returned {status} (driver older than API 11.1?)"
            )));
        }
        let slot = |name: &str| unsupported(format!("driver has no {name}"));
        let nv = Nv {
            open_session_ex: list.open_session_ex.ok_or_else(|| slot("nvEncOpenEncodeSessionEx"))?,
            preset_config_ex: list.get_encode_preset_config_ex.ok_or_else(|| slot("nvEncGetEncodePresetConfigEx"))?,
            initialize: list.initialize.ok_or_else(|| slot("nvEncInitializeEncoder"))?,
            create_input: list.create_input_buffer.ok_or_else(|| slot("nvEncCreateInputBuffer"))?,
            destroy_input: list.destroy_input_buffer.ok_or_else(|| slot("nvEncDestroyInputBuffer"))?,
            create_bitstream: list.create_bitstream_buffer.ok_or_else(|| slot("nvEncCreateBitstreamBuffer"))?,
            destroy_bitstream: list.destroy_bitstream_buffer.ok_or_else(|| slot("nvEncDestroyBitstreamBuffer"))?,
            encode: list.encode_picture.ok_or_else(|| slot("nvEncEncodePicture"))?,
            lock_bitstream: list.lock_bitstream.ok_or_else(|| slot("nvEncLockBitstream"))?,
            unlock_bitstream: list.unlock_bitstream.ok_or_else(|| slot("nvEncUnlockBitstream"))?,
            lock_input: list.lock_input_buffer.ok_or_else(|| slot("nvEncLockInputBuffer"))?,
            unlock_input: list.unlock_input_buffer.ok_or_else(|| slot("nvEncUnlockInputBuffer"))?,
            destroy_encoder: list.destroy_encoder.ok_or_else(|| slot("nvEncDestroyEncoder"))?,
            reconfigure: list.reconfigure_encoder.ok_or_else(|| slot("nvEncReconfigureEncoder"))?,
            last_error: list.get_last_error_string.ok_or_else(|| slot("nvEncGetLastErrorString"))?,
        };
        let cu = Cuda {
            init: sym(&cuda, b"cuInit\0")?,
            device_get: sym(&cuda, b"cuDeviceGet\0")?,
            device_name: sym(&cuda, b"cuDeviceGetName\0")?,
            ctx_create: sym(&cuda, b"cuCtxCreate_v2\0")?,
            ctx_destroy: sym(&cuda, b"cuCtxDestroy_v2\0")?,
            ctx_push: sym(&cuda, b"cuCtxPushCurrent_v2\0")?,
            ctx_pop: sym(&cuda, b"cuCtxPopCurrent_v2\0")?,
        };
        Ok(Api { _encode: encode, _cuda: cuda, cuda: cu, nv })
    }
}

fn cuda_check(status: c_int, what: &'static str) -> Result<()> {
    if status == 0 { Ok(()) } else { Err(Error::platform(what, format!("CUDA returned {status}"))) }
}

/// Makes the CUDA context current on this thread until dropped; the encoder may be created on
/// one thread and used on another, so nothing leaves it current in between.
struct Current(unsafe extern "C" fn(*mut Ctx) -> c_int);

impl Drop for Current {
    fn drop(&mut self) {
        let mut popped = null_mut();
        // SAFETY: balances the push in `Nvenc::current`.
        unsafe { (self.0)(&mut popped) };
    }
}

pub struct Nvenc {
    api: Api,
    ctx: Ctx,
    enc: Enc,
    input: *mut c_void,
    output: *mut c_void,
    /// Boxed so the pointers inside `reconfigure.init` stay valid.
    config: Box<Config>,
    reconfigure: Box<Reconfigure>,
    gpu: String,
    w: u32,
    h: u32,
    fps: u32,
    frame: u32,
    qp: u8,
}

impl Nvenc {
    pub fn new(w: u32, h: u32, fps: u32) -> Result<Self> {
        let mut this = Self {
            api: load()?,
            ctx: null_mut(),
            enc: null_mut(),
            input: null_mut(),
            output: null_mut(),
            config: Box::new(zeroed()),
            reconfigure: Box::new(zeroed()),
            gpu: String::new(),
            w,
            h,
            fps: fps.max(1),
            frame: 0,
            qp: 26,
        };
        this.setup().and_then(|()| this.probe()).map_err(|e| match e {
            Error::Unsupported(_) => e,
            e => unsupported(e),
        })?;
        Ok(this)
    }

    fn check(&self, status: Status, what: &'static str) -> Result<()> {
        if status == 0 {
            return Ok(());
        }
        let mut detail = format!("NVENC returned {status}");
        if !self.enc.is_null() {
            // SAFETY: the string belongs to the session and is valid until the next call.
            let msg = unsafe { (self.api.nv.last_error)(self.enc) };
            if !msg.is_null() {
                detail += &format!(": {}", unsafe { CStr::from_ptr(msg) }.to_string_lossy());
            }
        }
        Err(Error::platform(what, detail))
    }

    fn current(&self) -> Result<Current> {
        // SAFETY: `ctx` is the context this struct created.
        cuda_check(unsafe { (self.api.cuda.ctx_push)(self.ctx) }, "Making the CUDA context current")?;
        Ok(Current(self.api.cuda.ctx_pop))
    }

    fn set_qp(&mut self, qp: u8) {
        let q = u32::from(qp);
        self.config.rc.const_qp = Qp { inter_p: q, inter_b: q, intra: q };
        self.qp = qp;
    }

    fn setup(&mut self) -> Result<()> {
        let (w, h) = (self.w, self.h);
        let cu = &self.api.cuda;
        let (mut device, mut name) = (0, [0 as c_char; 128]);
        // SAFETY: out-pointers are locals; the name buffer length is passed.
        unsafe {
            cuda_check((cu.init)(0), "Starting CUDA")?;
            cuda_check((cu.device_get)(&mut device, 0), "Finding the GPU")?;
            cuda_check((cu.device_name)(name.as_mut_ptr(), name.len() as c_int, device), "Naming the GPU")?;
            self.gpu = CStr::from_ptr(name.as_ptr()).to_string_lossy().into_owned();
            cuda_check((cu.ctx_create)(&mut self.ctx, 0, device), "Creating the CUDA context")?;
            // Creation made it current here; see `Current`.
            let mut popped = null_mut();
            cuda_check((cu.ctx_pop)(&mut popped), "Releasing the CUDA context")?;
        }
        let _current = self.current()?;
        let nv = &self.api.nv;

        let mut open: OpenParams = zeroed();
        open.version = STRUCT_VER1;
        open.device_type = DEVICE_CUDA;
        open.device = self.ctx;
        open.api_version = API_VERSION;
        // SAFETY: `open` is a zeroed, versioned struct; `enc` receives the session.
        let status = unsafe { (nv.open_session_ex)(&mut open, &mut self.enc) };
        if status != 0 {
            self.enc = null_mut();
        }
        self.check(status, "Opening the NVENC session")?;

        let mut preset: Box<PresetConfig> = Box::new(zeroed());
        preset.version = PRESET_CONFIG_VER;
        preset.config.version = CONFIG_VER;
        let status =
            unsafe { (nv.preset_config_ex)(self.enc, CODEC_H264, PRESET_P4, TUNING_ULTRA_LOW_LATENCY, &mut *preset) };
        self.check(status, "Reading the encoder preset")?;
        *self.config = preset.config;
        self.config.version = CONFIG_VER;
        self.config.profile_guid = PROFILE_H264_HIGH;
        self.config.gop_length = INFINITE_GOP;
        self.config.frame_interval_p = 1;
        self.config.rc.mode = RC_CONSTQP;
        self.config.rc.multi_pass = 0;
        self.config.rc.flags &= !(RC_FLAG_AQ | RC_FLAG_LOOKAHEAD | RC_FLAG_TEMPORAL_AQ);
        self.config.codec.flags |= H264_FLAG_REPEAT_SPSPPS;
        self.config.codec.idr_period = INFINITE_GOP;
        self.set_qp(26);

        let config: *mut Config = &mut *self.config;
        let (fps, nv) = (self.fps, &self.api.nv);
        self.reconfigure.version = RECONFIGURE_VER;
        let init = &mut self.reconfigure.init;
        init.version = INIT_VER;
        init.encode_guid = CODEC_H264;
        init.preset_guid = PRESET_P4;
        init.encode_width = w;
        init.encode_height = h;
        init.dar_width = w;
        init.dar_height = h;
        init.frame_rate_num = fps;
        init.frame_rate_den = 1;
        init.enable_ptd = 1;
        init.encode_config = config;
        init.tuning_info = TUNING_ULTRA_LOW_LATENCY;
        init.buffer_format = BUFFER_NV12;
        let status = unsafe { (nv.initialize)(self.enc, init) };
        self.check(status, "Starting the encoder")?;

        let mut input: CreateInput = zeroed();
        input.version = STRUCT_VER1;
        input.width = w;
        input.height = h;
        input.buffer_fmt = BUFFER_NV12;
        let status = unsafe { (nv.create_input)(self.enc, &mut input) };
        self.check(status, "Creating the input buffer")?;
        self.input = input.input_buffer;

        let mut bitstream: CreateBitstream = zeroed();
        bitstream.version = STRUCT_VER1;
        bitstream.size = (w * h * 2).max(1 << 20);
        let status = unsafe { (nv.create_bitstream)(self.enc, &mut bitstream) };
        self.check(status, "Creating the output buffer")?;
        self.output = bitstream.bitstream_buffer;
        Ok(())
    }

    /// One blank key frame must come out with SPS, PPS and an IDR slice (a driver that opens but
    /// emits something else falls back instead of corrupting a recording).
    fn probe(&mut self) -> Result<()> {
        let blank = Nv12::new(self.w, self.h);
        let mut packets = Vec::new();
        self.encode(&blank, -1, FrameHint { key: true, qp: 26 }, &mut |p| {
            packets.push(p);
            Ok(())
        })?;
        let ok = packets.len() == 1
            && packets[0].key
            && nal_types(&packets[0].data).iter().filter(|&&t| t == 7 || t == 8 || t == 5).count() == 3;
        self.frame = 0;
        if ok { Ok(()) } else { Err(unsupported("driver output has no SPS/PPS/IDR key frame")) }
    }

    /// Copies the picture into the input buffer, row by row at the buffer's pitch.
    fn upload(&self, frame: &Nv12) -> Result<u32> {
        let nv = &self.api.nv;
        let mut lock: LockInput = zeroed();
        lock.version = STRUCT_VER1;
        lock.input_buffer = self.input;
        self.check(unsafe { (nv.lock_input)(self.enc, &mut lock) }, "Locking the input buffer")?;
        let (w, h, pitch) = (self.w as usize, self.h as usize, lock.pitch as usize);
        let base = lock.buffer_data_ptr as *mut u8;
        let (luma, chroma) = frame.data.split_at(w * h);
        // SAFETY: the buffer holds `pitch` bytes per row for h luma rows, then h / 2 chroma rows;
        // `encode` checked that the frame is w x h.
        unsafe {
            for (row, src) in luma.chunks_exact(w).enumerate() {
                std::ptr::copy_nonoverlapping(src.as_ptr(), base.add(row * pitch), w);
            }
            for (row, src) in chroma.chunks_exact(w).enumerate() {
                std::ptr::copy_nonoverlapping(src.as_ptr(), base.add((h + row) * pitch), w);
            }
        }
        self.check(unsafe { (nv.unlock_input)(self.enc, self.input) }, "Unlocking the input buffer")?;
        Ok(lock.pitch)
    }
}

fn nal_types(data: &[u8]) -> Vec<u8> {
    let mut types = Vec::new();
    let mut i = 0;
    while i + 3 < data.len() {
        if data[i..].starts_with(&[0, 0, 0, 1]) {
            types.push(data[i + 4] & 31);
            i += 4;
        } else if data[i..].starts_with(&[0, 0, 1]) {
            types.push(data[i + 3] & 31);
            i += 3;
        } else {
            i += 1;
        }
    }
    types
}

impl Nv12Encoder for Nvenc {
    fn encode(&mut self, frame: &Nv12, pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        if (frame.w, frame.h) != (self.w, self.h) || frame.data.len() != (self.w * self.h * 3 / 2) as usize {
            return Err(Error::platform("Encoding a picture", "the picture size changed"));
        }
        let _current = self.current()?;
        if hint.qp != self.qp {
            self.set_qp(hint.qp);
            self.reconfigure.flags = 0;
            let status = unsafe { (self.api.nv.reconfigure)(self.enc, &mut *self.reconfigure) };
            self.check(status, "Changing the quantiser")?;
        }
        let pitch = self.upload(frame)?;

        let nv = &self.api.nv;
        let mut pic: Box<PicParams> = Box::new(zeroed());
        pic.version = PIC_VER;
        pic.input_width = self.w;
        pic.input_height = self.h;
        pic.input_pitch = pitch;
        pic.encode_pic_flags = if hint.key { PIC_FLAG_FORCEIDR | PIC_FLAG_OUTPUT_SPSPPS } else { 0 };
        pic.frame_idx = self.frame;
        pic.input_timestamp = pts as u64;
        pic.input_buffer = self.input;
        pic.output_bitstream = self.output;
        pic.buffer_fmt = BUFFER_NV12;
        pic.picture_struct = PIC_STRUCT_FRAME;
        pic.picture_type = if hint.key { PIC_TYPE_IDR } else { 0 };
        // Synchronous mode without B-frames: NEED_MORE_INPUT (17) cannot be a normal answer here.
        self.check(unsafe { (nv.encode)(self.enc, &mut *pic) }, "Encoding a picture")?;
        self.frame = self.frame.wrapping_add(1);

        let mut lock: Box<LockBitstream> = Box::new(zeroed());
        lock.version = STRUCT_VER1;
        lock.output_bitstream = self.output;
        self.check(unsafe { (nv.lock_bitstream)(self.enc, &mut *lock) }, "Reading the encoded picture")?;
        // SAFETY: the driver owns `size` bytes at the pointer until the buffer is unlocked.
        let data = unsafe {
            std::slice::from_raw_parts(lock.bitstream_buffer_ptr as *const u8, lock.bitstream_size_in_bytes as usize)
        }
        .to_vec();
        let key = hint.key || lock.picture_type == PIC_TYPE_IDR;
        self.check(unsafe { (nv.unlock_bitstream)(self.enc, self.output) }, "Unlocking the encoded picture")?;
        if !data.is_empty() {
            sink(VideoPacket { pts, key, data })?;
        }
        Ok(())
    }

    /// One frame at a time is encoded, so nothing remains to flush; resources go in `Drop`.
    fn finish(&mut self, _sink: PacketSink) -> Result<()> {
        Ok(())
    }

    fn name(&self) -> String {
        if self.gpu.is_empty() { "NVENC H.264".into() } else { format!("NVENC H.264 ({})", self.gpu) }
    }
}

impl Drop for Nvenc {
    fn drop(&mut self) {
        if self.ctx.is_null() {
            return;
        }
        let nv = &self.api.nv;
        {
            let _current = self.current();
            // SAFETY: handles are those this struct created; null marks the ones never created.
            unsafe {
                if !self.output.is_null() {
                    (nv.destroy_bitstream)(self.enc, self.output);
                }
                if !self.input.is_null() {
                    (nv.destroy_input)(self.enc, self.input);
                }
                if !self.enc.is_null() {
                    (nv.destroy_encoder)(self.enc);
                }
            }
        }
        // SAFETY: nothing of the session remains, and the context is not current.
        unsafe { (self.api.cuda.ctx_destroy)(self.ctx) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::offset_of;

    #[test]
    fn struct_layouts_match_the_c_headers() {
        // sizeof() / offsetof() / version macros from nvEncodeAPI.h n11.1.5.3, compiled with gcc
        // (a printf of each, see docs/research/linux-vaapi.md).
        assert_eq!(size_of::<Guid>(), 16);
        assert_eq!(size_of::<Qp>(), 12);
        assert_eq!(size_of::<RcParams>(), 128);
        assert_eq!(size_of::<CodecConfig>(), 1792);
        assert_eq!(size_of::<Config>(), 3584);
        assert_eq!(size_of::<PresetConfig>(), 5128);
        assert_eq!(size_of::<InitParams>(), 1808);
        assert_eq!(size_of::<Reconfigure>(), 1824);
        assert_eq!(size_of::<PicCodec>(), 1536);
        assert_eq!(size_of::<PicParams>(), 3344);
        assert_eq!(size_of::<CreateInput>(), 776);
        assert_eq!(size_of::<CreateBitstream>(), 776);
        assert_eq!(size_of::<LockBitstream>(), 1544);
        assert_eq!(size_of::<LockInput>(), 1544);
        assert_eq!(size_of::<OpenParams>(), 1552);
        assert_eq!(size_of::<FunctionList>(), 2552);
        assert_eq!(offset_of!(Config, rc), 40);
        assert_eq!(offset_of!(Config, codec), 168);
        assert_eq!(offset_of!(Config, reserved2), 3072);
        assert_eq!(offset_of!(InitParams, priv_data), 80);
        assert_eq!(offset_of!(InitParams, tuning_info), 136);
        assert_eq!(offset_of!(InitParams, reserved2), 1296);
        assert_eq!(offset_of!(Reconfigure, init), 8);
        assert_eq!(offset_of!(PicParams, codec), 80);
        assert_eq!(offset_of!(PicParams, qp_delta_map), 1696);
        assert_eq!(offset_of!(PicParams, alpha_buffer), 1720);
        assert_eq!(offset_of!(LockBitstream, output_bitstream), 8);
        assert_eq!(offset_of!(LockBitstream, bitstream_size_in_bytes), 36);
        assert_eq!(offset_of!(LockBitstream, bitstream_buffer_ptr), 56);
        assert_eq!(offset_of!(FunctionList, lock_input_buffer), 160);
        assert_eq!(offset_of!(FunctionList, destroy_encoder), 224);
        assert_eq!(offset_of!(FunctionList, open_session_ex), 240);
        assert_eq!(offset_of!(FunctionList, reconfigure_encoder), 264);
        assert_eq!(offset_of!(FunctionList, get_last_error_string), 304);
        assert_eq!(offset_of!(FunctionList, get_encode_preset_config_ex), 320);
    }

    #[test]
    fn version_fields_follow_the_header_macro() {
        assert_eq!(CONFIG_VER, 4043767819);
        assert_eq!(INIT_VER, 4043636747);
        assert_eq!(PRESET_CONFIG_VER, 4043571211);
        assert_eq!(PIC_VER, 4043571211);
        assert_eq!(RECONFIGURE_VER, 4043374603);
        assert_eq!(STRUCT_VER1, 1895890955);
        assert_eq!(FUNCTION_LIST_VER, 1895956491);
    }

    #[test]
    fn annex_b_nal_types_are_found() {
        let stream = [0, 0, 0, 1, 0x67, 9, 0, 0, 1, 0x68, 9, 0, 0, 0, 1, 0x65, 9];
        assert_eq!(nal_types(&stream), [7, 8, 5]);
        assert!(nal_types(&[]).is_empty());
    }

    /// A moving gradient: every frame differs from the last.
    fn picture(w: u32, h: u32, i: u32) -> Nv12 {
        let mut frame = Nv12::new(w, h);
        let (luma, chroma) = frame.planes_mut();
        for (n, px) in luma.iter_mut().enumerate() {
            let (x, y) = (n as u32 % w, n as u32 / w);
            *px = 16 + ((x * 3 + y + i * 7) % 220) as u8;
        }
        for (n, px) in chroma.iter_mut().enumerate() {
            *px = 64 + ((n as u32 / 2 + i * 3) % 128) as u8;
        }
        frame
    }

    /// On a machine with an NVIDIA encoder this encodes 30 changing frames at varying QPs with a
    /// forced key frame in the middle and checks the packet shape; everywhere else it proves the
    /// probe refuses cleanly. With `OPR_NVENC_DUMP=/path/stem` it writes `stem.h264` and the source
    /// `stem.nv12` for decoding with ffmpeg.
    #[test]
    fn encodes_or_refuses_cleanly() {
        let (w, h) = (640, 360);
        let Ok(mut encoder) = Nvenc::new(w, h, 30) else {
            return eprintln!("skipped: no NVENC encoder on this machine");
        };
        eprintln!("encoder: {}", encoder.name());
        let (mut packets, mut stream, mut source) = (Vec::new(), Vec::new(), Vec::new());
        for i in 0..30u32 {
            let (key, qp) = (i % 15 == 0, [26u8, 30, 40, 18, 26][i as usize % 5]);
            let frame = picture(w, h, i);
            source.extend_from_slice(&frame.data);
            encoder
                .encode(&frame, i as i64 * 33_333_333, FrameHint { key, qp }, &mut |p| {
                    stream.extend_from_slice(&p.data);
                    packets.push((p.pts, p.key, nal_types(&p.data)));
                    Ok(())
                })
                .unwrap();
        }
        assert_eq!(packets.len(), 30);
        for (i, (pts, key, nals)) in packets.iter().enumerate() {
            assert_eq!(*pts, i as i64 * 33_333_333);
            assert_eq!(*key, i % 15 == 0, "frame {i}");
            if *key {
                assert!(nals.contains(&7) && nals.contains(&8) && nals.contains(&5), "frame {i}: {nals:?}");
            } else {
                assert!(!nals.contains(&5) && nals.contains(&1), "frame {i}: {nals:?}");
            }
        }
        if let Ok(stem) = std::env::var("OPR_NVENC_DUMP") {
            std::fs::write(format!("{stem}.h264"), &stream).unwrap();
            std::fs::write(format!("{stem}.nv12"), &source).unwrap();
        }
    }
}
