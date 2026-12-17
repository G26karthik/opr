//! Hardware H.264 through VA-API, loaded at run time from the system libraries: the binary links
//! no codec, so the encoder terms are the driver's, as on Windows and macOS. `VaApi::new` probes
//! (render node, H.264 High encode slice, CQP) and validates itself with one blank frame; every
//! failure is `Error::Unsupported`, and the caller falls back to OpenH264.
//!
//! Struct layouts are translated from the system `va/va.h` and `va/va_enc_h264.h` (VA-API 1.20)
//! and pinned by the size test below; `va_reserved` tails must stay zero.

use crate::{
    Error, Result,
    frame::Nv12,
    video::{FrameHint, Nv12Encoder, PacketSink, VideoPacket},
};
use std::{
    ffi::{CStr, c_char, c_int, c_void},
    fs::File,
    os::fd::AsRawFd,
};

// IDs and constants from va.h / va_enc_h264.h.
type Display = *mut c_void;
const SUCCESS: i32 = 0;
const INVALID_ID: u32 = 0xffff_ffff;
const PROFILE_H264_HIGH: i32 = 7;
const ENTRYPOINT_ENC_SLICE: i32 = 6;
const RT_FORMAT_YUV420: u32 = 0x0000_0001;
const RC_CQP: u32 = 0x0000_0010;
const ATTRIB_RT_FORMAT: i32 = 0;
const ATTRIB_RATE_CONTROL: i32 = 5;
const FOURCC_NV12: u32 = u32::from_le_bytes(*b"NV12");
const BUF_CODED: u32 = 21;
const BUF_SEQUENCE: u32 = 22;
const BUF_PICTURE: u32 = 23;
const BUF_SLICE: u32 = 24;
const BUF_MISC: u32 = 27;
const MISC_RATE_CONTROL: u32 = 1;
const PIC_SHORT_TERM_REF: u32 = 0x0000_0008;

type Fn1 = unsafe extern "C" fn(Display) -> i32;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ConfigAttrib {
    kind: i32,
    value: u32,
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
}

fn load() -> Result<Api> {
    let va = unsafe { libloading::Library::new("libva.so.2") }.map_err(|_| unsupported("no libva.so.2"))?;
    let drm = unsafe { libloading::Library::new("libva-drm.so.2") }.map_err(|_| unsupported("no libva-drm.so.2"))?;
    // SAFETY: each symbol is declared with the signature of the C header of the same name; the
    // libraries outlive the table (kept in the struct).
    unsafe {
        Ok(Api {
            get_display_drm: *drm.get(b"vaGetDisplayDRM\0").map_err(|_| unsupported("vaGetDisplayDRM"))?,
            initialize: *va.get(b"vaInitialize\0").map_err(|_| unsupported("vaInitialize"))?,
            terminate: *va.get(b"vaTerminate\0").map_err(|_| unsupported("vaTerminate"))?,
            vendor: *va.get(b"vaQueryVendorString\0").map_err(|_| unsupported("vaQueryVendorString"))?,
            query_profiles: *va.get(b"vaQueryConfigProfiles\0").map_err(|_| unsupported("vaQueryConfigProfiles"))?,
            query_entrypoints: *va
                .get(b"vaQueryConfigEntrypoints\0")
                .map_err(|_| unsupported("vaQueryConfigEntrypoints"))?,
            get_attributes: *va.get(b"vaGetConfigAttributes\0").map_err(|_| unsupported("vaGetConfigAttributes"))?,
            create_config: *va.get(b"vaCreateConfig\0").map_err(|_| unsupported("vaCreateConfig"))?,
            destroy_config: *va.get(b"vaDestroyConfig\0").map_err(|_| unsupported("vaDestroyConfig"))?,
            create_surfaces: *va.get(b"vaCreateSurfaces\0").map_err(|_| unsupported("vaCreateSurfaces"))?,
            destroy_surfaces: *va.get(b"vaDestroySurfaces\0").map_err(|_| unsupported("vaDestroySurfaces"))?,
            create_context: *va.get(b"vaCreateContext\0").map_err(|_| unsupported("vaCreateContext"))?,
            destroy_context: *va.get(b"vaDestroyContext\0").map_err(|_| unsupported("vaDestroyContext"))?,
            create_buffer: *va.get(b"vaCreateBuffer\0").map_err(|_| unsupported("vaCreateBuffer"))?,
            destroy_buffer: *va.get(b"vaDestroyBuffer\0").map_err(|_| unsupported("vaDestroyBuffer"))?,
            begin_picture: *va.get(b"vaBeginPicture\0").map_err(|_| unsupported("vaBeginPicture"))?,
            render_picture: *va.get(b"vaRenderPicture\0").map_err(|_| unsupported("vaRenderPicture"))?,
            end_picture: *va.get(b"vaEndPicture\0").map_err(|_| unsupported("vaEndPicture"))?,
            sync_surface: *va.get(b"vaSyncSurface\0").map_err(|_| unsupported("vaSyncSurface"))?,
            map_buffer: *va.get(b"vaMapBuffer\0").map_err(|_| unsupported("vaMapBuffer"))?,
            unmap_buffer: *va.get(b"vaUnmapBuffer\0").map_err(|_| unsupported("vaUnmapBuffer"))?,
            create_image: *va.get(b"vaCreateImage\0").map_err(|_| unsupported("vaCreateImage"))?,
            destroy_image: *va.get(b"vaDestroyImage\0").map_err(|_| unsupported("vaDestroyImage"))?,
            put_image: *va.get(b"vaPutImage\0").map_err(|_| unsupported("vaPutImage"))?,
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
    surfaces: [u32; 2],
    coded: u32,
    w: u32,
    h: u32,
    fps: u32,
    frame: u32,
    /// Surface holding the previous frame, the only reference (screen content, no B-frames).
    reference: Option<u32>,
}

impl VaApi {
    pub fn new(w: u32, h: u32, fps: u32) -> Result<Self> {
        let api = load()?;
        let (node, display) = open_display(&api)?;
        let mut this = Self {
            api,
            display,
            _node: node,
            vendor: String::new(),
            config: INVALID_ID,
            context: INVALID_ID,
            surfaces: [INVALID_ID; 2],
            coded: INVALID_ID,
            w,
            h,
            fps: fps.max(1),
            frame: 0,
            reference: None,
        };
        this.setup().and_then(|()| this.probe())?;
        Ok(this)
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
        if !entries[..count.max(0) as usize].contains(&ENTRYPOINT_ENC_SLICE) {
            return Err(unsupported("no slice-level H.264 encoding"));
        }
        let mut attribs =
            [ConfigAttrib { kind: ATTRIB_RT_FORMAT, value: 0 }, ConfigAttrib { kind: ATTRIB_RATE_CONTROL, value: 0 }];
        check(
            unsafe { (api.get_attributes)(dpy, PROFILE_H264_HIGH, ENTRYPOINT_ENC_SLICE, attribs.as_mut_ptr(), 2) },
            "Querying VA attributes",
        )?;
        if attribs[0].value & RT_FORMAT_YUV420 == 0 || attribs[1].value & RC_CQP == 0 {
            return Err(unsupported("no YUV420 surfaces or no constant-QP rate control"));
        }
        let vendor = unsafe { (api.vendor)(dpy) };
        if !vendor.is_null() {
            self.vendor = unsafe { CStr::from_ptr(vendor) }.to_string_lossy().into_owned();
        }
        attribs[1].value = RC_CQP;
        check(
            unsafe {
                (api.create_config)(
                    dpy,
                    PROFILE_H264_HIGH,
                    ENTRYPOINT_ENC_SLICE,
                    attribs.as_mut_ptr(),
                    2,
                    &mut self.config,
                )
            },
            "Creating the VA config",
        )?;
        check(
            unsafe {
                (api.create_surfaces)(
                    dpy,
                    RT_FORMAT_YUV420,
                    self.w,
                    self.h,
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
                    self.w as c_int,
                    self.h as c_int,
                    0,
                    self.surfaces.as_mut_ptr(),
                    2,
                    &mut self.context,
                )
            },
            "Creating the VA context",
        )?;
        // One coded buffer, reused: screen content at low QP can exceed the source size.
        let bytes = ((self.w as usize * self.h as usize * 2).max(1 << 21)) as u32;
        check(
            unsafe {
                (api.create_buffer)(dpy, self.context, BUF_CODED, bytes, 1, std::ptr::null_mut(), &mut self.coded)
            },
            "Creating the VA coded buffer",
        )?;
        Ok(())
    }

    /// Encodes one blank key frame and demands the packet shape the MP4 writer needs (SPS, PPS,
    /// IDR), so a driver that disagrees falls back instead of corrupting a recording.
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
        self.reference = None;
        if ok { Ok(()) } else { Err(unsupported("driver output has no SPS/PPS/IDR key frame")) }
    }

    fn buffer(&self, kind: u32, data: *mut c_void, size: u32) -> Result<u32> {
        let mut id = INVALID_ID;
        check(
            unsafe { (self.api.create_buffer)(self.display, self.context, kind, size, 1, data, &mut id) },
            "Creating a VA buffer",
        )?;
        Ok(id)
    }

    fn upload(&self, surface: u32, frame: &Nv12) -> Result<()> {
        let (api, dpy) = (&self.api, self.display);
        let mut format = ImageFormat { fourcc: FOURCC_NV12, ..ImageFormat::default() };
        // SAFETY: `image` is fully written by vaCreateImage; its layout is size-tested.
        let mut image: Image = unsafe { std::mem::zeroed() };
        check(
            unsafe { (api.create_image)(dpy, &mut format, self.w as c_int, self.h as c_int, &mut image) },
            "Creating a VA image",
        )?;
        let done = (|| {
            let mut ptr: *mut c_void = std::ptr::null_mut();
            check(unsafe { (api.map_buffer)(dpy, image.buf, &mut ptr) }, "Mapping a VA image")?;
            let copied = (|| {
                let base = ptr as *mut u8;
                let (w, h) = (self.w as usize, self.h as usize);
                let luma = w * h;
                // SAFETY: the mapped image holds data_size bytes; planes are copied row by row
                // within pitch*height, checked against data_size.
                unsafe {
                    let pitch = image.pitches[0] as usize;
                    if image.offsets[0] as usize + pitch * h > image.data_size as usize {
                        return Err(Error::platform("Uploading a picture", "VA image luma plane too small"));
                    }
                    for row in 0..h {
                        let dst = base.add(image.offsets[0] as usize + row * pitch);
                        std::ptr::copy_nonoverlapping(frame.data[row * w..].as_ptr(), dst, w);
                    }
                    let pitch = image.pitches[1] as usize;
                    if image.offsets[1] as usize + pitch * (h / 2) > image.data_size as usize {
                        return Err(Error::platform("Uploading a picture", "VA image chroma plane too small"));
                    }
                    for row in 0..h / 2 {
                        let dst = base.add(image.offsets[1] as usize + row * pitch);
                        std::ptr::copy_nonoverlapping(frame.data[luma + row * w..].as_ptr(), dst, w);
                    }
                }
                Ok(())
            })();
            check(unsafe { (api.unmap_buffer)(dpy, image.buf) }, "Unmapping a VA image")?;
            copied?;
            check(
                unsafe { (api.put_image)(dpy, surface, image.image_id, 0, 0, self.w, self.h, 0, 0, self.w, self.h) },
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
        let status = check(unsafe { (api.unmap_buffer)(dpy, self.coded) }, "Unmapping the encoded picture");
        status?;
        if !data.is_empty() {
            sink(VideoPacket { pts, key, data })?;
        }
        Ok(())
    }
}

fn open_display(api: &Api) -> Result<(File, Display)> {
    for n in 128..136 {
        let Ok(node) = File::options().read(true).write(true).open(format!("/dev/dri/renderD{n}")) else { continue };
        let display = unsafe { (api.get_display_drm)(node.as_raw_fd()) };
        if display.is_null() {
            continue;
        }
        let (mut major, mut minor) = (0, 0);
        if unsafe { (api.initialize)(display, &mut major, &mut minor) } == SUCCESS {
            return Ok((node, display));
        }
        unsafe { (api.terminate)(display) };
    }
    Err(unsupported("no DRM render node with a VA driver"))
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

impl Nv12Encoder for VaApi {
    fn encode(&mut self, frame: &Nv12, pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        let (api, dpy) = (&self.api, self.display);
        let surface = self.surfaces[(self.frame % 2) as usize];
        self.upload(surface, frame)?;
        let key = hint.key || self.frame == 0;
        let current = PictureH264 {
            picture_id: surface,
            frame_idx: self.frame,
            flags: PIC_SHORT_TERM_REF,
            top_order: (self.frame * 2) as i32,
            bottom_order: (self.frame * 2) as i32,
            ..PictureH264::default()
        };
        let reference = self.reference.map(|id| PictureH264 {
            picture_id: id,
            frame_idx: self.frame - 1,
            flags: PIC_SHORT_TERM_REF,
            top_order: ((self.frame - 1) * 2) as i32,
            bottom_order: ((self.frame - 1) * 2) as i32,
            ..PictureH264::default()
        });
        // SAFETY: every parameter struct is zero-initialised, then the fields the header documents
        // for progressive High-profile CQP encoding; sizes are pinned by the test below.
        let (mut sequence, mut picture, mut slice) = unsafe {
            let mut sequence: SequenceParam = std::mem::zeroed();
            let mut picture: PictureParam = std::mem::zeroed();
            let mut slice: SliceParam = std::mem::zeroed();
            sequence.level_idc = if self.w * self.h * self.fps > 1920 * 1088 * 30 { 51 } else { 41 };
            sequence.intra_period = self.fps * 60;
            sequence.intra_idr_period = self.fps * 60;
            sequence.ip_period = 1;
            sequence.max_num_ref_frames = 1;
            sequence.width_mbs = (self.w / 16) as u16;
            sequence.height_mbs = (self.h / 16) as u16;
            // chroma 4:2:0 (bits 0-1), frame-only (bit 2), direct 8x8 (bit 5); the log2 fields
            // stay 0, so frame numbers and picture order counts wrap at 16.
            sequence.seq_fields = 1 | (1 << 2) | (1 << 5);
            sequence.time_scale = self.fps * 2;
            sequence.num_units_in_tick = 1;
            sequence.vui_flag = 1;
            sequence.vui_fields = 1 << 1; // timing info only
            picture.current = current;
            picture.coded_buf = self.coded;
            picture.frame_num = (self.frame % 16) as u16;
            picture.pic_init_qp = hint.qp;
            // IDR (bit 0), reference (bits 1-2), CABAC (bit 3), 8x8 transform (bit 8),
            // deblocking control present (bit 9).
            picture.pic_fields = (key as u32) | (1 << 1) | (1 << 3) | (1 << 8) | (1 << 9);
            if let Some(r) = reference {
                picture.references[0] = r;
            } else {
                picture.references = [PictureH264::default(); 16];
            }
            slice.num_macroblocks = (self.w / 16) * (self.h / 16);
            slice.slice_type = if key { 2 } else { 0 };
            slice.idr_pic_id = (self.frame % 65536) as u16;
            slice.poc_lsb = ((self.frame * 2) % 16) as u16;
            slice.slice_qp_delta = 0;
            if let Some(r) = reference {
                slice.list0[0] = r;
            }
            (sequence, picture, slice)
        };
        // picture.references initially holds INVALID_ID pictures from zeroed memory? zeroed means
        // picture_id 0, which names a real surface; mark the unused slots invalid explicitly.
        for slot in &mut picture.references[if reference.is_some() { 1 } else { 0 }..] {
            *slot = PictureH264::default();
        }
        for slot in &mut slice.list0[if reference.is_some() { 1 } else { 0 }..] {
            *slot = PictureH264::default();
        }
        for slot in &mut slice.list1 {
            *slot = PictureH264::default();
        }
        let seq_buf = self.buffer(BUF_SEQUENCE, (&raw mut sequence).cast(), size_of::<SequenceParam>() as u32)?;
        let pic_buf = self.buffer(BUF_PICTURE, (&raw mut picture).cast(), size_of::<PictureParam>() as u32)?;
        let slice_buf = self.buffer(BUF_SLICE, (&raw mut slice).cast(), size_of::<SliceParam>() as u32)?;
        // Constant QP, stated again per frame so no driver-side rate control can drift.
        let mut rc = [MISC_RATE_CONTROL, 0, 100, 0, hint.qp as u32, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let rc_buf = self.buffer(BUF_MISC, rc.as_mut_ptr().cast(), size_of_val(&rc) as u32)?;
        let mut buffers = [seq_buf, pic_buf, slice_buf, rc_buf];
        let rendered = (|| {
            check(unsafe { (api.begin_picture)(dpy, self.context, surface) }, "Starting a VA picture")?;
            check(
                unsafe { (api.render_picture)(dpy, self.context, buffers.as_mut_ptr(), 4) },
                "Sending VA parameters",
            )?;
            check(unsafe { (api.end_picture)(dpy, self.context) }, "Encoding a VA picture")?;
            check(unsafe { (api.sync_surface)(dpy, surface) }, "Waiting for the VA encoder")
        })();
        for id in buffers {
            let _ = unsafe { (api.destroy_buffer)(dpy, id) };
        }
        rendered?;
        self.collect(pts, key, sink)?;
        self.reference = Some(surface);
        self.frame += 1;
        Ok(())
    }

    /// One frame at a time is encoded, so nothing remains to flush; resources go in `Drop`.
    fn finish(&mut self, _sink: PacketSink) -> Result<()> {
        Ok(())
    }

    fn name(&self) -> String {
        if self.vendor.is_empty() { "VA-API H.264".into() } else { format!("VA-API H.264 ({})", self.vendor) }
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

impl Nv12Encoder for Box<dyn Nv12Encoder> {
    fn encode(&mut self, frame: &Nv12, pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        (**self).encode(frame, pts, hint, sink)
    }
    fn finish(&mut self, sink: PacketSink) -> Result<()> {
        (**self).finish(sink)
    }
    fn name(&self) -> String {
        (**self).name()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    }

    #[test]
    fn annex_b_nal_types_are_found() {
        let stream = [0, 0, 0, 1, 0x67, 9, 0, 0, 1, 0x68, 9, 0, 0, 0, 1, 0x65, 9];
        assert_eq!(nal_types(&stream), [7, 8, 5]);
        assert!(nal_types(&[]).is_empty());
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
