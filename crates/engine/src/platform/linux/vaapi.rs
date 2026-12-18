//! Hardware H.264 through VA-API, loaded at run time from the system libraries: the binary links
//! no codec, so the encoder terms are the driver's, as on Windows and macOS. `VaApi::new` probes
//! (render node, H.264 High encode slice, CQP) and validates itself with one blank frame; every
//! failure is `Error::Unsupported`, and the caller falls back to OpenH264.
//!
//! Struct layouts are translated from the system `va/va.h` and `va/va_enc_h264.h` (VA-API 1.20)
//! and pinned by the size test below; `va_reserved` tails must stay zero.

use super::portal::DmaFrame;
use crate::{
    Error, Result,
    frame::{Layer, Nv12, Rect},
    soft,
    video::{Change, FrameHint, Nv12Encoder, PacketSink, VideoPacket},
};
use std::{
    ffi::{CStr, c_char, c_int, c_void},
    fs::File,
    os::fd::{AsRawFd, FromRawFd},
};

// IDs and constants from va.h / va_enc_h264.h.
type Display = *mut c_void;
const SUCCESS: i32 = 0;
const INVALID_ID: u32 = 0xffff_ffff;
const PROFILE_H264_HIGH: i32 = 7;
const ENTRYPOINT_ENC_SLICE: i32 = 6;
const ENTRYPOINT_ENC_SLICE_LP: i32 = 8; // low-power: the only H.264 encoder on some Intel GPUs
const RT_FORMAT_YUV420: u32 = 0x0000_0001;
const RC_CQP: u32 = 0x0000_0010;
const ATTRIB_RT_FORMAT: i32 = 0;
const ATTRIB_RATE_CONTROL: i32 = 5;
const ATTRIB_ENC_ROI: i32 = 25;
const FOURCC_NV12: u32 = u32::from_le_bytes(*b"NV12");
const BUF_CODED: u32 = 21;
const BUF_SEQUENCE: u32 = 22;
const BUF_PICTURE: u32 = 23;
const BUF_SLICE: u32 = 24;
const BUF_MISC: u32 = 27; // VAEncMiscParameterBufferType
const MISC_ROI: u32 = 10; // VAEncMiscParameterTypeROI
/// Quantiser change of the macroblocks under the camera while the QP is raised.
const CAMERA_DELTA: i8 = -6;
const INIT_QP: u8 = 26;
const PIC_SHORT_TERM_REF: u32 = 0x0000_0008;
// Video processing (VPP) and DRM PRIME 2 import, from va.h / va_vpp.h / va_drmcommon.h.
const PROFILE_NONE: i32 = -1;
const ENTRYPOINT_VIDEO_PROC: i32 = 10;
const RT_FORMAT_RGB32: u32 = 0x0000_0010;
const BUF_PIPELINE: u32 = 41;
const ATTRIB_MEMORY_TYPE: u32 = 6;
const ATTRIB_EXTERNAL_BUFFER: u32 = 7;
const SURFACE_ATTRIB_SETTABLE: u32 = 2;
const GENERIC_INTEGER: i32 = 1;
const GENERIC_POINTER: i32 = 3;
const MEM_TYPE_DRM_PRIME_2: u32 = 0x4000_0000;
const EXPORT_READ_ONLY: u32 = 1;
const EXPORT_COMPOSED_LAYERS: u32 = 8;
const COLOR_STANDARD_BT709: u32 = 2;
const RANGE_REDUCED: u8 = 1;
const RANGE_FULL: u8 = 2;
const FILTER_SCALING_HQ: u32 = 0x0000_0200;
const BLACK: u32 = 0xff00_0000;
const MODIFIER_LINEAR: u64 = 0;
const MODIFIER_INVALID: u64 = 0x00ff_ffff_ffff_ffff;

/// VAEncROI (va.h): the rectangle and, in constant-QP mode, always a QP delta.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct RoiRegion {
    x: i16,
    y: i16,
    w: u16,
    h: u16,
    value: i8,
}

/// VAEncMiscParameterBuffer { u32 type; u32 data[] } holding a VAEncMiscParameterBufferROI at
/// byte 4, as the header lays it out (the pointer sits 8 bytes into the payload). Packed to 4
/// so the 8-byte pointer lands where the C struct has it; libva copies the 44 bytes.
#[repr(C, packed(4))]
struct MiscRoi {
    kind: u32,
    num_roi: u32,
    max_delta_qp: i8, // ignored in constant-QP mode
    min_delta_qp: i8,
    pad: [u8; 2],
    roi: *mut RoiRegion,
    /// bit 0 roi_value_is_qp_delta; ignored in constant-QP mode, set anyway.
    flags: u32,
    reserved: [u32; 5], // va_reserved[4] plus the tail the 8-byte alignment adds
}

/// The camera rectangle in the picture, clipped to it, in VA's 16-bit fields.
fn roi_rect(camera: Rect, w: u32, h: u32) -> Option<RoiRegion> {
    let r = camera.intersect(Rect { x: 0, y: 0, w, h })?;
    let fits = |v: u32| u16::try_from(v).ok().filter(|&v| v <= i16::MAX as u16);
    Some(RoiRegion {
        x: fits(r.x as u32)? as i16,
        y: fits(r.y as u32)? as i16,
        w: fits(r.w)?,
        h: fits(r.h)?,
        value: CAMERA_DELTA,
    })
}

type Fn1 = unsafe extern "C" fn(Display) -> i32;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ConfigAttrib {
    kind: i32,
    value: u32,
}

/// VASurfaceAttrib with its VAGenericValue; the union is carried as 64 bits.
#[repr(C)]
#[derive(Clone, Copy)]
struct SurfaceAttrib {
    kind: u32,
    flags: u32,
    value_kind: i32,
    value: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PrimeObject {
    fd: i32,
    size: u32,
    modifier: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PrimeLayer {
    drm_format: u32,
    planes: u32,
    object_index: [u32; 4],
    offset: [u32; 4],
    pitch: [u32; 4],
}

/// VADRMPRIMESurfaceDescriptor, to import a DMA-BUF and to export a surface.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PrimeDescriptor {
    fourcc: u32,
    width: u32,
    height: u32,
    num_objects: u32,
    objects: [PrimeObject; 4],
    num_layers: u32,
    layers: [PrimeLayer; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Region {
    x: i16,
    y: i16,
    w: u16,
    h: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ColorProperties {
    chroma_location: u8,
    range: u8,
    primaries: u8,
    transfer: u8,
    matrix: u8,
    reserved: [u8; 3],
}

/// VAProcPipelineParameterBuffer. Pointers the converter does not use stay null.
#[repr(C)]
struct PipelineParam {
    surface: u32,
    surface_region: *const Region,
    surface_color_standard: u32,
    output_region: *const Region,
    output_background_color: u32,
    output_color_standard: u32,
    pipeline_flags: u32,
    filter_flags: u32,
    filters: *mut u32,
    num_filters: u32,
    forward_references: *mut u32,
    num_forward: u32,
    backward_references: *mut u32,
    num_backward: u32,
    rotation_state: u32,
    blend_state: *const c_void,
    mirror_state: u32,
    additional_outputs: *mut u32,
    num_additional_outputs: u32,
    input_surface_flag: u32,
    output_surface_flag: u32,
    input_color: ColorProperties,
    output_color: ColorProperties,
    processing_mode: u32,
    output_hdr_metadata: *const c_void,
    reserved: [u32; 16],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PictureH264 {
    picture_id: u32,
    frame_idx: u32,
    flags: u32,
    top_order: i32,
    bottom_order: i32,
    reserved: [u32; 4],
}
impl Default for PictureH264 {
    fn default() -> Self {
        Self { picture_id: INVALID_ID, frame_idx: 0, flags: 0, top_order: 0, bottom_order: 0, reserved: [0; 4] }
    }
}

#[repr(C)]
struct SequenceParam {
    seq_id: u8,
    level_idc: u8,
    _pad: [u8; 2],
    intra_period: u32,
    intra_idr_period: u32,
    ip_period: u32,
    bits_per_second: u32,
    max_num_ref_frames: u32,
    width_mbs: u16,
    height_mbs: u16,
    seq_fields: u32,
    bit_depth_luma_minus8: u8,
    bit_depth_chroma_minus8: u8,
    num_ref_in_cycle: u8,
    _pad2: u8,
    offset_non_ref: i32,
    offset_top_bottom: i32,
    offset_ref: [i32; 256],
    cropping_flag: u8,
    _pad3: [u8; 3],
    crop: [u32; 4],
    vui_flag: u8,
    _pad4: [u8; 3],
    vui_fields: u32,
    aspect_idc: u8,
    _pad5: [u8; 3],
    sar: [u32; 2],
    num_units_in_tick: u32,
    time_scale: u32,
    reserved: [u32; 4],
}

#[repr(C)]
struct PictureParam {
    current: PictureH264,
    references: [PictureH264; 16],
    coded_buf: u32,
    pic_id: u8,
    seq_id: u8,
    last_picture: u8,
    _pad: u8,
    frame_num: u16,
    pic_init_qp: u8,
    ref_l0_minus1: u8,
    ref_l1_minus1: u8,
    chroma_offset: i8,
    second_chroma_offset: i8,
    _pad2: u8,
    pic_fields: u32,
    reserved: [u32; 4],
}

#[repr(C)]
struct SliceParam {
    macroblock_address: u32,
    num_macroblocks: u32,
    macroblock_info: u32,
    slice_type: u8,
    pic_id: u8,
    idr_pic_id: u16,
    poc_lsb: u16,
    _pad: u16,
    delta_bottom: i32,
    delta: [i32; 2],
    direct_spatial: u8,
    ref_override: u8,
    ref_l0_minus1: u8,
    ref_l1_minus1: u8,
    list0: [PictureH264; 32],
    list1: [PictureH264; 32],
    luma_log2_denom: u8,
    chroma_log2_denom: u8,
    luma_weight_l0: u8,
    _pad2: u8,
    luma_weight_l0_v: [i16; 32],
    luma_offset_l0_v: [i16; 32],
    chroma_weight_l0: u8,
    _pad3: u8,
    chroma_weight_l0_v: [[i16; 2]; 32],
    chroma_offset_l0_v: [[i16; 2]; 32],
    luma_weight_l1: u8,
    _pad4: u8,
    luma_weight_l1_v: [i16; 32],
    luma_offset_l1_v: [i16; 32],
    chroma_weight_l1: u8,
    _pad5: u8,
    chroma_weight_l1_v: [[i16; 2]; 32],
    chroma_offset_l1_v: [[i16; 2]; 32],
    cabac_init_idc: u8,
    slice_qp_delta: i8,
    disable_deblocking: u8,
    alpha_offset: i8,
    beta_offset: i8,
    _pad6: u8,
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ImageFormat {
    fourcc: u32,
    byte_order: u32,
    bits_per_pixel: u32,
    depth: u32,
    masks: [u32; 4],
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Image {
    image_id: u32,
    format: ImageFormat,
    buf: u32,
    width: u16,
    height: u16,
    data_size: u32,
    num_planes: u32,
    pitches: [u32; 3],
    offsets: [u32; 3],
    num_palette: i32,
    entry_bytes: i32,
    component_order: [i8; 4],
    reserved: [u32; 4],
}

#[repr(C)]
struct CodedSegment {
    size: u32,
    bit_offset: u32,
    status: u32,
    reserved0: u32,
    buf: *mut c_void,
    next: *mut CodedSegment,
    reserved: [u32; 4],
}

/// One function table for both libraries; the libraries stay loaded for its lifetime.
struct Api {
    _va: libloading::Library,
    _drm: libloading::Library,
    get_display_drm: unsafe extern "C" fn(c_int) -> Display,
    initialize: unsafe extern "C" fn(Display, *mut c_int, *mut c_int) -> i32,
    terminate: Fn1,
    vendor: unsafe extern "C" fn(Display) -> *const c_char,
    query_profiles: unsafe extern "C" fn(Display, *mut i32, *mut c_int) -> i32,
    query_entrypoints: unsafe extern "C" fn(Display, i32, *mut i32, *mut c_int) -> i32,
    get_attributes: unsafe extern "C" fn(Display, i32, i32, *mut ConfigAttrib, c_int) -> i32,
    create_config: unsafe extern "C" fn(Display, i32, i32, *mut ConfigAttrib, c_int, *mut u32) -> i32,
    destroy_config: unsafe extern "C" fn(Display, u32) -> i32,
    create_surfaces: unsafe extern "C" fn(Display, u32, u32, u32, *mut u32, u32, *mut c_void, u32) -> i32,
    destroy_surfaces: unsafe extern "C" fn(Display, *mut u32, c_int) -> i32,
    create_context: unsafe extern "C" fn(Display, u32, c_int, c_int, c_int, *mut u32, c_int, *mut u32) -> i32,
    destroy_context: unsafe extern "C" fn(Display, u32) -> i32,
    create_buffer: unsafe extern "C" fn(Display, u32, u32, u32, u32, *mut c_void, *mut u32) -> i32,
    destroy_buffer: unsafe extern "C" fn(Display, u32) -> i32,
    begin_picture: unsafe extern "C" fn(Display, u32, u32) -> i32,
    render_picture: unsafe extern "C" fn(Display, u32, *mut u32, c_int) -> i32,
    end_picture: unsafe extern "C" fn(Display, u32) -> i32,
    sync_surface: unsafe extern "C" fn(Display, u32) -> i32,
    map_buffer: unsafe extern "C" fn(Display, u32, *mut *mut c_void) -> i32,
    unmap_buffer: unsafe extern "C" fn(Display, u32) -> i32,
    create_image: unsafe extern "C" fn(Display, *mut ImageFormat, c_int, c_int, *mut Image) -> i32,
    destroy_image: unsafe extern "C" fn(Display, u32) -> i32,
    put_image: unsafe extern "C" fn(Display, u32, u32, c_int, c_int, u32, u32, c_int, c_int, u32, u32) -> i32,
    get_image: unsafe extern "C" fn(Display, u32, c_int, c_int, u32, u32, u32) -> i32,
    export_surface: unsafe extern "C" fn(Display, u32, u32, u32, *mut c_void) -> i32,
}

/// # Safety
/// `T` must be the C type of symbol `name`, and the library must outlive the copy.
unsafe fn sym<T: Copy>(lib: &libloading::Library, name: &str) -> Result<T> {
    // SAFETY: the caller promises the type.
    unsafe { lib.get::<T>(name.as_bytes()) }.map(|s| *s).map_err(|_| unsupported(name))
}

fn load() -> Result<Api> {
    let va = unsafe { libloading::Library::new("libva.so.2") }.map_err(|_| unsupported("no libva.so.2"))?;
    let drm = unsafe { libloading::Library::new("libva-drm.so.2") }.map_err(|_| unsupported("no libva-drm.so.2"))?;
    // SAFETY: each symbol is declared with the signature of the C header of the same name; the
    // libraries outlive the table (kept in the struct).
    unsafe {
        Ok(Api {
            get_display_drm: sym(&drm, "vaGetDisplayDRM")?,
            initialize: sym(&va, "vaInitialize")?,
            terminate: sym(&va, "vaTerminate")?,
            vendor: sym(&va, "vaQueryVendorString")?,
            query_profiles: sym(&va, "vaQueryConfigProfiles")?,
            query_entrypoints: sym(&va, "vaQueryConfigEntrypoints")?,
            get_attributes: sym(&va, "vaGetConfigAttributes")?,
            create_config: sym(&va, "vaCreateConfig")?,
            destroy_config: sym(&va, "vaDestroyConfig")?,
            create_surfaces: sym(&va, "vaCreateSurfaces")?,
            destroy_surfaces: sym(&va, "vaDestroySurfaces")?,
            create_context: sym(&va, "vaCreateContext")?,
            destroy_context: sym(&va, "vaDestroyContext")?,
            create_buffer: sym(&va, "vaCreateBuffer")?,
            destroy_buffer: sym(&va, "vaDestroyBuffer")?,
            begin_picture: sym(&va, "vaBeginPicture")?,
            render_picture: sym(&va, "vaRenderPicture")?,
            end_picture: sym(&va, "vaEndPicture")?,
            sync_surface: sym(&va, "vaSyncSurface")?,
            map_buffer: sym(&va, "vaMapBuffer")?,
            unmap_buffer: sym(&va, "vaUnmapBuffer")?,
            create_image: sym(&va, "vaCreateImage")?,
            destroy_image: sym(&va, "vaDestroyImage")?,
            put_image: sym(&va, "vaPutImage")?,
            get_image: sym(&va, "vaGetImage")?,
            export_surface: sym(&va, "vaExportSurfaceHandle")?,
            _va: va,
            _drm: drm,
        })
    }
}

fn unsupported(why: &str) -> Error {
    Error::Unsupported(format!("VA-API: {why}"))
}

fn check(status: i32, what: &'static str) -> Result<()> {
    if status == SUCCESS { Ok(()) } else { Err(Error::platform(what, format!("VA-API returned {status}"))) }
}

pub struct VaApi {
    api: Api,
    display: Display,
    _node: File,
    vendor: String,
    config: u32,
    context: u32,
    /// Created on the first DMA-BUF conversion.
    vpp_config: u32,
    vpp_context: u32,
    surfaces: [u32; 2],
    coded: u32,
    w: u32,
    h: u32,
    fps: u32,
    /// Frames since the last IDR.
    frame: u32,
    /// idr_pic_id of the next IDR; consecutive IDRs must differ.
    idr: u16,
    /// Surface holding the previous frame, the only reference (screen content, no B-frames).
    reference: Option<u32>,
    /// The driver takes a region of interest in constant-QP mode (VAConfigAttribEncROI).
    roi: bool,
    camera: Option<Rect>,
    /// The lowest QP asked for so far: the scheduler's base. The camera gets its delta only
    /// above it. shortcut: learned, not told; a recording that starts already raised keeps no
    /// camera quality until the scheduler first reaches base; pass the base in FrameHint to fix.
    base_qp: u8,
}

impl VaApi {
    /// Tries each render node in turn: on a machine with two GPUs the first node may have no
    /// H.264 encoder (a decode-only or display-only driver) while the second does.
    pub fn new(w: u32, h: u32, fps: u32) -> Result<Self> {
        let mut first = None;
        for n in 128..136 {
            let Ok(node) = File::options().read(true).write(true).open(format!("/dev/dri/renderD{n}")) else {
                continue;
            };
            match Self::open(node, w, h, fps) {
                Ok(this) => return Ok(this),
                Err(e) => {
                    first.get_or_insert(match e {
                        Error::Unsupported(_) => e,
                        e => unsupported(&e.to_string()),
                    });
                }
            }
        }
        Err(first.unwrap_or_else(|| unsupported("no DRM render node")))
    }

    fn open(node: File, w: u32, h: u32, fps: u32) -> Result<Self> {
        let mut this = Self::connect(node)?;
        (this.w, this.h, this.fps) = (w, h, fps.max(1));
        this.setup().and_then(|()| this.probe())?;
        Ok(this)
    }

    /// The display on a render node, nothing created yet.
    fn connect(node: File) -> Result<Self> {
        let api = load()?;
        // SAFETY: the descriptor stays open as long as the display, which this struct owns.
        let display = unsafe { (api.get_display_drm)(node.as_raw_fd()) };
        if display.is_null() {
            return Err(unsupported("libva refused the render node"));
        }
        let (mut major, mut minor) = (0, 0);
        if unsafe { (api.initialize)(display, &mut major, &mut minor) } != SUCCESS {
            unsafe { (api.terminate)(display) };
            return Err(unsupported("no VA driver for the render node"));
        }
        Ok(Self {
            api,
            display,
            _node: node,
            vendor: String::new(),
            config: INVALID_ID,
            context: INVALID_ID,
            vpp_config: INVALID_ID,
            vpp_context: INVALID_ID,
            surfaces: [INVALID_ID; 2],
            coded: INVALID_ID,
            w: 0,
            h: 0,
            fps: 1,
            frame: 0,
            idr: 0,
            reference: None,
            roi: false,
            camera: None,
            base_qp: u8::MAX,
        })
    }

    /// The DRM modifiers a Wayland compositor may allocate screen buffers with, empty when this
    /// machine cannot convert them on the GPU. Tries each render node like `new`.
    pub fn dmabuf_modifiers() -> Vec<u64> {
        for n in 128..136 {
            let Ok(node) = File::options().read(true).write(true).open(format!("/dev/dri/renderD{n}")) else {
                continue;
            };
            if let Ok(found) = Self::connect(node).and_then(|this| this.native_modifier()) {
                return found;
            }
        }
        Vec::new()
    }

    /// Needs video processing; the modifier a driver-made RGB32 surface exports with is the one it
    /// is sure to import again, linear is the one compositors always have.
    fn native_modifier(&self) -> Result<Vec<u64>> {
        let (api, dpy) = (&self.api, self.display);
        let mut entries = [0i32; 16];
        let mut count = 0;
        check(
            unsafe { (api.query_entrypoints)(dpy, PROFILE_NONE, entries.as_mut_ptr(), &mut count) },
            "Querying VA entry points",
        )?;
        if !entries[..count.clamp(0, 16) as usize].contains(&ENTRYPOINT_VIDEO_PROC) {
            return Err(unsupported("no video processing"));
        }
        let mut surface = INVALID_ID;
        check(
            unsafe { (api.create_surfaces)(dpy, RT_FORMAT_RGB32, 64, 64, &mut surface, 1, std::ptr::null_mut(), 0) },
            "Creating a VA surface",
        )?;
        let mut desc = PrimeDescriptor::default();
        let exported = unsafe {
            (api.export_surface)(
                dpy,
                surface,
                MEM_TYPE_DRM_PRIME_2,
                EXPORT_READ_ONLY | EXPORT_COMPOSED_LAYERS,
                (&raw mut desc).cast(),
            )
        };
        let native = (exported == SUCCESS && desc.num_objects > 0).then(|| desc.objects[0].modifier);
        for object in desc.objects.iter().take(desc.num_objects.min(4) as usize) {
            // SAFETY: the export gave this process these descriptors.
            drop(unsafe { std::os::fd::OwnedFd::from_raw_fd(object.fd) });
        }
        unsafe { (api.destroy_surfaces)(dpy, &mut surface, 1) };
        Ok(modifier_candidates(native))
    }

    /// Creates the video-processing context on first use, sized like the encoder surfaces.
    fn vpp(&mut self) -> Result<u32> {
        if self.vpp_context != INVALID_ID {
            return Ok(self.vpp_context);
        }
        let (api, dpy) = (&self.api, self.display);
        check(
            unsafe {
                (api.create_config)(
                    dpy,
                    PROFILE_NONE,
                    ENTRYPOINT_VIDEO_PROC,
                    std::ptr::null_mut(),
                    0,
                    &mut self.vpp_config,
                )
            },
            "Creating the VA video-processing config",
        )?;
        let (cw, ch) = coded_size(self.w, self.h);
        check(
            unsafe {
                (api.create_context)(
                    dpy,
                    self.vpp_config,
                    cw as c_int,
                    ch as c_int,
                    0,
                    std::ptr::null_mut(),
                    0,
                    &mut self.vpp_context,
                )
            },
            "Creating the VA video-processing context",
        )?;
        Ok(self.vpp_context)
    }

    /// Imports the DMA-BUF as an RGB surface; the driver duplicates the descriptor.
    fn import(&self, f: &DmaFrame) -> Result<u32> {
        let mut desc = PrimeDescriptor { fourcc: f.va_fourcc, width: f.size.0, height: f.size.1, ..Default::default() };
        desc.num_objects = 1;
        desc.objects[0] = PrimeObject { fd: f.fd.as_raw_fd(), size: f.bytes, modifier: f.modifier };
        desc.num_layers = 1;
        desc.layers[0] = PrimeLayer {
            drm_format: f.drm_format,
            planes: 1,
            offset: [f.offset, 0, 0, 0],
            pitch: [f.stride, 0, 0, 0],
            ..Default::default()
        };
        let mut attribs = [
            SurfaceAttrib {
                kind: ATTRIB_MEMORY_TYPE,
                flags: SURFACE_ATTRIB_SETTABLE,
                value_kind: GENERIC_INTEGER,
                value: u64::from(MEM_TYPE_DRM_PRIME_2),
            },
            SurfaceAttrib {
                kind: ATTRIB_EXTERNAL_BUFFER,
                flags: SURFACE_ATTRIB_SETTABLE,
                value_kind: GENERIC_POINTER,
                value: (&raw mut desc) as usize as u64,
            },
        ];
        let mut id = INVALID_ID;
        check(
            unsafe {
                (self.api.create_surfaces)(
                    self.display,
                    RT_FORMAT_RGB32,
                    f.size.0,
                    f.size.1,
                    &mut id,
                    1,
                    attribs.as_mut_ptr().cast(),
                    2,
                )
            },
            "Importing a screen buffer",
        )?;
        Ok(id)
    }

    /// Converts a screen DMA-BUF to NV12 (BT.709, limited range, like the SPS says) on the GPU,
    /// scaled into the letterboxed output like `Canvas`, into the surface the next frame encodes.
    /// Returns once the GPU has finished reading the buffer. Nothing changes on a failure.
    pub(super) fn convert_dmabuf(&mut self, frame: &DmaFrame, hint: FrameHint) -> Result<Converted> {
        let context = self.vpp()?;
        let next = self.next_surface(hint);
        let area = frame.area;
        let fit = fit_rect((area.w, area.h), (self.w, self.h));
        let (source, target) = (region(area.x, area.y, area.w, area.h)?, region(fit.0, fit.1, fit.2, fit.3)?);
        let input = self.import(frame)?;
        let (api, dpy) = (&self.api, self.display);
        let done = (|| {
            // SAFETY: zero is null / none for every field; the regions outlive vaCreateBuffer.
            let mut param: PipelineParam = unsafe { std::mem::zeroed() };
            param.surface = input;
            param.surface_region = &source;
            param.output_region = &target;
            param.output_background_color = BLACK;
            param.output_color_standard = COLOR_STANDARD_BT709;
            param.filter_flags = FILTER_SCALING_HQ;
            param.input_color.range = RANGE_FULL;
            param.output_color.range = RANGE_REDUCED;
            let mut buffer = INVALID_ID;
            check(
                unsafe {
                    (api.create_buffer)(
                        dpy,
                        context,
                        BUF_PIPELINE,
                        size_of::<PipelineParam>() as u32,
                        1,
                        (&raw mut param).cast(),
                        &mut buffer,
                    )
                },
                "Creating a VA conversion buffer",
            )?;
            let rendered = (|| {
                check(unsafe { (api.begin_picture)(dpy, context, next.surface) }, "Starting a VA conversion")?;
                check(
                    unsafe { (api.render_picture)(dpy, context, &mut buffer, 1) },
                    "Sending VA conversion parameters",
                )?;
                check(unsafe { (api.end_picture)(dpy, context) }, "Converting a screen buffer")?;
                check(unsafe { (api.sync_surface)(dpy, next.surface) }, "Waiting for the VA conversion")
            })();
            let _ = unsafe { (api.destroy_buffer)(dpy, buffer) };
            rendered
        })();
        // shortcut: the buffer is imported again for every picture, no cache per PipeWire buffer;
        // cache them when a profile shows the import cost.
        let mut input = input;
        let _ = unsafe { (api.destroy_surfaces)(dpy, &mut input, 1) };
        done.map(|()| next)
    }

    /// The surface the next frame goes into and whether it is an IDR. The two surfaces alternate
    /// within a GOP; an IDR references nothing, so it may take either.
    fn next_surface(&self, hint: FrameHint) -> Converted {
        let key = hint.key || self.reference.is_none();
        Converted { surface: self.surfaces[(if key { 0 } else { self.frame % 2 }) as usize], key }
    }

    fn setup(&mut self) -> Result<()> {
        let (api, dpy) = (&self.api, self.display);
        let mut profiles = [0i32; 64];
        let mut count = 0;
        check(unsafe { (api.query_profiles)(dpy, profiles.as_mut_ptr(), &mut count) }, "Querying VA profiles")?;
        if !profiles[..count.max(0) as usize].contains(&PROFILE_H264_HIGH) {
            return Err(unsupported("no H.264 High profile"));
        }
        let mut entries = [0i32; 16];
        check(
            unsafe { (api.query_entrypoints)(dpy, PROFILE_H264_HIGH, entries.as_mut_ptr(), &mut count) },
            "Querying VA entry points",
        )?;
        let entry = pick_entrypoint(&entries[..count.clamp(0, 16) as usize], |entry| {
            let mut attribs = [
                ConfigAttrib { kind: ATTRIB_RT_FORMAT, value: 0 },
                ConfigAttrib { kind: ATTRIB_RATE_CONTROL, value: 0 },
            ];
            let status = unsafe { (api.get_attributes)(dpy, PROFILE_H264_HIGH, entry, attribs.as_mut_ptr(), 2) };
            status == SUCCESS && attribs[0].value & RT_FORMAT_YUV420 != 0 && attribs[1].value & RC_CQP != 0
        })
        .ok_or_else(|| unsupported("no H.264 encoder with YUV420 surfaces and constant-QP rate control"))?;
        // Optional: the number of regions is in the low byte, 0 when unsupported. A failed query is "no".
        let mut roi = [ConfigAttrib { kind: ATTRIB_ENC_ROI, value: 0 }];
        let status = unsafe { (api.get_attributes)(dpy, PROFILE_H264_HIGH, entry, roi.as_mut_ptr(), 1) };
        self.roi = status == SUCCESS && roi[0].value & 0xff > 0;
        let vendor = unsafe { (api.vendor)(dpy) };
        if !vendor.is_null() {
            self.vendor = unsafe { CStr::from_ptr(vendor) }.to_string_lossy().into_owned();
        }
        let mut attribs = [
            ConfigAttrib { kind: ATTRIB_RT_FORMAT, value: RT_FORMAT_YUV420 },
            ConfigAttrib { kind: ATTRIB_RATE_CONTROL, value: RC_CQP },
        ];
        check(
            unsafe { (api.create_config)(dpy, PROFILE_H264_HIGH, entry, attribs.as_mut_ptr(), 2, &mut self.config) },
            "Creating the VA config",
        )?;
        let (cw, ch) = coded_size(self.w, self.h);
        check(
            unsafe {
                (api.create_surfaces)(
                    dpy,
                    RT_FORMAT_YUV420,
                    cw,
                    ch,
                    self.surfaces.as_mut_ptr(),
                    2,
                    std::ptr::null_mut(),
                    0,
                )
            },
            "Creating VA surfaces",
        )?;
        check(
            unsafe {
                (api.create_context)(
                    dpy,
                    self.config,
                    cw as c_int,
                    ch as c_int,
                    0,
                    self.surfaces.as_mut_ptr(),
                    2,
                    &mut self.context,
                )
            },
            "Creating the VA context",
        )?;
        // One coded buffer, reused: screen content at low QP can exceed the source size.
        let bytes = ((cw as usize * ch as usize * 2).max(1 << 21)) as u32;
        check(
            unsafe {
                (api.create_buffer)(dpy, self.context, BUF_CODED, bytes, 1, std::ptr::null_mut(), &mut self.coded)
            },
            "Creating the VA coded buffer",
        )?;
        Ok(())
    }

    /// A driver that opens but emits no SPS/PPS/IDR key frame falls back instead.
    fn probe(&mut self) -> Result<()> {
        let ok = super::blank_key_frame_is_valid(self, self.w, self.h);
        (self.frame, self.idr, self.reference, self.base_qp) = (0, 0, None, u8::MAX);
        if ok? { Ok(()) } else { Err(unsupported("driver output has no SPS/PPS/IDR key frame")) }
    }

    /// Creates the parameter buffers of one picture; on a failure the ones already made are destroyed.
    fn buffers<const N: usize>(&self, parts: [(u32, *mut c_void, u32); N]) -> Result<[u32; N]> {
        let destroy = |id| {
            let _ = unsafe { (self.api.destroy_buffer)(self.display, id) };
        };
        create_all(|i| self.buffer(parts[i].0, parts[i].1, parts[i].2), destroy)
    }

    fn buffer(&self, kind: u32, data: *mut c_void, size: u32) -> Result<u32> {
        let mut id = INVALID_ID;
        check(
            unsafe { (self.api.create_buffer)(self.display, self.context, kind, size, 1, data, &mut id) },
            "Creating a VA buffer",
        )?;
        Ok(id)
    }

    /// Blends `layers` into a picture `convert_dmabuf` wrote. Only the part each layer covers goes through memory.
    pub(super) fn blend(&self, picture: Converted, layers: &[Layer]) -> Result<()> {
        for layer in layers {
            if let Some(at) = soft::patch(layer, self.w, self.h) {
                self.blend_part(picture.surface, at, layer)?;
            }
        }
        Ok(())
    }

    fn blend_part(&self, surface: u32, at: Rect, layer: &Layer) -> Result<()> {
        let (api, dpy) = (&self.api, self.display);
        let (w, h) = (at.w as usize, at.h as usize);
        let mut format = ImageFormat { fourcc: FOURCC_NV12, ..ImageFormat::default() };
        // SAFETY: `image` is fully written by vaCreateImage; its layout is size-tested.
        let mut image: Image = unsafe { std::mem::zeroed() };
        check(
            unsafe { (api.create_image)(dpy, &mut format, at.w as c_int, at.h as c_int, &mut image) },
            "Creating a VA image",
        )?;
        let done = (|| {
            check(
                unsafe { (api.get_image)(dpy, surface, at.x, at.y, at.w, at.h, image.image_id) },
                "Reading the picture under an overlay",
            )?;
            let mut ptr: *mut c_void = std::ptr::null_mut();
            check(unsafe { (api.map_buffer)(dpy, image.buf, &mut ptr) }, "Mapping a VA image")?;
            let blended = (|| {
                // SAFETY: the mapped image holds data_size bytes until it is unmapped below.
                let mem = unsafe { std::slice::from_raw_parts_mut(ptr.cast::<u8>(), image.data_size as usize) };
                let mut part = Nv12::new(at.w, at.h);
                // (plane, rows, start in `part`)
                let planes = [(0, h, 0), (1, h / 2, w * h)];
                for (plane, rows, _) in planes {
                    let (offset, pitch) = (image.offsets[plane] as usize, image.pitches[plane] as usize);
                    if pitch < w || offset + pitch * rows > mem.len() {
                        return Err(Error::platform("Blending an overlay", "VA image plane too small"));
                    }
                }
                let rows = || {
                    planes.into_iter().flat_map(|(plane, rows, start)| {
                        let (offset, pitch) = (image.offsets[plane] as usize, image.pitches[plane] as usize);
                        (0..rows).map(move |r| (offset + r * pitch, start + r * w))
                    })
                };
                for (m, p) in rows() {
                    part.data[p..p + w].copy_from_slice(&mem[m..m + w]);
                }
                soft::blend_part(&mut part, at, layer);
                for (m, p) in rows() {
                    mem[m..m + w].copy_from_slice(&part.data[p..p + w]);
                }
                Ok(())
            })();
            check(unsafe { (api.unmap_buffer)(dpy, image.buf) }, "Unmapping a VA image")?;
            blended?;
            check(
                unsafe { (api.put_image)(dpy, surface, image.image_id, 0, 0, at.w, at.h, at.x, at.y, at.w, at.h) },
                "Writing an overlay into the picture",
            )
        })();
        check(unsafe { (api.destroy_image)(dpy, image.image_id) }, "Destroying a VA image")?;
        done
    }

    fn upload(&self, surface: u32, frame: &Nv12) -> Result<()> {
        let (api, dpy) = (&self.api, self.display);
        let (w, h) = (self.w as usize, self.h as usize);
        let (cw, ch) = coded_size(self.w, self.h);
        let mut format = ImageFormat { fourcc: FOURCC_NV12, ..ImageFormat::default() };
        // SAFETY: `image` is fully written by vaCreateImage; its layout is size-tested.
        let mut image: Image = unsafe { std::mem::zeroed() };
        check(
            unsafe { (api.create_image)(dpy, &mut format, cw as c_int, ch as c_int, &mut image) },
            "Creating a VA image",
        )?;
        let done = (|| {
            let mut ptr: *mut c_void = std::ptr::null_mut();
            check(unsafe { (api.map_buffer)(dpy, image.buf, &mut ptr) }, "Mapping a VA image")?;
            let copied = (|| {
                // SAFETY: the mapped image holds data_size bytes until it is unmapped below.
                let mem = unsafe { std::slice::from_raw_parts_mut(ptr.cast::<u8>(), image.data_size as usize) };
                let (luma, chroma) = frame.data.split_at(w * h);
                let planes = [(luma, 0, ch as usize, 1), (chroma, 1, ch as usize / 2, 2)];
                for (src, plane, rows, unit) in planes {
                    let (offset, pitch) = (image.offsets[plane] as usize, image.pitches[plane] as usize);
                    if pitch < cw as usize || offset + pitch * rows > mem.len() {
                        return Err(Error::platform("Uploading a picture", "VA image plane too small"));
                    }
                    copy_plane(&mut mem[offset..offset + pitch * rows], pitch, src, w, cw as usize, unit);
                }
                Ok(())
            })();
            check(unsafe { (api.unmap_buffer)(dpy, image.buf) }, "Unmapping a VA image")?;
            copied?;
            check(
                unsafe { (api.put_image)(dpy, surface, image.image_id, 0, 0, cw, ch, 0, 0, cw, ch) },
                "Uploading a picture",
            )
        })();
        check(unsafe { (api.destroy_image)(dpy, image.image_id) }, "Destroying a VA image")?;
        done
    }

    fn collect(&self, pts: i64, key: bool, sink: PacketSink) -> Result<()> {
        let (api, dpy) = (&self.api, self.display);
        let mut ptr: *mut c_void = std::ptr::null_mut();
        check(unsafe { (api.map_buffer)(dpy, self.coded, &mut ptr) }, "Reading the encoded picture")?;
        // SAFETY: the driver owns the segment list until unmap; each segment's `size` bytes at
        // `buf` (starting `bit_offset` bits in) are the coded data.
        let mut data = Vec::new();
        let mut segment = ptr as *const CodedSegment;
        while !segment.is_null() {
            let seg = unsafe { &*segment };
            let bytes = unsafe {
                std::slice::from_raw_parts((seg.buf as *const u8).add((seg.bit_offset / 8) as usize), seg.size as usize)
            };
            data.extend_from_slice(bytes);
            segment = seg.next;
        }
        check(unsafe { (api.unmap_buffer)(dpy, self.coded) }, "Unmapping the encoded picture")?;
        if !data.is_empty() {
            sink(VideoPacket { pts, key, data })?;
        }
        Ok(())
    }
}

/// A picture converted into an encoder surface, ready for `encode_converted`.
#[derive(Clone, Copy)]
pub(super) struct Converted {
    surface: u32,
    key: bool,
}

/// A VA rectangle; a screen larger than 32767 pixels is refused, the CPU path takes it.
fn region(x: i32, y: i32, w: u32, h: u32) -> Result<Region> {
    let bad = || unsupported("screen region too large for video processing");
    Ok(Region {
        x: i16::try_from(x).map_err(|_| bad())?,
        y: i16::try_from(y).map_err(|_| bad())?,
        w: u16::try_from(w).map_err(|_| bad())?,
        h: u16::try_from(h).map_err(|_| bad())?,
    })
}

/// Where a `src` picture lands in an `out` canvas, as x, y, w, h: the same fit as `Canvas` (aspect
/// kept, even sizes and offsets for the chroma grid), so both paths frame the screen alike.
fn fit_rect(src: (u32, u32), out: (u32, u32)) -> (i32, i32, u32, u32) {
    let ((w, h), (ow, oh)) = ((src.0 as u64, src.1 as u64), (out.0 as u64, out.1 as u64));
    let even = |v: u64| (v + 1) & !1;
    let (fw, fh) = if w * oh >= h * ow { (ow, even(h * ow / w).min(oh)) } else { (even(w * oh / h).min(ow), oh) };
    ((((ow - fw) / 2) & !1) as i32, (((oh - fh) / 2) & !1) as i32, fw as u32, fh as u32)
}

/// The modifiers to offer a compositor: the driver's own, then linear; none is invalid.
fn modifier_candidates(native: Option<u64>) -> Vec<u64> {
    let mut found: Vec<u64> = native.into_iter().filter(|&m| m != MODIFIER_INVALID).collect();
    if !found.contains(&MODIFIER_LINEAR) {
        found.push(MODIFIER_LINEAR);
    }
    found
}

/// Makes `N` ids with `make(index)`; if one fails, the ids made before it go to `destroy`.
fn create_all<const N: usize>(
    mut make: impl FnMut(usize) -> Result<u32>,
    mut destroy: impl FnMut(u32),
) -> Result<[u32; N]> {
    let mut ids = [INVALID_ID; N];
    for i in 0..N {
        match make(i) {
            Ok(id) => ids[i] = id,
            Err(e) => {
                ids[..i].iter().for_each(|&id| destroy(id));
                return Err(e);
            }
        }
    }
    Ok(ids)
}

/// Prefers the full encoder, then the low-power one, among the entry points `usable` accepts.
fn pick_entrypoint(entries: &[i32], mut usable: impl FnMut(i32) -> bool) -> Option<i32> {
    [ENTRYPOINT_ENC_SLICE, ENTRYPOINT_ENC_SLICE_LP].into_iter().filter(|e| entries.contains(e)).find(|&e| usable(e))
}

/// Copies one plane into a mapped image with rows of `pitch` bytes (`dst` is exactly the plane).
/// The image is the coded size, larger than `src` when the picture is not a whole number of
/// macroblocks; the margin repeats the last pixel (`unit` bytes) and row, so the deblocking
/// filter does not mix noise into the visible edge.
fn copy_plane(dst: &mut [u8], pitch: usize, src: &[u8], src_w: usize, dst_w: usize, unit: usize) {
    let rows = src.len() / src_w;
    for (y, row) in dst.chunks_exact_mut(pitch).enumerate() {
        let src_row = &src[y.min(rows - 1) * src_w..][..src_w];
        row[..src_w].copy_from_slice(src_row);
        for x in (src_w..dst_w).step_by(unit) {
            row[x..x + unit].copy_from_slice(&src_row[src_w - unit..]);
        }
    }
}

/// The coded size: whole macroblocks. The SPS crops it back to the requested size.
fn coded_size(w: u32, h: u32) -> (u32, u32) {
    (w.next_multiple_of(16), h.next_multiple_of(16))
}

/// Everything the parameter buffers of one frame depend on.
#[derive(Clone, Copy)]
struct Plan {
    w: u32,
    h: u32,
    fps: u32,
    /// Frames since the last IDR (0 for the IDR itself).
    n: u32,
    idr_id: u16,
    key: bool,
    qp: u8,
    surface: u32,
    reference: Option<u32>,
    coded: u32,
}

/// Sequence, picture and slice parameters for progressive High-profile CQP encoding. Pure, so the
/// numbering and size rules are tested without a driver.
fn params(p: Plan) -> (SequenceParam, PictureParam, SliceParam) {
    let (w, h, key) = (p.w, p.h, p.key);
    // An IDR restarts frame numbering and picture order and references nothing (H.264 8.2.1).
    let (n, reference) = if key { (0, None) } else { (p.n, p.reference) };
    let (cw, ch) = coded_size(w, h);
    // frame_idx is the frame_num of a short-term picture, so it wraps like frame_num does.
    let current = PictureH264 {
        picture_id: p.surface,
        frame_idx: n % 16,
        flags: PIC_SHORT_TERM_REF,
        top_order: (n * 2) as i32,
        bottom_order: (n * 2) as i32,
        ..PictureH264::default()
    };
    let reference = reference.map(|id| PictureH264 {
        picture_id: id,
        frame_idx: n.saturating_sub(1) % 16,
        flags: PIC_SHORT_TERM_REF,
        top_order: (n.saturating_sub(1) * 2) as i32,
        bottom_order: (n.saturating_sub(1) * 2) as i32,
        ..PictureH264::default()
    });
    // SAFETY: every parameter struct is zero-initialised, then the fields the header documents
    // for progressive High-profile CQP encoding; sizes are pinned by the test below.
    let (sequence, mut picture, mut slice) = unsafe {
        let mut sequence: SequenceParam = std::mem::zeroed();
        let mut picture: PictureParam = std::mem::zeroed();
        let mut slice: SliceParam = std::mem::zeroed();
        sequence.level_idc = if w * h * p.fps > 1920 * 1088 * 30 { 51 } else { 41 };
        sequence.intra_period = p.fps * 60;
        sequence.intra_idr_period = p.fps * 60;
        sequence.ip_period = 1;
        sequence.max_num_ref_frames = 1;
        sequence.width_mbs = (cw / 16) as u16;
        sequence.height_mbs = (ch / 16) as u16;
        if (cw, ch) != (w, h) {
            // Crop units are 2 pixels for 4:2:0 frame coding; right and bottom only.
            sequence.cropping_flag = 1;
            sequence.crop[1] = (cw - w) / 2;
            sequence.crop[3] = (ch - h) / 2;
        }
        // chroma 4:2:0 (bits 0-1), frame-only (bit 2), direct 8x8 (bit 5); the log2 fields
        // stay 0, so frame numbers and picture order counts wrap at 16.
        sequence.seq_fields = 1 | (1 << 2) | (1 << 5);
        sequence.time_scale = p.fps * 2;
        sequence.num_units_in_tick = 1;
        sequence.vui_flag = 1;
        sequence.vui_fields = 1 << 1; // timing info only
        picture.current = current;
        picture.coded_buf = p.coded;
        picture.frame_num = (n % 16) as u16;
        // Constant PPS; per-frame quality goes in the slice header (FFmpeg does the same).
        picture.pic_init_qp = INIT_QP;
        // IDR (bit 0), reference (bits 1-2), CABAC (bit 3), 8x8 transform (bit 8),
        // deblocking control present (bit 9).
        picture.pic_fields = (key as u32) | (1 << 1) | (1 << 3) | (1 << 8) | (1 << 9);
        slice.num_macroblocks = (cw / 16) * (ch / 16);
        slice.slice_type = if key { 2 } else { 0 };
        slice.idr_pic_id = p.idr_id;
        slice.poc_lsb = ((n % 8) * 2) as u16;
        slice.slice_qp_delta = (p.qp as i32 - INIT_QP as i32) as i8;
        (sequence, picture, slice)
    };
    // Zeroed picture ids would name a real surface: mark every unused slot invalid.
    picture.references = [PictureH264::default(); 16];
    slice.list0 = [PictureH264::default(); 32];
    slice.list1 = [PictureH264::default(); 32];
    if let Some(r) = reference {
        picture.references[0] = r;
        slice.list0[0] = r;
    }
    (sequence, picture, slice)
}

impl Nv12Encoder for VaApi {
    fn encode(&mut self, frame: &Nv12, pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        if (frame.w, frame.h) != (self.w, self.h) || frame.data.len() != (self.w * self.h * 3 / 2) as usize {
            return Err(Error::platform("Encoding a picture", "the picture size changed"));
        }
        let next = self.next_surface(hint);
        self.upload(next.surface, frame)?;
        self.encode_converted(next, pts, hint, sink)
    }

    fn scene(&mut self, _change: Option<Change>, camera: Option<Rect>) {
        self.camera = camera;
    }

    /// One frame at a time is encoded, so nothing remains to flush; resources go in `Drop`.
    fn finish(&mut self, _sink: PacketSink) -> Result<()> {
        Ok(())
    }

    fn name(&self) -> String {
        if self.vendor.is_empty() { "VA-API H.264".into() } else { format!("VA-API H.264 ({})", self.vendor) }
    }
}

impl VaApi {
    /// Encodes the picture already in `Converted::surface`.
    pub(super) fn encode_converted(
        &mut self,
        next: Converted,
        pts: i64,
        hint: FrameHint,
        sink: PacketSink,
    ) -> Result<()> {
        let (api, dpy) = (&self.api, self.display);
        let Converted { surface, key } = next;
        self.base_qp = self.base_qp.min(hint.qp);
        let rect = self.camera.filter(|_| self.roi && hint.qp > self.base_qp).and_then(|c| roi_rect(c, self.w, self.h));
        let (mut sequence, mut picture, mut slice) = params(Plan {
            w: self.w,
            h: self.h,
            fps: self.fps,
            n: self.frame,
            idr_id: self.idr,
            key,
            qp: hint.qp,
            surface,
            reference: self.reference,
            coded: self.coded,
        });
        // CQP takes the QP from the slice header alone; like FFmpeg, send no rate-control buffer,
        // whose changing initial QP could make a driver reset and emit new headers.
        let mut region = rect.unwrap_or_default();
        // The array and the buffer holding its address stay alive until after end_picture.
        let mut misc = MiscRoi {
            kind: MISC_ROI,
            num_roi: 1,
            max_delta_qp: 0,
            min_delta_qp: 0,
            pad: [0; 2],
            roi: &raw mut region,
            flags: 1,
            reserved: [0; 5],
        };
        let mut buffers = [INVALID_ID; 4];
        buffers[..3].copy_from_slice(&self.buffers([
            (BUF_SEQUENCE, (&raw mut sequence).cast(), size_of::<SequenceParam>() as u32),
            (BUF_PICTURE, (&raw mut picture).cast(), size_of::<PictureParam>() as u32),
            (BUF_SLICE, (&raw mut slice).cast(), size_of::<SliceParam>() as u32),
        ])?);
        let mut count = 3;
        if rect.is_some() {
            match self.buffer(BUF_MISC, (&raw mut misc).cast(), size_of::<MiscRoi>() as u32) {
                Ok(id) => (buffers[3], count) = (id, 4),
                // The picture is still encodable without it: stop asking and say so once.
                Err(e) => {
                    eprintln!("the camera keeps no extra quality: {e}");
                    self.roi = false;
                }
            }
        }
        let rendered = (|| {
            check(unsafe { (api.begin_picture)(dpy, self.context, surface) }, "Starting a VA picture")?;
            check(
                unsafe { (api.render_picture)(dpy, self.context, buffers.as_mut_ptr(), count) },
                "Sending VA parameters",
            )?;
            check(unsafe { (api.end_picture)(dpy, self.context) }, "Encoding a VA picture")?;
            check(unsafe { (api.sync_surface)(dpy, surface) }, "Waiting for the VA encoder")
        })();
        for &id in &buffers[..count as usize] {
            let _ = unsafe { (api.destroy_buffer)(dpy, id) };
        }
        rendered?;
        self.collect(pts, key, sink)?;
        self.reference = Some(surface);
        if key {
            (self.frame, self.idr) = (1, self.idr.wrapping_add(1));
        } else {
            self.frame += 1;
        }
        Ok(())
    }
}

impl Drop for VaApi {
    fn drop(&mut self) {
        let (api, dpy) = (&self.api, self.display);
        // SAFETY: ids are those this struct created; INVALID_ID marks the ones never created.
        unsafe {
            if self.coded != INVALID_ID {
                (api.destroy_buffer)(dpy, self.coded);
            }
            if self.vpp_context != INVALID_ID {
                (api.destroy_context)(dpy, self.vpp_context);
            }
            if self.vpp_config != INVALID_ID {
                (api.destroy_config)(dpy, self.vpp_config);
            }
            if self.context != INVALID_ID {
                (api.destroy_context)(dpy, self.context);
            }
            if self.surfaces[0] != INVALID_ID {
                (api.destroy_surfaces)(dpy, self.surfaces.as_mut_ptr(), 2);
            }
            if self.config != INVALID_ID {
                (api.destroy_config)(dpy, self.config);
            }
            (api.terminate)(dpy);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{super::nal_types, *};

    #[test]
    fn a_failed_buffer_destroys_the_ones_made_before_it() {
        let mut destroyed = Vec::new();
        let made = create_all::<4>(
            |i| if i == 2 { Err(unsupported("no buffer")) } else { Ok(i as u32 + 10) },
            |id| destroyed.push(id),
        );
        assert!(made.is_err());
        assert_eq!(destroyed, [10, 11]);
        assert_eq!(create_all::<2>(|i| Ok(i as u32), |_| panic!("nothing to destroy")).unwrap(), [0, 1]);
    }

    #[test]
    fn the_roi_is_the_camera_clipped_to_the_picture() {
        let r = roi_rect(Rect { x: 1700, y: 900, w: 384, h: 208 }, 1920, 1080).unwrap();
        assert_eq!((r.x, r.y, r.w, r.h, r.value), (1700, 900, 220, 180, CAMERA_DELTA));
        assert!(roi_rect(Rect { x: 2000, y: 0, w: 10, h: 10 }, 1920, 1080).is_none());
    }

    #[test]
    fn struct_layouts_match_the_c_headers() {
        // sizeof() from va/va.h and va/va_enc_h264.h (VA-API 1.20), see docs/research/linux-vaapi.md.
        assert_eq!(size_of::<SequenceParam>(), 1132);
        assert_eq!(size_of::<PictureParam>(), 648);
        assert_eq!(size_of::<SliceParam>(), 3140);
        assert_eq!(size_of::<PictureH264>(), 36);
        assert_eq!(size_of::<CodedSegment>(), 48);
        assert_eq!(size_of::<Image>(), 120);
        assert_eq!(size_of::<ImageFormat>(), 48);
        assert_eq!(size_of::<ConfigAttrib>(), 8);
        // va/va_vpp.h and va/va_drmcommon.h, measured with gcc on VA-API 1.20 headers.
        assert_eq!(size_of::<SurfaceAttrib>(), 24);
        assert_eq!(size_of::<PrimeDescriptor>(), 312);
        assert_eq!(size_of::<Region>(), 8);
        assert_eq!(size_of::<ColorProperties>(), 8);
        assert_eq!(size_of::<PipelineParam>(), 224);
        assert_eq!(std::mem::offset_of!(SurfaceAttrib, value), 16);
        assert_eq!(std::mem::offset_of!(PrimeDescriptor, objects), 16);
        assert_eq!(std::mem::offset_of!(PrimeDescriptor, layers), 84);
        assert_eq!(std::mem::offset_of!(PipelineParam, output_region), 24);
        assert_eq!(std::mem::offset_of!(PipelineParam, filters), 48);
        assert_eq!(std::mem::offset_of!(PipelineParam, blend_state), 96);
        assert_eq!(std::mem::offset_of!(PipelineParam, input_color), 132);
        assert_eq!(std::mem::offset_of!(PipelineParam, output_hdr_metadata), 152);
    }

    #[test]
    fn the_converted_picture_is_fitted_like_the_cpu_canvas() {
        // Same numbers as Canvas::reset gives for these sources.
        assert_eq!(fit_rect((1920, 1080), (1280, 720)), (0, 0, 1280, 720));
        assert_eq!(fit_rect((1920, 1200), (1280, 720)), (64, 0, 1152, 720));
        assert_eq!(fit_rect((1000, 1000), (1280, 720)), (280, 0, 720, 720));
        assert_eq!(fit_rect((1280, 1024), (1920, 1080)), (284, 0, 1350, 1080));
        // A wide source is letterboxed top and bottom, offsets on the chroma grid.
        assert_eq!(fit_rect((2560, 1080), (1280, 720)), (0, 90, 1280, 540));
        assert_eq!(fit_rect((640, 360), (640, 360)), (0, 0, 640, 360));
    }

    #[test]
    fn offered_modifiers_always_include_linear_and_never_invalid() {
        assert_eq!(modifier_candidates(None), [MODIFIER_LINEAR]);
        assert_eq!(modifier_candidates(Some(MODIFIER_LINEAR)), [MODIFIER_LINEAR]);
        assert_eq!(modifier_candidates(Some(MODIFIER_INVALID)), [MODIFIER_LINEAR]);
        let tiled = 0x0100_0000_0000_0001;
        assert_eq!(modifier_candidates(Some(tiled)), [tiled, MODIFIER_LINEAR]);
    }

    #[test]
    fn regions_beyond_16_bits_are_refused() {
        assert_eq!(region(4, 6, 1920, 1080).unwrap(), Region { x: 4, y: 6, w: 1920, h: 1080 });
        assert!(region(0, 0, 70_000, 10).is_err());
        assert!(region(-40_000, 0, 10, 10).is_err());
    }

    #[test]
    fn the_roi_buffers_have_the_va_layout() {
        // VAEncROI is 10 bytes; the misc buffer is the 4-byte type plus the 40-byte
        // VAEncMiscParameterBufferROI, with its pointer 8 bytes into the payload.
        assert_eq!(size_of::<RoiRegion>(), 10);
        assert_eq!(size_of::<MiscRoi>(), 44);
        assert_eq!(std::mem::offset_of!(MiscRoi, roi), 12);
        assert_eq!(std::mem::offset_of!(MiscRoi, flags), 20);
    }

    fn plan(w: u32, h: u32, n: u32, key: bool) -> Plan {
        Plan { w, h, fps: 30, n, idr_id: 3, key, qp: 26, surface: 7, reference: Some(9), coded: 5 }
    }

    #[test]
    fn a_key_frame_restarts_numbering_and_references_nothing() {
        // A forced key frame in the middle of a recording is an IDR: frame_num 0, POC 0, no reference.
        let (_, pic, slice) = params(plan(640, 360, 21, true));
        assert_eq!((pic.frame_num, pic.current.frame_idx, pic.current.top_order), (0, 0, 0));
        assert_eq!(slice.poc_lsb, 0);
        assert_eq!(slice.idr_pic_id, 3);
        assert_eq!(slice.slice_type, 2);
        assert_eq!(pic.references[0].picture_id, INVALID_ID);
        assert_eq!(slice.list0[0].picture_id, INVALID_ID);
        // The next frame is the first P frame after it.
        let (_, pic, slice) = params(plan(640, 360, 1, false));
        assert_eq!((pic.frame_num, slice.poc_lsb, slice.slice_type), (1, 2, 0));
        assert_eq!((pic.references[0].picture_id, pic.references[0].frame_idx), (9, 0));
    }

    #[test]
    fn frame_numbers_wrap_with_the_reference_following() {
        let (_, pic, slice) = params(plan(640, 360, 17, false));
        assert_eq!((pic.frame_num, pic.current.frame_idx, pic.references[0].frame_idx), (1, 1, 0));
        assert_eq!(slice.poc_lsb, 2);
    }

    #[test]
    fn quality_changes_only_the_slice_not_the_picture_parameters() {
        // The PPS must not change between frames: a new pic_init_qp on a key frame starts a new
        // file part, and on a P frame the driver may code it against the old PPS.
        let mut inits = Vec::new();
        for (qp, key) in [(16, true), (26, false), (40, false), (51, true)] {
            let (_, pic, slice) = params(Plan { qp, ..plan(640, 360, 1, key) });
            inits.push(pic.pic_init_qp);
            assert_eq!(pic.pic_init_qp as i32 + slice.slice_qp_delta as i32, qp as i32);
        }
        assert!(inits.iter().all(|&i| i == inits[0]));
    }

    #[test]
    fn sizes_off_the_macroblock_grid_are_rounded_up_and_cropped() {
        for ((w, h), (mbs_w, mbs_h, right, bottom)) in [
            ((1920, 1080), (120, 68, 0, 4)),
            ((1366, 768), (86, 48, 5, 0)),
            ((640, 360), (40, 23, 0, 4)),
            ((320, 192), (20, 12, 0, 0)),
        ] {
            let (seq, _, slice) = params(plan(w, h, 0, true));
            assert_eq!((seq.width_mbs, seq.height_mbs), (mbs_w, mbs_h), "{w}x{h}");
            assert_eq!(slice.num_macroblocks, u32::from(mbs_w) * u32::from(mbs_h), "{w}x{h}");
            assert_eq!(seq.cropping_flag, u8::from(right + bottom > 0), "{w}x{h}");
            assert_eq!((seq.crop[0], seq.crop[1], seq.crop[2], seq.crop[3]), (0, right, 0, bottom), "{w}x{h}");
        }
    }

    #[test]
    fn the_low_power_entry_point_is_used_when_it_is_the_only_one() {
        assert_eq!(pick_entrypoint(&[6, 8], |_| true), Some(6));
        assert_eq!(pick_entrypoint(&[1, 8, 7], |_| true), Some(8));
        assert_eq!(pick_entrypoint(&[6, 8], |e| e == 8), Some(8));
        assert_eq!(pick_entrypoint(&[1, 2, 7], |_| true), None);
        assert_eq!(pick_entrypoint(&[], |_| true), None);
    }

    #[test]
    fn the_coded_margin_repeats_the_last_pixel_and_row() {
        // Luma 4x2 into a 6x4 plane with a pitch of 8 (two bytes of padding stay untouched).
        let mut dst = [0u8; 8 * 4];
        copy_plane(&mut dst, 8, &[1, 2, 3, 4, 5, 6, 7, 8], 4, 6, 1);
        assert_eq!(dst[..8], [1, 2, 3, 4, 4, 4, 0, 0]);
        assert_eq!(dst[8..16], [5, 6, 7, 8, 8, 8, 0, 0]);
        assert_eq!(dst[16..24], dst[8..16]);
        assert_eq!(dst[24..], dst[8..16]);
        // Interleaved chroma repeats the whole U,V pair.
        let mut dst = [0u8; 8];
        copy_plane(&mut dst, 8, &[1, 2, 3, 4], 4, 8, 2);
        assert_eq!(dst, [1, 2, 3, 4, 3, 4, 3, 4]);
    }

    /// On a machine with a VA-API encoder this encodes three frames at different QPs and checks
    /// the packet shape; everywhere else it proves the probe refuses cleanly.
    #[test]
    fn encodes_or_refuses_cleanly() {
        let (w, h) = (320, 192);
        let Ok(mut encoder) = VaApi::new(w, h, 30) else {
            return eprintln!("skipped: no VA-API encoder on this machine");
        };
        let mut packets = Vec::new();
        for (i, &(key, qp)) in [(true, 26u8), (false, 40), (false, 16)].iter().enumerate() {
            let frame = Nv12::new(w, h);
            encoder
                .encode(&frame, i as i64 * 33_333_333, FrameHint { key, qp }, &mut |p| {
                    packets.push((p.pts, p.key, nal_types(&p.data)));
                    Ok(())
                })
                .unwrap();
        }
        assert_eq!(packets.len(), 3);
        assert!(packets[0].1 && packets[0].2.contains(&7) && packets[0].2.contains(&5));
        assert!(!packets[1].1 && !packets[2].1);
    }
}
