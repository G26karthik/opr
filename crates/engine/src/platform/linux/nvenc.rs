//! Hardware H.264 through NVIDIA's NVENC, loaded at run time (libnvidia-encode.so.1 and libcuda.so.1; on
//! Windows nvEncodeAPI64.dll and nvcuda.dll, where it reaches an NVIDIA chip that Media Foundation does not):
//! the binary links no codec, so the encoder terms are the driver's, as on Windows and macOS.
//! `Nvenc::new` opens a CUDA-device session and validates itself with one blank frame; every failure
//! is `Error::Unsupported`, and the caller falls back to OpenH264.
//!
//! Struct layouts are translated from nv-codec-headers `nvEncodeAPI.h`, tag n11.1.5.3 (NVENC API 11.1,
//! driver 470.57 or newer, MIT licence), and pinned by the size test below. All structs are zeroed
//! first, as the NVENC programming guide requires. The header has no per-frame QP, so a changed QP
//! is applied with `nvEncReconfigureEncoder` (no reset, no IDR) before the frame that wants it.
//!
//! Two things come from `Nv12Encoder::scene`: long-term references (pictures the screen returns to are
//! marked and predicted from, see `refs`; "LTR per picture" mode, queried with
//! `NV_ENC_CAPS_NUM_MAX_LTR_FRAMES`) and a quantiser delta over the camera rectangle (`qpDeltaMap`, one
//! signed byte per macroblock, the delta the scheduler asks for in `FrameHint::camera`).

use crate::{
    Error, Result,
    frame::{Nv12, Rect},
    refs::{Action, KEPT, Refs},
    video::{Change, FrameHint, Nv12Encoder, PacketSink, VideoPacket},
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
/// `NvEncodeAPIGetMaxSupportedVersion` packs the version as (major << 4) | minor; ours is 11.1.
const API_VERSION_PACKED: u32 = (11 << 4) | 1;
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
const H264_FLAG_ENABLE_LTR: u32 = 1 << 14;
const CAP_NUM_MAX_LTR_FRAMES: u32 = 40;
const QP_MAP_DELTA: u32 = 2;
/// Words of `CodecConfig::rest` (byte offset in `NV_ENC_CONFIG_H264` minus 12, over 4): maxNumRefFrames
/// at byte 60, ltrNumFrames at 184, ltrTrustMode at 188.
const H264_MAX_REF_FRAMES: usize = 12;
const H264_LTR_NUM_FRAMES: usize = 43;
const H264_LTR_TRUST_MODE: usize = 44;
/// Words of `PicCodec` (`NV_ENC_PIC_PARAMS_H264`): the bit field at byte 20 (ltrMarkFrame is bit 2,
/// ltrUseFrames bit 3), ltrMarkFrameIdx at byte 56, ltrUseFrameBitmap at byte 60.
const PIC_LTR_FLAGS: usize = 5;
const PIC_LTR_MARK: u32 = 1 << 2;
const PIC_LTR_USE: u32 = 1 << 3;
const PIC_LTR_MARK_IDX: usize = 14;
const PIC_LTR_USE_BITMAP: usize = 15;
/// The picture `refs` compares: rows by columns of mean luma.
const COLUMNS: usize = 64;
const ROWS: usize = 18;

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

/// `NV_ENC_CAPS_PARAM`.
#[repr(C)]
struct CapsParam {
    version: u32,
    caps_to_query: u32,
    reserved: [u32; 62],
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
    get_encode_caps: Option<unsafe extern "C" fn(Enc, Guid, *mut CapsParam, *mut c_int) -> Status>,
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
    caps: unsafe extern "C" fn(Enc, Guid, *mut CapsParam, *mut c_int) -> Status,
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

#[cfg(not(windows))]
const LIBRARIES: [&str; 2] = ["libnvidia-encode.so.1", "libcuda.so.1"];
#[cfg(windows)]
const LIBRARIES: [&str; 2] = ["nvEncodeAPI64.dll", "nvcuda.dll"];

fn library(name: &str) -> Result<libloading::Library> {
    // SAFETY: the driver's libraries, whose initialisers have no preconditions.
    #[cfg(not(windows))]
    let library = unsafe { libloading::Library::new(name) };
    // From System32 only, so that a file planted beside the program is not loaded.
    #[cfg(windows)]
    let library =
        unsafe { libloading::os::windows::Library::load_with_flags(name, 0x800) }.map(libloading::Library::from);
    library.map_err(|_| unsupported(format!("no {name}")))
}

fn load() -> Result<Api> {
    let [encode, cuda] = LIBRARIES;
    let (encode, cuda) = (library(encode)?, library(cuda)?);
    // SAFETY: each symbol is declared with the signature of the C header of the same name; the
    // libraries outlive the table (kept in the struct).
    unsafe {
        // Asked first: a driver older than the structs below must be refused before any call that takes them.
        let max_version: unsafe extern "C" fn(*mut u32) -> Status =
            sym(&encode, b"NvEncodeAPIGetMaxSupportedVersion\0")?;
        let mut max = 0;
        let status = max_version(&mut max);
        if status != 0 || max < API_VERSION_PACKED {
            return Err(unsupported(format!(
                "driver supports NVENC API {}.{} (status {status}), need 11.1",
                max >> 4,
                max & 15
            )));
        }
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
            caps: list.get_encode_caps.ok_or_else(|| slot("nvEncGetEncodeCaps"))?,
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
    /// Long-term references, when the driver has slots and no call has failed.
    ltr: Option<Refs>,
    /// From `scene`, for the next picture.
    change: Option<Change>,
    camera: Option<Rect>,
    /// `qpMapMode` is delta and every picture carries `map`; switched on with the first camera delta.
    map_on: bool,
    map_failed: bool,
    map: Vec<i8>,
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
            ltr: None,
            change: None,
            camera: None,
            map_on: false,
            map_failed: false,
            map: Vec::new(),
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

    /// `NV_ENC_CAPS_NUM_MAX_LTR_FRAMES`; 0 when the driver cannot say.
    fn max_ltr_frames(&self) -> u32 {
        let mut caps: CapsParam = zeroed();
        caps.version = STRUCT_VER1;
        caps.caps_to_query = CAP_NUM_MAX_LTR_FRAMES;
        let mut value = 0;
        // SAFETY: `caps` is a versioned struct and `value` an int, both locals.
        let status = unsafe { (self.api.nv.caps)(self.enc, CODEC_H264, &mut caps, &mut value) };
        if status == 0 { value.max(0) as u32 } else { 0 }
    }

    /// "LTR per picture" mode (ltrTrustMode 0): the encoder marks and uses what each picture asks for.
    /// maxNumRefFrames leaves room for the short-term reference next to the long-term ones.
    fn long_term_config(&mut self, slots: u32) {
        let codec = &mut self.config.codec;
        codec.flags |= H264_FLAG_ENABLE_LTR;
        codec.rest[H264_LTR_NUM_FRAMES] = slots;
        codec.rest[H264_LTR_TRUST_MODE] = 0;
        codec.rest[H264_MAX_REF_FRAMES] = codec.rest[H264_MAX_REF_FRAMES].max(slots + 1);
        // The preset's drops-unused behaviour is AMD's; NVIDIA keeps the other slots when one is used.
        self.ltr = Some(Refs::new(slots as usize, false));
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
        let slots = KEPT.min(self.max_ltr_frames());
        if slots > 0 {
            self.long_term_config(slots);
        }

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
        let mut status = unsafe { (nv.initialize)(self.enc, init) };
        if status != 0 && self.ltr.is_some() {
            // The one message, as for any other long-term reference call that fails.
            eprintln!("long-term references are off: {}", self.check(status, "Starting the encoder").unwrap_err());
            self.ltr = None;
            self.config.codec.flags &= !H264_FLAG_ENABLE_LTR;
            self.config.codec.rest[H264_LTR_NUM_FRAMES] = 0;
            status = unsafe { (self.api.nv.initialize)(self.enc, &mut self.reconfigure.init) };
        }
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

    /// A driver that opens but emits no SPS/PPS/IDR key frame falls back instead.
    fn probe(&mut self) -> Result<()> {
        // The blank picture is no part of the recording: no references, no base QP learned from it.
        let ltr = self.ltr.take();
        let ok = super::blank_key_frame_is_valid(self, self.w, self.h);
        self.ltr = ltr;
        self.frame = 0;
        if ok? { Ok(()) } else { Err(unsupported("driver output has no SPS/PPS/IDR key frame")) }
    }

    /// Applies `config` (QP, quantiser map mode) to the running session: no reset, no key frame.
    fn reconfigure(&mut self) -> Status {
        self.reconfigure.flags = 0;
        // SAFETY: `reconfigure.init.encode_config` points at `config`, which this struct owns.
        unsafe { (self.api.nv.reconfigure)(self.enc, &mut *self.reconfigure) }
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

/// Mean luma of a `COLUMNS` x `ROWS` grid over the picture, the cheap look `refs` compares; none below that
/// size. Same sampling as the Media Foundation path (`video/thumb.rs`).
// shortcut: the grid sees the whole composed picture, camera included, so a moving camera can stop a
// return to a kept picture from matching; upgrade by sampling the screen layer before composing.
fn thumbnail(luma: &[u8], w: usize, h: usize) -> Option<Vec<u8>> {
    if w < COLUMNS || h < ROWS {
        return None;
    }
    let mut out = Vec::with_capacity(COLUMNS * ROWS);
    for row in 0..ROWS {
        let line = &luma[(row * 2 + 1) * h / (ROWS * 2) * w..][..w];
        for col in 0..COLUMNS {
            let span = &line[col * w / COLUMNS..(col + 1) * w / COLUMNS];
            out.push((span.iter().map(|&p| u32::from(p)).sum::<u32>() / span.len() as u32) as u8);
        }
    }
    Some(out)
}

/// `qpDeltaMap`: one signed byte per 16x16 macroblock in raster order, `delta` over the macroblocks the
/// rectangle touches and 0 elsewhere (nvEncodeAPI.h, `qpDeltaMap`).
fn delta_map(w: u32, h: u32, rect: Option<Rect>, delta: i8, out: &mut Vec<i8>) {
    let (cols, rows) = (w.div_ceil(16) as usize, h.div_ceil(16) as usize);
    out.clear();
    out.resize(cols * rows, 0);
    let Some(r) = rect.and_then(|r| r.intersect(Rect { x: 0, y: 0, w, h })) else { return };
    let (x0, x1) = (r.x as usize / 16, (r.x as usize + r.w as usize).div_ceil(16));
    let (y0, y1) = (r.y as usize / 16, (r.y as usize + r.h as usize).div_ceil(16));
    for row in y0..y1 {
        out[row * cols + x0..row * cols + x1].fill(delta);
    }
}

impl Nv12Encoder for Nvenc {
    fn encode(&mut self, frame: &Nv12, pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        if (frame.w, frame.h) != (self.w, self.h) || frame.data.len() != (self.w * self.h * 3 / 2) as usize {
            return Err(Error::platform("Encoding a picture", "the picture size changed"));
        }
        let _current = self.current()?;
        let (change, camera) = (self.change.take(), self.camera);
        // The delta map is switched on with the first camera delta of a recording that has a camera; a
        // recording without one never changes mode.
        let enable_map = hint.camera != 0 && camera.is_some() && !self.map_on && !self.map_failed;
        if hint.qp != self.qp || enable_map {
            self.set_qp(hint.qp);
            if enable_map {
                self.config.rc.qp_map_mode = QP_MAP_DELTA;
            }
            let mut status = self.reconfigure();
            if enable_map {
                if status == 0 {
                    self.map_on = true;
                } else {
                    eprintln!(
                        "the camera keeps no extra quality: {}",
                        self.check(status, "Changing the quantiser").unwrap_err()
                    );
                    self.map_failed = true;
                    self.config.rc.qp_map_mode = 0;
                    status = self.reconfigure();
                }
            }
            self.check(status, "Changing the quantiser")?;
        }
        if self.map_on {
            delta_map(self.w, self.h, camera.filter(|_| hint.camera != 0), hint.camera, &mut self.map);
        }
        let (w, h) = (self.w as usize, self.h as usize);
        let action = match self.ltr.as_mut() {
            Some(refs) => refs.step(change, hint.key, &mut || thumbnail(&frame.data[..w * h], w, h)),
            None => Action::None,
        };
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
        if self.map_on {
            pic.qp_delta_map = self.map.as_mut_ptr();
            pic.qp_delta_map_size = self.map.len() as u32;
        }
        match action {
            Action::None => {}
            Action::Mark(k) => {
                pic.codec.0[PIC_LTR_FLAGS] |= PIC_LTR_MARK;
                pic.codec.0[PIC_LTR_MARK_IDX] = k as u32;
            }
            Action::Use(k) => {
                pic.codec.0[PIC_LTR_FLAGS] |= PIC_LTR_USE;
                pic.codec.0[PIC_LTR_USE_BITMAP] = 1 << k;
            }
        }
        // Synchronous mode without B-frames: NEED_MORE_INPUT (17) cannot be a normal answer here.
        let mut status = unsafe { (nv.encode)(self.enc, &mut *pic) };
        if status != 0 && action != Action::None {
            eprintln!("long-term references are off: {}", self.check(status, "Encoding a picture").unwrap_err());
            self.ltr = None;
            pic.codec.0[PIC_LTR_FLAGS] &= !(PIC_LTR_MARK | PIC_LTR_USE);
            pic.codec.0[PIC_LTR_MARK_IDX] = 0;
            pic.codec.0[PIC_LTR_USE_BITMAP] = 0;
            status = unsafe { (nv.encode)(self.enc, &mut *pic) };
        }
        self.check(status, "Encoding a picture")?;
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

    fn scene(&mut self, change: Option<Change>, camera: Option<Rect>) {
        (self.change, self.camera) = (change, camera);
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
    use super::{super::nal_types, *};
    use std::mem::offset_of;

    #[test]
    fn struct_layouts_match_the_c_headers() {
        // sizeof() / offsetof() / version macros from nvEncodeAPI.h n11.1.5.3, compiled with gcc
        // (a printf of each, see docs/dev/research/linux-vaapi.md).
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
        assert_eq!(size_of::<CapsParam>(), 256);
        // NV_ENC_CONFIG_H264: maxNumRefFrames 60, ltrNumFrames 184, ltrTrustMode 188 (the union starts at
        // flags; `rest` after flags, level and idrPeriod, 12 bytes in).
        assert_eq!(offset_of!(CodecConfig, rest), 12);
        assert_eq!(
            (H264_MAX_REF_FRAMES, H264_LTR_NUM_FRAMES, H264_LTR_TRUST_MODE),
            ((60 - 12) / 4, (184 - 12) / 4, (188 - 12) / 4)
        );
        // NV_ENC_PIC_PARAMS_H264: bit field at 20, ltrMarkFrameIdx 56, ltrUseFrameBitmap 60.
        assert_eq!((PIC_LTR_FLAGS, PIC_LTR_MARK_IDX, PIC_LTR_USE_BITMAP), (20 / 4, 56 / 4, 60 / 4));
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
    fn packed_api_version_is_eleven_point_one() {
        assert_eq!((API_VERSION & 0xff, API_VERSION >> 24), (API_VERSION_PACKED >> 4, API_VERSION_PACKED & 15));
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
    fn the_thumbnail_is_the_mean_luma_of_a_grid() {
        assert_eq!(thumbnail(&[0; 63 * 100], 63, 100), None);
        let (w, h) = (128, 36);
        let luma: Vec<u8> = (0..w * h).map(|n| if n % w < w / 2 { 10 } else { 200 }).collect();
        let t = thumbnail(&luma, w, h).unwrap();
        assert_eq!(t.len(), COLUMNS * ROWS);
        assert_eq!((t[0], t[COLUMNS / 2 - 1], t[COLUMNS / 2], t[COLUMNS * ROWS - 1]), (10, 10, 200, 200));
    }

    #[test]
    fn the_delta_map_covers_the_macroblocks_the_camera_touches() {
        let mut map = Vec::new();
        // 40x36 is 3x3 macroblocks; a 20x4 rectangle at (14, 20) touches columns 0..=2 and row 1.
        delta_map(40, 36, Some(Rect { x: 14, y: 20, w: 20, h: 4 }), -6, &mut map);
        assert_eq!(map, [0, 0, 0, -6, -6, -6, 0, 0, 0]);
        // Partly outside is clipped; fully outside or none touches nothing.
        delta_map(40, 36, Some(Rect { x: 30, y: -5, w: 100, h: 10 }), -6, &mut map);
        assert_eq!(map, [0, -6, -6, 0, 0, 0, 0, 0, 0]);
        delta_map(40, 36, Some(Rect { x: 100, y: 0, w: 5, h: 5 }), -6, &mut map);
        assert!(map.iter().all(|&d| d == 0) && map.len() == 9);
        delta_map(40, 36, None, -6, &mut map);
        assert!(map.iter().all(|&d| d == 0));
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
                .encode(&frame, i as i64 * 33_333_333, FrameHint { key, qp, camera: 0 }, &mut |p| {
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

    // Measurements on physical NVIDIA hardware (also WSL, where the driver is the Windows one). Both are
    // ignored; OPR_NVENC_DIR is the directory for the streams, ffmpeg must be on PATH.
    const MW: usize = 1920;
    const MH: usize = 1080;
    const SEGMENT: usize = 30;
    const N: usize = SEGMENT * 6;
    const BLOCK: Rect = Rect { x: 1600, y: 900, w: 64, h: 64 };

    fn xorshift(x: &mut u64) -> u64 {
        *x ^= *x << 13;
        *x ^= *x >> 7;
        *x ^= *x << 17;
        *x
    }

    /// Dense text-like cells on a plain background, so the picture costs what a screen of text costs.
    fn slide(dark: bool) -> Vec<u8> {
        let ([bg, fg], mut x) =
            if dark { ([40u8, 220], 0x1234_5678_9ABC_DEF1u64) } else { ([235, 30], 0x9E37_79B9_7F4A_7C15) };
        let mut p = vec![bg; MW * MH];
        for cy in 0..MH / 18 {
            for cx in 0..MW / 10 {
                let bits = xorshift(&mut x);
                for py in 0..18 {
                    for px in 0..8 {
                        if !bits.is_multiple_of(4) && bits >> (8 * (py / 3).min(7) + px) & 1 == 1 {
                            p[(cy * 18 + py) * MW + cx * 10 + px] = fg;
                        }
                    }
                }
            }
        }
        p
    }

    /// Frame `i` of the sequence: slide A or B by segment, and a 64x64 block that differs on every frame.
    fn sequence_frame(i: usize, (a, b): (&[u8], &[u8])) -> Vec<u8> {
        let mut out = if (i / SEGMENT).is_multiple_of(2) { a } else { b }.to_vec();
        let mut x = 0x2545_F491_0000_0000u64 ^ (i as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        for py in 0..BLOCK.h as usize {
            for px in 0..BLOCK.w as usize {
                out[(BLOCK.y as usize + py) * MW + BLOCK.x as usize + px] = 16 + (xorshift(&mut x) % 220) as u8;
            }
        }
        out
    }

    fn nv12(luma: &[u8]) -> Nv12 {
        let mut frame = Nv12::new(MW as u32, MH as u32);
        frame.planes_mut().0.copy_from_slice(luma);
        frame
    }

    fn region_psnr(a: &[u8], b: &[u8], r: Rect) -> f64 {
        let (mut sum, mut n) = (0f64, 0f64);
        for y in r.y as usize..(r.y as usize + r.h as usize) {
            for x in r.x as usize..(r.x as usize + r.w as usize) {
                sum += (f64::from(a[y * MW + x]) - f64::from(b[y * MW + x])).powi(2);
                n += 1.0;
            }
        }
        10.0 * (255.0 * 255.0 / (sum / n).max(1e-9)).log10()
    }

    /// Writes the stream, decodes it with ffmpeg and hands every decoded luma plane to `each`; returns the
    /// number of frames decoded and what ffmpeg said.
    fn decode(path: &str, stream: &[u8], mut each: impl FnMut(usize, &[u8])) -> (usize, String) {
        use std::{
            io::Read,
            process::{Command, Stdio},
        };
        std::fs::write(path, stream).unwrap();
        let mut child = Command::new("ffmpeg")
            .args(["-v", "error", "-f", "h264", "-i", path, "-f", "rawvideo", "-pix_fmt", "yuv420p", "-"])
            .stdout(Stdio::piped())
            .stderr(std::fs::File::create(format!("{path}.log")).unwrap())
            .spawn()
            .expect("ffmpeg");
        let mut out = child.stdout.take().unwrap();
        let mut raw = vec![0u8; MW * MH * 3 / 2];
        let mut n = 0;
        while out.read_exact(&mut raw).is_ok() {
            each(n, &raw[..MW * MH]);
            n += 1;
        }
        let _ = child.wait();
        let log = std::fs::read_to_string(format!("{path}.log")).unwrap_or_default();
        (n, log.lines().take(3).collect::<Vec<_>>().join(" | "))
    }

    /// Slides A B A B A B (30 frames each) with a changing block, at QP 26, with and without long-term
    /// references; every frame must decode. Compare docs/dev/research/compression.md section 10.
    #[test]
    #[ignore = "physical NVIDIA hardware; OPR_NVENC_DIR is the output directory"]
    fn long_term_references_save_bytes_on_returns() {
        let dir = std::env::var("OPR_NVENC_DIR").expect("OPR_NVENC_DIR is not set");
        let slides = (slide(false), slide(true));
        let mut totals = Vec::new();
        // The last run changes the QP every few frames, which is a reconfigure each time: the kept
        // pictures must survive it.
        for (long_term, wobble) in [(false, false), (true, false), (true, true)] {
            let mut encoder = Nvenc::new(MW as u32, MH as u32, 30).expect("NVENC");
            if long_term {
                assert!(encoder.ltr.is_some(), "the driver reports no long-term reference slots");
            } else {
                encoder.ltr = None;
            }
            let (mut sizes, mut stream, mut keys) = (Vec::new(), Vec::new(), 0);
            for i in 0..N {
                let luma = sequence_frame(i, (&slides.0, &slides.1));
                let change = if i % SEGMENT == 0 { Change::WHOLE } else { Change::of(MW as u32, MH as u32, &[BLOCK]) };
                encoder.scene(Some(change), None);
                encoder
                    .encode(
                        &nv12(&luma),
                        i as i64 * 33_333_333,
                        FrameHint { key: i == 0, qp: 26 + 4 * u8::from(wobble && i / 3 % 2 == 1), camera: 0 },
                        &mut |p| {
                            sizes.push(p.data.len());
                            keys += usize::from(p.key);
                            stream.extend_from_slice(&p.data);
                            Ok(())
                        },
                    )
                    .unwrap();
            }
            assert_eq!(encoder.ltr.is_some(), long_term, "a long-term reference call failed");
            let mut psnr = Vec::new();
            let (decoded, errors) = decode(&format!("{dir}/ltr_{long_term}_{wobble}.h264"), &stream, |i, got| {
                let want = sequence_frame(i, (&slides.0, &slides.1));
                psnr.push(region_psnr(&want, got, Rect { x: 0, y: 0, w: MW as u32, h: MH as u32 }));
            });
            let returns: Vec<usize> = (2..6).map(|s| sizes[s * SEGMENT]).collect();
            println!(
                "{} long-term {long_term}, QP changes {wobble}: {} bytes, {keys} key, return frames {returns:?} (sum {}), decoded {decoded}/{N}, PSNR min {:.2} mean {:.2} dB, ffmpeg: {}",
                encoder.name(),
                sizes.iter().sum::<usize>(),
                returns.iter().sum::<usize>(),
                psnr.iter().cloned().fold(f64::MAX, f64::min),
                psnr.iter().sum::<f64>() / psnr.len().max(1) as f64,
                if errors.is_empty() { "no errors" } else { &errors },
            );
            assert_eq!(decoded, N, "every frame decodes");
            assert!(errors.is_empty(), "{errors}");
            totals.push(sizes.iter().sum::<usize>());
        }
        assert!(totals[1] < totals[0] && totals[2] < totals[0], "long-term references should save bytes: {totals:?}");
    }

    /// The presenter clip of crates/bench/scripts/presenter.py (NV12 pictures on stdin, 30 a second) through the
    /// scheduler and this encoder; writes the same files as the Windows offline harness.
    #[test]
    #[ignore = "physical NVIDIA hardware; driven by crates/bench/scripts/presenter.py"]
    fn presenter() {
        use std::io::Read;
        let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"));
        let numbers = |name: &str| -> Vec<u32> { var(name).split([',', 'x']).map(|n| n.parse().unwrap()).collect() };
        let (size, r, out) = (numbers("OPR_OFFLINE_SIZE"), numbers("OPR_OFFLINE_CAMERA"), var("OPR_OFFLINE_OUT"));
        let (w, h, fps) = (size[0], size[1], var("OPR_OFFLINE_FPS").parse::<u32>().unwrap());
        let camera = Rect { x: r[0] as i32, y: r[1] as i32, w: r[2], h: r[3] };
        let mut encoder = Nvenc::new(w, h, fps).expect("NVENC");
        let mut scheduler = crate::schedule::Scheduler::new(crate::platform::Quality::Automatic, (w, h), fps);
        let (mut now, mut last) = (Nv12::new(w, h), Vec::new());
        let (mut stream, mut rows, mut spent) = (Vec::new(), Vec::new(), std::time::Duration::ZERO);
        let mut stdin = std::io::stdin().lock();
        for tick in 0.. {
            if stdin.read_exact(&mut now.data).is_err() {
                break;
            }
            // Luma tells what changed, inside and outside the camera rectangle.
            let (mut inside, mut outside) = (false, last.is_empty());
            for (i, (a, b)) in now.data.iter().zip(&last).enumerate().take((w * h) as usize) {
                if a != b {
                    let (x, y) = ((i as u32 % w) as i32 - camera.x, (i as u32 / w) as i32 - camera.y);
                    if (0..camera.w as i32).contains(&x) && (0..camera.h as i32).contains(&y) {
                        inside = true;
                    } else {
                        outside = true;
                    }
                }
            }
            last.clone_from(&now.data);
            let pts = tick * 1_000_000_000 / i64::from(fps);
            let change = outside.then_some(Change::WHOLE);
            if let Some(hint) = scheduler.tick(pts, change, inside) {
                encoder.scene(change, Some(camera));
                let mut bytes = 0;
                let start = std::time::Instant::now();
                encoder
                    .encode(&now, pts, hint, &mut |p| {
                        bytes += p.data.len();
                        stream.extend_from_slice(&p.data);
                        Ok(())
                    })
                    .unwrap();
                spent += start.elapsed();
                scheduler.spent(bytes);
                rows.push(format!("{pts},{bytes},{},{}", u8::from(hint.key), hint.qp));
            }
        }
        let ms = spent.as_secs_f64() * 1000.0 / rows.len() as f64;
        println!("NVENC: {} frames, {} bytes, {ms:.2} ms per frame", rows.len(), stream.len());
        std::fs::write(format!("{out}.h264"), stream).unwrap();
        std::fs::write(format!("{out}.csv"), format!("pts,bytes,key,qp\n{}\n", rows.join("\n"))).unwrap();
    }

    /// A scrolling text picture at a raised QP: the camera rectangle against an equal rectangle elsewhere,
    /// with the delta map and without. Frames 0..10 are at the base QP 24, the rest at 36.
    #[test]
    #[ignore = "physical NVIDIA hardware; OPR_NVENC_DIR is the output directory"]
    fn the_camera_keeps_quality_at_a_raised_qp() {
        let dir = std::env::var("OPR_NVENC_DIR").expect("OPR_NVENC_DIR is not set");
        let page = slide(false);
        let camera = Rect { x: 1472, y: 768, w: 384, h: 208 };
        let control = Rect { x: 64, y: 768, w: 384, h: 208 };
        // The page scrolls; both rectangles are video-like: a gradient with fresh noise on every frame.
        let shown = |i: usize| -> Vec<u8> {
            let shift = (i * 3) % MW;
            let mut out: Vec<u8> =
                page.chunks(MW).flat_map(|row| row[shift..].iter().chain(&row[..shift])).copied().collect();
            let mut x = 0x9E37_79B9_7F4A_7C15u64 ^ (i as u64 + 1).wrapping_mul(0x2545_F491_4F6C_DD1D);
            for r in [camera, control] {
                for y in 0..r.h as usize {
                    for px in 0..r.w as usize {
                        let noise = (xorshift(&mut x) % 41) as usize;
                        out[(r.y as usize + y) * MW + r.x as usize + px] = (60 + (px + y) / 4 + noise) as u8;
                    }
                }
            }
            out
        };
        let mut results = Vec::new();
        for with_map in [false, true] {
            let mut encoder = Nvenc::new(MW as u32, MH as u32, 30).expect("NVENC");
            let (mut bytes, mut stream) = (0, Vec::new());
            for i in 0..40 {
                encoder.scene(Some(Change::WHOLE), with_map.then_some(camera));
                let hint =
                    FrameHint { key: i == 0, qp: if i < 10 { 24 } else { 36 }, camera: if i < 10 { 0 } else { -6 } };
                encoder
                    .encode(&nv12(&shown(i)), i as i64 * 33_333_333, hint, &mut |p| {
                        if i >= 10 {
                            bytes += p.data.len();
                        }
                        stream.extend_from_slice(&p.data);
                        Ok(())
                    })
                    .unwrap();
            }
            assert_eq!(encoder.map_on, with_map, "the delta map is on exactly when asked for");
            let (mut inside, mut outside) = (0.0, 0.0);
            let (decoded, errors) = decode(&format!("{dir}/qp_map_{with_map}.h264"), &stream, |i, got| {
                if i >= 10 {
                    let want = shown(i);
                    inside += region_psnr(&want, got, camera) / 30.0;
                    outside += region_psnr(&want, got, control) / 30.0;
                }
            });
            println!(
                "delta map {with_map}: {bytes} bytes at QP 36, camera {inside:.2} dB, equal region elsewhere {outside:.2} dB, decoded {decoded}/40, ffmpeg: {}",
                if errors.is_empty() { "no errors" } else { &errors },
            );
            assert_eq!(decoded, 40);
            results.push((bytes, inside, outside));
        }
        assert!(results[1].1 > results[0].1 + 0.5, "the camera gains quality: {results:?}");
        assert!((results[1].2 - results[0].2).abs() < 0.5, "the rest does not change: {results:?}");
    }
}
