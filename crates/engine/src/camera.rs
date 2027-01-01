//! The camera overlay: layout, shape masks and rendering into a [`Layer`].
//!
//! The same rendered sprite feeds the recording and the floating preview, so what the user sees
//! is what is recorded. Moving or resizing only changes the next sprite; nothing restarts.

mod denoise;
mod frame;
mod mask;

use crate::{
    Error, Result,
    color::{BT601, BT709, Inverse, Matrix, to_bt709},
    frame::{FrameView, Image, Layer, PixelFormat, Yuv},
    scale::{Scratch as Resampler, Taps, resample},
    video::{Camera, CpuCapture},
};
use frame::Png;
use serde::{Deserialize, Serialize};
use std::{fmt::Display, path::PathBuf, sync::Arc};

const MAX_SVG: usize = 1 << 20;
const MAX_OUTLINE: usize = 4096;
/// Nested `<use>` elements multiply, so a handful can build billions of shapes.
const MAX_USE: usize = 16;
const MAX_PNG_BYTES: u64 = 16 << 20;
const MAX_PNG_SIDE: u32 = 4096;

fn matrix(color: Yuv) -> Matrix {
    if color.bt709 { BT709 } else { BT601 }
}

fn bad(what: impl Display) -> Error {
    Error::platform("camera layout", what)
}

/// `a * b / 255`, rounded.
fn mul255(a: u8, b: u8) -> u8 {
    // u16 arithmetic, so the per-pixel loops vectorise on plain SSE2, which has no 32-bit multiply.
    let x = a as u16 * b as u16;
    ((x + (x >> 8) + 128) >> 8) as u8
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Shape {
    Ellipse,
    /// Corner radius as a fraction of the shorter side, 0.0..=0.5.
    Rect {
        radius: f32,
    },
    /// A closed freehand outline; points are in the unit square.
    Outline(Vec<(f32, f32)>),
    /// SVG source; the area it paints is where the camera shows.
    Svg(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Border {
    /// Fraction of the overlay height.
    pub width: f32,
    pub rgb: [u8; 3],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CameraLayout {
    pub visible: bool,
    /// Centre, as fractions of the output width and height. The camera is drawn fully inside the picture,
    /// so it can lie further in than this.
    pub center: (f32, f32),
    /// Height as a fraction of the output height.
    pub size: f32,
    /// Width divided by height.
    pub aspect: f32,
    pub shape: Shape,
    /// 1.0 shows the largest part of the camera picture that fits `aspect`.
    pub zoom: f32,
    /// Moves the visible part within the camera picture, -1.0..=1.0 per axis.
    pub pan: (f32, f32),
    pub mirror: bool,
    pub border: Option<Border>,
    /// A soft shadow around the shape, which is drawn a little smaller to make room. Not with a `frame`.
    pub shadow: bool,
    /// A PNG drawn over the camera. Its transparent outside also clips the camera, and the
    /// camera shows through its enclosed transparent areas.
    pub frame: Option<PathBuf>,
}

impl Default for CameraLayout {
    fn default() -> Self {
        Self {
            visible: true,
            center: (0.89, 0.81),
            size: 0.28,
            aspect: 1.0,
            shape: Shape::Ellipse,
            zoom: 1.0,
            pan: (0.0, 0.0),
            mirror: true,
            border: None,
            shadow: false,
            frame: None,
        }
    }
}

/// Renders camera pictures for one output size. Masks are cached until the shape or size changes.
pub struct CameraRenderer {
    output: (u32, u32),
    /// The adopted layout with every number clamped; `None` until one was accepted.
    layout: Option<CameraLayout>,
    /// Sprite size in pixels.
    size: (usize, usize),
    /// Moving, zooming or panning never touches it.
    mask: Option<Mask>,
    png: Option<(PathBuf, Png)>,
    look: Option<Look>,
    /// Where the camera shows: the shape, minus the outside of the frame.
    clip: Vec<u8>,
    /// Border and frame, premultiplied BGRA, drawn over the camera; empty if there are neither.
    over: Vec<u8>,
    /// Reused once the layer handed out last has been dropped.
    sprite: Arc<Image>,
    /// The picture before last: the compositor holds the last one until it uploads the next.
    spare: Arc<Image>,
    scratch: Scratch,
    /// Temporal noise reduction of the camera picture; see [`denoise`].
    denoise: bool,
}

/// The mask of the shape, and what it was drawn for.
struct Mask {
    shape: Shape,
    size: (usize, usize),
    shadow: bool,
    cover: Vec<u8>,
    /// Opacity of the shadow under the camera; empty without one.
    shade: Vec<u8>,
}

/// What `clip` and `over` are drawn for.
#[derive(PartialEq)]
struct Look {
    size: (usize, usize),
    border: Option<Border>,
    frame: Option<PathBuf>,
}

#[derive(Default)]
struct Scratch {
    resampler: Resampler,
    luma: Vec<u8>,
    chroma: Vec<u8>,
    /// The previous sprite after noise reduction, before the shape is applied.
    prev: Vec<u8>,
}

impl CameraRenderer {
    pub fn new(output: (u32, u32)) -> Self {
        Self {
            output,
            layout: None,
            size: (0, 0),
            mask: None,
            png: None,
            look: None,
            clip: Vec::new(),
            over: Vec::new(),
            sprite: Arc::new(Image { w: 0, h: 0, data: Vec::new() }),
            spare: Arc::new(Image { w: 0, h: 0, data: Vec::new() }),
            scratch: Scratch::default(),
            denoise: false,
        }
    }

    /// Switches the temporal noise reduction on or off. Off by default: at the usual bubble size it
    /// saved no bitrate in measurement (see docs/dev/research/compression.md), only near native size.
    pub fn set_denoise(&mut self, on: bool) {
        self.denoise = on;
        self.scratch.prev.clear();
    }

    /// Validates and adopts a layout. On error (bad SVG or PNG) the previous layout stays.
    /// A frame PNG is read again only when its path changes.
    pub fn set_layout(&mut self, layout: &CameraLayout) -> Result<()> {
        let layout = clamped(layout)?;
        let (ow, oh) = (self.output.0 as f32, self.output.1 as f32);
        let h = (layout.size * oh).min(ow / layout.aspect).round().max(2.0);
        let size = ((h * layout.aspect).round().max(2.0) as usize, h as usize);

        // Everything that can fail happens before anything is replaced.
        let shadow = layout.shadow && layout.frame.is_none();
        let mask = match &self.mask {
            Some(m) if m.shape == layout.shape && m.size == size && m.shadow == shadow => None,
            _ if shadow => Some(mask::with_shadow(&layout.shape, size.0, size.1)?),
            _ => Some((mask::build(&layout.shape, size.0, size.1)?, Vec::new())),
        };
        let reload = layout.frame.as_ref().filter(|p| self.png.as_ref().is_none_or(|(loaded, _)| loaded != *p));
        let png = reload.map(|p| Png::load(p).map(|png| (p.clone(), png))).transpose()?;

        if let Some((cover, shade)) = mask {
            self.mask = Some(Mask { shape: layout.shape.clone(), size, shadow, cover, shade });
            self.look = None;
        }
        self.png = if layout.frame.is_none() { None } else { png.or(self.png.take()) };
        self.size = size;
        let look = Look { size, border: layout.border.clone(), frame: layout.frame.clone() };
        if self.look.as_ref() != Some(&look) {
            self.build_look(layout.border.as_ref());
            self.look = Some(look);
        }
        self.layout = Some(layout);
        Ok(())
    }

    fn build_look(&mut self, border: Option<&Border>) {
        let (w, h) = self.size;
        let Mask { cover: shape, shade, .. } = self.mask.as_ref().expect("set_layout builds the mask first");
        self.over = border.map_or_else(Vec::new, |b| {
            let ring = mask::ring(shape, w, h, b.width * h as f32);
            ring.iter().flat_map(|&a| [mul255(b.rgb[2], a), mul255(b.rgb[1], a), mul255(b.rgb[0], a), a]).collect()
        });
        self.clip = shape.clone();
        if let Some((_, png)) = &self.png {
            let sprite = png.fit(w, h);
            let visible = frame::visible(&sprite, w, h);
            self.clip.iter_mut().zip(visible).for_each(|(c, v)| *c = mul255(*c, v));
            if self.over.is_empty() {
                self.over = sprite;
            } else {
                for (o, s) in self.over.as_chunks_mut::<4>().0.iter_mut().zip(sprite.as_chunks::<4>().0) {
                    let keep = 255 - s[3];
                    o.iter_mut().zip(s).for_each(|(o, s)| *o = s + mul255(*o, keep));
                }
            }
        }
        // The shadow lies under the camera and the border: it adds opacity but no light, so it goes into the alpha of
        // `over`, and the camera's coverage makes up for what that takes away at the soft edge.
        if !shade.is_empty() {
            self.over.resize(w * h * 4, 0);
            for ((o, c), &s) in self.over.as_chunks_mut::<4>().0.iter_mut().zip(&mut self.clip).zip(shade) {
                let seen = mul255(255 - *c, s);
                o[3] += mul255(seen, 255 - o[3]);
                *c = (u32::from(*c) * 255 / u32::from(255 - seen)).min(255) as u8;
            }
        }
    }

    /// `None` while the camera is hidden.
    pub fn render(&mut self, camera: &FrameView) -> Option<Layer> {
        let l = self.layout.as_ref().filter(|l| l.visible && readable(camera))?;
        let (w, h) = self.size;
        // A mirrored picture pans the way it looks, not the way it is stored.
        let pan = (l.pan.0 as f64 * if l.mirror { -1.0 } else { 1.0 }, l.pan.1 as f64);
        let crop = crop((camera.w as usize, camera.h as usize), w as f64 / h as f64, l.zoom as f64, pan);
        let (ow, oh) = (self.output.0 as f32, self.output.1 as f32);
        let x = (inside(l.center.0 * ow, w as f32, ow) - w as f32 / 2.0).round() as i32;
        let y = (inside(l.center.1 * oh, h as f32, oh) - h as f32 / 2.0).round() as i32;

        if Arc::get_mut(&mut self.sprite).is_none() {
            std::mem::swap(&mut self.sprite, &mut self.spare);
        }
        if Arc::get_mut(&mut self.sprite).is_none_or(|i| (i.w as usize, i.h as usize) != (w, h)) {
            self.sprite = Arc::new(Image { w: w as u32, h: h as u32, data: vec![0; w * h * 4] });
        }
        let out = &mut Arc::get_mut(&mut self.sprite).expect("the sprite is unshared here").data;
        sample(camera, crop, l.mirror, (w, h), out, &mut self.scratch);
        if self.denoise {
            denoise::filter(out, &mut self.scratch.prev);
        }
        finish(out, &self.clip, &self.over);
        Some(Layer { image: self.sprite.clone(), x, y })
    }
}

/// The centre nearest to `center` that keeps something `len` long within `extent`; the middle if it is longer.
pub(crate) fn inside(center: f32, len: f32, extent: f32) -> f32 {
    let (half, middle) = (len / 2.0, extent / 2.0);
    center.clamp(half.min(middle), (extent - half).max(middle))
}

/// Rejects what cannot be drawn and clamps the rest into range.
fn clamped(layout: &CameraLayout) -> Result<CameraLayout> {
    match &layout.shape {
        Shape::Svg(src) if src.len() > MAX_SVG => return Err(bad("the SVG is larger than 1 MB")),
        Shape::Outline(p) if !(3..=MAX_OUTLINE).contains(&p.len()) => {
            return Err(bad("an outline needs 3 to 4096 points"));
        }
        _ => {}
    }
    let num =
        |v: f32, lo: f32, hi: f32| if v.is_finite() { Ok(v.clamp(lo, hi)) } else { Err(bad("a number is not finite")) };
    let mut l = layout.clone();
    l.center = (num(l.center.0, 0.0, 1.0)?, num(l.center.1, 0.0, 1.0)?);
    l.size = num(l.size, 0.05, 1.0)?;
    l.aspect = num(l.aspect, 0.2, 5.0)?;
    l.zoom = num(l.zoom, 1.0, 8.0)?;
    l.pan = (num(l.pan.0, -1.0, 1.0)?, num(l.pan.1, -1.0, 1.0)?);
    if let Some(b) = &mut l.border {
        b.width = num(b.width, 0.0, 0.5)?;
    }
    match &mut l.shape {
        Shape::Rect { radius } => *radius = num(*radius, 0.0, 0.5)?,
        Shape::Outline(points) => {
            for (x, y) in points {
                (*x, *y) = (num(*x, 0.0, 1.0)?, num(*y, 0.0, 1.0)?);
            }
        }
        Shape::Ellipse | Shape::Svg(_) => {}
    }
    Ok(l)
}

/// The camera picture alone, full size, for the camera's own file.
// shortcut: only NV12 and YUY2 of exactly the file's size skip the BGRA detour (15 ms a 720p picture);
// other sizes still convert, which only a camera that changes size mid-recording hits.
pub(crate) struct CameraFeed {
    camera: Arc<dyn Camera>,
    /// The file's picture size.
    size: (u32, u32),
    version: u64,
    bgra: Vec<u8>,
    nv12: Vec<u8>,
    scratch: Scratch,
}

impl CameraFeed {
    pub(crate) fn new(camera: Arc<dyn Camera>, size: (u32, u32)) -> Self {
        Self { camera, size, version: 0, bgra: Vec::new(), nv12: Vec::new(), scratch: Scratch::default() }
    }
}

impl CpuCapture for CameraFeed {
    fn latest(&mut self, lend: &mut dyn FnMut(FrameView)) -> Result<bool> {
        let Some((version, frame)) = self.camera.latest() else { return Ok(false) };
        if version == self.version {
            return Ok(false);
        }
        self.version = version;
        let cam = frame.view();
        if !readable(&cam) {
            return Ok(false);
        }
        let as_it_is = cam.format == PixelFormat::Nv12 && cam.color == Yuv::BT709 && (cam.w, cam.h) == self.size;
        if cam.format == PixelFormat::Bgra || as_it_is {
            lend(cam);
            return Ok(true);
        }
        if (cam.w, cam.h) == self.size {
            to_bt709_nv12(&cam, &mut self.nv12);
            let (w, h, color) = (cam.w, cam.h, Yuv::BT709);
            lend(FrameView {
                format: PixelFormat::Nv12,
                color,
                w,
                h,
                stride: w as usize,
                data: &self.nv12,
                dirty: &[],
            });
            return Ok(true);
        }
        let (w, h) = (cam.w as usize, cam.h as usize);
        self.bgra.resize(w * h * 4, 0);
        sample(&cam, [0.0, 0.0, w as f64, h as f64], false, (w, h), &mut self.bgra, &mut self.scratch);
        lend(FrameView {
            format: PixelFormat::Bgra,
            color: Default::default(),
            w: cam.w,
            h: cam.h,
            stride: w * 4,
            data: &self.bgra,
            dirty: &[],
        });
        Ok(true)
    }

    fn name(&self) -> String {
        "camera".into()
    }
}

/// A readable YUY2 or NV12 picture as BT.709 NV12 with the width as stride. YUY2 has a chroma sample per
/// row and pixel pair: each luma uses its pair's, and each output chroma sample is the average of its two
/// rows (an odd last row pairs with itself). NV12 keeps its sampling.
fn to_bt709_nv12(f: &FrameView, out: &mut Vec<u8>) {
    let (w, h) = (f.w as usize, f.h as usize);
    out.resize(w * (h + h.div_ceil(2)), 0);
    let (ys, uvs) = out.split_at_mut(w * h);
    let m = to_bt709(matrix(f.color), f.color.full_range);
    let black = if f.color.full_range { 0 } else { 16 };
    let q = |x: i32, offset: i32| (((x + 32768) >> 16) + offset).clamp(0, 255) as u8;
    // Two luma samples that share one chroma pair.
    let lumas = |y: [u8; 2], u: u8, v: u8| {
        let c = m[0][1] * (u as i32 - 128) + m[0][2] * (v as i32 - 128);
        y.map(|y| q(m[0][0] * (y as i32 - black) + c, 16))
    };
    // `u` and `v` are `n` times a sample without its offset.
    let chroma =
        |u: i32, v: i32, n: i32| [q((m[1][1] * u + m[1][2] * v) / n, 128), q((m[2][1] * u + m[2][2] * v) / n, 128)];
    if f.format == PixelFormat::Nv12 {
        let (luma, uv) = f.data.split_at(f.stride * h);
        for (r, dst) in ys.chunks_exact_mut(w).enumerate() {
            let (y, c) = (&luma[r * f.stride..][..w], &uv[r / 2 * f.stride..][..w]);
            for ((y, c), d) in y.as_chunks::<2>().0.iter().zip(c.as_chunks::<2>().0).zip(dst.as_chunks_mut::<2>().0) {
                *d = lumas(*y, c[0], c[1]);
            }
        }
        for (r, dst) in uvs.chunks_exact_mut(w).enumerate() {
            let c = &uv[r * f.stride..][..w];
            for (c, d) in c.as_chunks::<2>().0.iter().zip(dst.as_chunks_mut::<2>().0) {
                *d = chroma(c[0] as i32 - 128, c[1] as i32 - 128, 1);
            }
        }
        return;
    }
    let row = |r: usize| &f.data[r * f.stride..][..w * 2];
    for (r, dst) in ys.chunks_exact_mut(w).enumerate() {
        for (p, d) in row(r).as_chunks::<4>().0.iter().zip(dst.as_chunks_mut::<2>().0) {
            *d = lumas([p[0], p[2]], p[1], p[3]);
        }
    }
    for (r, dst) in uvs.chunks_exact_mut(w).enumerate() {
        let (a, b) = (row(2 * r), row((2 * r + 1).min(h - 1)));
        for ((pa, pb), d) in a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0).zip(dst.as_chunks_mut::<2>().0) {
            // The sum of two rows, so twice the value.
            *d = chroma(pa[1] as i32 + pb[1] as i32 - 256, pa[3] as i32 + pb[3] as i32 - 256, 2);
        }
    }
}

/// Whether `f` has the pixels its header promises.
fn readable(f: &FrameView) -> bool {
    let (w, h, stride) = (f.w as usize, f.h as usize, f.stride);
    if w == 0 || h == 0 {
        return false;
    }
    let need = match f.format {
        PixelFormat::Bgra => (stride >= w * 4).then(|| (h - 1) * stride + w * 4),
        PixelFormat::Nv12 => {
            (stride >= w.next_multiple_of(2)).then(|| stride * (h + h.div_ceil(2) - 1) + w.next_multiple_of(2))
        }
        PixelFormat::Yuy2 => (stride >= w * 2 && w % 2 == 0).then(|| (h - 1) * stride + w * 2),
    };
    need.is_some_and(|n| f.data.len() >= n)
}

/// The visible part of the source as (x, y, width, height): the largest one of the given aspect,
/// shrunk by `zoom` and moved by `pan` (-1 to 1) within the slack.
fn crop((sw, sh): (usize, usize), aspect: f64, zoom: f64, pan: (f64, f64)) -> [f64; 4] {
    let (sw, sh) = (sw as f64, sh as f64);
    let (w, h) = if sw / sh > aspect { (sh * aspect, sh) } else { (sw, sw / aspect) };
    let (w, h) = (w / zoom, h / zoom);
    [(sw - w) * (0.5 + 0.5 * pan.0), (sh - h) * (0.5 + 0.5 * pan.1), w, h]
}

/// Draws `crop` of the camera picture into `out` as opaque BGRA of `w` x `h` pixels. Luma and chroma
/// are resampled separately, so only the pixels that end up in the sprite are converted.
fn sample(
    cam: &FrameView,
    [x, y, cw, ch]: [f64; 4],
    mirror: bool,
    (w, h): (usize, usize),
    out: &mut [u8],
    s: &mut Scratch,
) {
    let (sw, sh) = (cam.w as usize, cam.h as usize);
    let taps = |sub: (usize, usize)| {
        let (hx, hy) = (sub.0 as f64, sub.1 as f64);
        (
            Taps::new(x / hx, cw / hx, w, sw.div_ceil(sub.0), mirror),
            Taps::new(y / hy, ch / hy, h, sh.div_ceil(sub.1), false),
        )
    };
    let inverse = matrix(cam.color).inverse(cam.color.full_range);
    match cam.format {
        PixelFormat::Bgra => {
            let t = taps((1, 1));
            resample::<4>(cam.data, cam.stride, (&t.0, &t.1), 0..w, 0..h, out, &mut s.resampler);
        }
        PixelFormat::Nv12 => {
            s.luma.resize(w * h, 0);
            s.chroma.resize(w * h * 2, 0);
            let (lt, ct) = (taps((1, 1)), taps((2, 2)));
            let uv = &cam.data[cam.stride * sh..];
            resample::<1>(cam.data, cam.stride, (&lt.0, &lt.1), 0..w, 0..h, &mut s.luma, &mut s.resampler);
            resample::<2>(uv, cam.stride, (&ct.0, &ct.1), 0..w, 0..h, &mut s.chroma, &mut s.resampler);
            to_bgra::<1, 2>(&s.luma, &s.chroma, &inverse, out);
        }
        // Resampled straight from the packed picture, without a planar copy: luma as 2-byte pixels
        // (Y, then U or V) and chroma as 4-byte pairs (Y0 U Y1 V). The extra channels are dropped.
        PixelFormat::Yuy2 => {
            s.luma.resize(w * h * 2, 0);
            s.chroma.resize(w * h * 4, 0);
            let (lt, ct) = (taps((1, 1)), taps((2, 1)));
            resample::<2>(cam.data, cam.stride, (&lt.0, &lt.1), 0..w, 0..h, &mut s.luma, &mut s.resampler);
            resample::<4>(cam.data, cam.stride, (&ct.0, &ct.1), 0..w, 0..h, &mut s.chroma, &mut s.resampler);
            to_bgra::<2, 4>(&s.luma, &s.chroma, &inverse, out);
        }
    }
}

/// Applies the shape's coverage `clip` to BGRA `out`, then draws premultiplied `over` on top; `over` is empty or as large as `out`.
fn finish(out: &mut [u8], clip: &[u8], over: &[u8]) {
    let pixels = out.as_chunks_mut::<4>().0.iter_mut().zip(clip);
    // The colour of a pixel times the coverage, with the coverage as its alpha.
    let clip = |px: &[u8; 4], m: u8| scale(u32::from_le_bytes(*px) & 0x00ff_ffff, m as u32) | (m as u32) << 24;
    if over.is_empty() {
        pixels.for_each(|(px, &m)| *px = clip(px, m).to_le_bytes());
    } else {
        for ((px, &m), o) in pixels.zip(over.as_chunks::<4>().0) {
            let o = u32::from_le_bytes(*o);
            // Premultiplied, so no byte of the sum passes 255.
            *px = (o + scale(clip(px, m), 255 - (o >> 24))).to_le_bytes();
        }
    }
}

/// `mul255` on each byte of `px` by `m`, two bytes per multiply.
fn scale(px: u32, m: u32) -> u32 {
    // Each 16-bit lane holds at most 255 * 255 + 254 + 128, so nothing carries into the next lane.
    let half = |x: u32| {
        let x = x * m;
        (x + (x >> 8 & 0x00ff_00ff) + 0x0080_0080) >> 8 & 0x00ff_00ff
    };
    half(px & 0x00ff_00ff) | half(px >> 8 & 0x00ff_00ff) << 8
}

/// Opaque BGRA from luma and chroma pixels of the same size: luma in the first of `L` bytes, U and V
/// in the middle and last of `C` bytes.
fn to_bgra<const L: usize, const C: usize>(luma: &[u8], chroma: &[u8], inv: &Inverse, out: &mut [u8]) {
    // One u32 store per pixel instead of four byte stores lets the compiler vectorise the loop.
    let pixels = out.as_chunks_mut::<4>().0.iter_mut().zip(luma.as_chunks::<L>().0);
    for ((px, l), c) in pixels.zip(chroma.as_chunks::<C>().0) {
        let [b, g, r] = inv.bgr(l[0], c[C / 2 - 1], c[C - 1]);
        *px = (b as u32 | (g as u32) << 8 | (r as u32) << 16 | 0xff00_0000).to_le_bytes();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUTPUT: (u32, u32) = (640, 360);

    fn view(format: PixelFormat, (w, h): (u32, u32), data: &[u8]) -> FrameView<'_> {
        let stride = if format == PixelFormat::Bgra {
            w * 4
        } else if format == PixelFormat::Yuy2 {
            w * 2
        } else {
            w
        } as usize;
        FrameView { format, color: Default::default(), w, h, stride, data, dirty: &[] }
    }

    fn base() -> CameraLayout {
        CameraLayout { size: 0.5, mirror: false, ..CameraLayout::default() }
    }

    fn renderer(layout: &CameraLayout) -> CameraRenderer {
        let mut r = CameraRenderer::new(OUTPUT);
        r.set_layout(layout).unwrap();
        r
    }

    fn pixel(l: &Layer, x: u32, y: u32) -> [u8; 4] {
        l.image.data[((y * l.image.w + x) * 4) as usize..][..4].try_into().unwrap()
    }

    #[test]
    fn a_packed_camera_picture_keeps_its_colours_on_their_side_and_mirror_swaps_them() {
        // Grey luma; reddish chroma (V high) on the left half, bluish (U high) on the right.
        let (w, h) = (64, 48);
        let row = [[128, 90, 128, 240].repeat(w / 4), [128, 240, 128, 90].repeat(w / 4)].concat();
        let yuy2 = row.repeat(h);
        let camera = view(PixelFormat::Yuy2, (w as u32, h as u32), &yuy2);
        for mirror in [false, true] {
            let layer = renderer(&CameraLayout { center: (0.25, 0.5), mirror, ..base() }).render(&camera).unwrap();
            let [lb, _, lr, _] = pixel(&layer, 50, 90);
            let [rb, _, rr, _] = pixel(&layer, 130, 90);
            assert_eq!((lr > lb, rb > rr), (!mirror, !mirror), "mirror {mirror}: left {lb} {lr}, right {rb} {rr}");
        }
    }

    #[test]
    fn mul255_and_scale_match_the_32_bit_formula_for_every_pair() {
        for a in 0..=255u8 {
            for b in 0..=255u8 {
                let want = ((a as u32 * b as u32 * 257 + 32768) >> 16) as u8;
                assert_eq!(mul255(a, b), want, "{a} {b}");
                assert_eq!(scale(a as u32 * 0x0101_0101, b as u32), want as u32 * 0x0101_0101, "{a} {b}");
            }
        }
    }

    #[test]
    fn every_camera_format_renders_white_inside_the_shape_and_nothing_outside() {
        let (w, h) = (64, 48);
        let nv12 = [vec![235; w * h], vec![128; w * h / 2]].concat();
        let yuy2 = [235, 128, 235, 128].repeat(w * h / 2);
        let cameras = [
            view(PixelFormat::Nv12, (w as u32, h as u32), &nv12),
            view(PixelFormat::Yuy2, (w as u32, h as u32), &yuy2),
            view(PixelFormat::Bgra, (w as u32, h as u32), &[255; 64 * 48 * 4]),
        ];
        for camera in cameras {
            let layer = renderer(&CameraLayout { center: (0.25, 0.5), ..base() }).render(&camera).unwrap();
            assert_eq!((layer.image.w, layer.image.h), (180, 180));
            assert_eq!((layer.x, layer.y), (70, 90), "{:?}", camera.format);
            assert!(pixel(&layer, 90, 90).iter().all(|&v| v >= 254), "{:?} {:?}", camera.format, pixel(&layer, 90, 90));
            assert_eq!(pixel(&layer, 0, 0), [0; 4]);
        }
    }

    #[test]
    fn a_picture_the_compositor_still_holds_is_not_drawn_into_and_the_other_buffer_is_reused() {
        let data = [255; 64 * 48 * 4];
        let camera = view(PixelFormat::Bgra, (64, 48), &data);
        let mut r = renderer(&base());
        let held = r.render(&camera).unwrap();
        let first = Arc::as_ptr(&held.image);
        let next = r.render(&camera).unwrap();
        assert!(!Arc::ptr_eq(&held.image, &next.image), "a held picture was drawn into");
        drop(held);
        // Takes the freed block, so a buffer allocated now cannot land on the old address by chance.
        let _squat = vec![1u8; 180 * 180 * 4];
        let third = r.render(&camera).unwrap();
        assert_eq!(Arc::as_ptr(&third.image), first, "a new buffer was allocated");
    }

    #[test]
    fn the_camera_feed_lends_each_new_picture_once_as_nv12_or_full_size_bgra() {
        use crate::video::{CameraFrame, Latest};
        let (w, h) = (16u32, 8u32);
        let n = (w * h) as usize;
        let frames = [
            (PixelFormat::Nv12, w as usize, [vec![235; n], vec![128; n / 2]].concat()),
            (PixelFormat::Yuy2, w as usize * 2, [235, 128, 235, 128].repeat(n / 2)),
            (PixelFormat::Bgra, w as usize * 4, vec![255; n * 4]),
        ];
        struct Fake(Arc<Latest>);
        impl Camera for Fake {
            fn latest(&self) -> Option<(u64, Arc<CameraFrame>)> {
                self.0.get()
            }
        }
        let latest = Arc::new(Latest::default());
        let mut feed = CameraFeed::new(Arc::new(Fake(latest.clone())), (w, h));
        assert!(!feed.latest(&mut |_| panic!("nothing published yet")).unwrap());
        for (format, stride, data) in frames {
            latest.publish(Arc::new(CameraFrame { at: 0, format, color: Default::default(), w, h, stride, data }));
            let mut seen = None;
            assert!(feed.latest(&mut |f| seen = Some((f.format, f.w, f.h, f.data.iter().all(|&v| v >= 254)))).unwrap());
            // YUV of the file's size is lent as NV12, BGRA as it is.
            let want = if format == PixelFormat::Bgra { (format, true) } else { (PixelFormat::Nv12, false) };
            assert_eq!(seen, Some((want.0, w, h, want.1)), "{format:?}");
            assert!(!feed.latest(&mut |_| panic!("same picture lent twice")).unwrap());
        }
    }

    /// Green (0, 191, 0) as a camera with each colour description sends it, at 16x16.
    fn green() -> [(Yuv, [u8; 3]); 3] {
        [
            (Yuv::default(), [112, 72, 58]),
            (Yuv::BT709, [133, 63, 52]),
            (Yuv { bt709: false, full_range: true }, [112, 65, 48]), // MJPEG
        ]
    }

    fn nv12_16x16([y, u, v]: [u8; 3]) -> Vec<u8> {
        [vec![y; 256], [u, v].repeat(64)].concat()
    }

    #[test]
    fn a_camera_picture_is_read_with_the_matrix_and_range_it_declares() {
        for (color, yuv) in green() {
            let data = nv12_16x16(yuv);
            let camera = FrameView { color, ..view(PixelFormat::Nv12, (16, 16), &data) };
            let layout = CameraLayout { shape: Shape::Rect { radius: 0.0 }, ..base() };
            let layer = renderer(&layout).render(&camera).unwrap();
            let [b, g, r, _] = pixel(&layer, layer.image.w / 2, layer.image.h / 2);
            assert!(b <= 2 && g.abs_diff(191) <= 2 && r <= 2, "{color:?}: {:?}", (r, g, b));
        }
    }

    #[test]
    fn nv12_of_any_colour_description_is_lent_as_bt709_nv12() {
        use crate::video::{CameraFrame, Latest};
        struct Fake(Arc<Latest>);
        impl Camera for Fake {
            fn latest(&self) -> Option<(u64, Arc<CameraFrame>)> {
                self.0.get()
            }
        }
        let latest = Arc::new(Latest::default());
        let mut feed = CameraFeed::new(Arc::new(Fake(latest.clone())), (16, 16));
        for (color, yuv) in green() {
            let data = nv12_16x16(yuv);
            latest.publish(Arc::new(CameraFrame {
                at: 0,
                format: PixelFormat::Nv12,
                color,
                w: 16,
                h: 16,
                stride: 16,
                data,
            }));
            let mut seen = None;
            assert!(feed.latest(&mut |f| seen = Some((f.color, f.data.to_vec()))).unwrap());
            let (lent, data) = seen.unwrap();
            let got = [data[0], data[256], data[257]];
            assert_eq!(lent, Yuv::BT709);
            assert!(got.iter().zip([133, 63, 52]).all(|(a, b)| a.abs_diff(b) <= 1), "{color:?}: {got:?}");
        }
    }

    #[test]
    fn yuy2_is_lent_as_bt709_nv12() {
        use crate::video::{CameraFrame, Latest};
        struct Fake(Arc<Latest>);
        impl Camera for Fake {
            fn latest(&self) -> Option<(u64, Arc<CameraFrame>)> {
                self.0.get()
            }
        }
        // Red is Y 81, Cb 90, Cr 240 in limited-range BT.601 and Y 63, Cb 102, Cr 240 in BT.709.
        let (w, h) = (16u32, 6u32);
        let latest = Arc::new(Latest::default());
        let mut feed = CameraFeed::new(Arc::new(Fake(latest.clone())), (w, h));
        let data = [81, 90, 81, 240].repeat((w * h / 2) as usize);
        latest.publish(Arc::new(CameraFrame {
            at: 0,
            format: PixelFormat::Yuy2,
            color: Default::default(),
            w,
            h,
            stride: w as usize * 2,
            data,
        }));
        let mut seen = None;
        assert!(feed.latest(&mut |f| seen = Some((f.format, f.stride, f.data.to_vec()))).unwrap());
        let (format, stride, data) = seen.unwrap();
        assert_eq!((format, stride), (PixelFormat::Nv12, w as usize));
        let (y, uv) = data.split_at((w * h) as usize);
        assert_eq!(uv.len(), y.len() / 2);
        let near = |got: &[u8], want: &[u8]| {
            got.chunks(want.len()).all(|c| c.iter().zip(want).all(|(a, b)| a.abs_diff(*b) <= 1))
        };
        assert!(near(y, &[63]) && near(uv, &[102, 240]), "{:?} {:?}", &y[..2], &uv[..2]);
    }

    /// The conversion against BT.601-to-BT.709 written out in f64 (decode to RGB, re-encode), for widths that are
    /// not SIMD multiples, odd heights (the last chroma row pairs with itself) and bytes of 0 and 255. The result is
    /// clamped to 0..=255 at the end only. Tolerance 0.51: one rounding to an integer (0.5) plus the 16-bit weights (measured worst 0.5009).
    #[test]
    fn yuy2_matches_the_bt601_to_bt709_formula_for_any_size_and_extreme_input() {
        let mut s = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s >> 24) as u8
        };
        // (Y, Cb, Cr) of BT.601 limited range as BT.709 limited range, without rounding.
        let to709 = |y: f64, cb: f64, cr: f64| {
            let (y, pb, pr) = ((y - 16.0) * 255.0 / 219.0, (cb - 128.0) * 255.0 / 224.0, (cr - 128.0) * 255.0 / 224.0);
            let (r, b) = (y + 2.0 * (1.0 - 0.299) * pr, y + 2.0 * (1.0 - 0.114) * pb);
            let g = (y - 0.299 * r - 0.114 * b) / 0.587;
            let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            [
                16.0 + 219.0 / 255.0 * y,
                128.0 + 224.0 / 255.0 * (b - y) / (2.0 * (1.0 - 0.0722)),
                128.0 + 224.0 / 255.0 * (r - y) / (2.0 * (1.0 - 0.2126)),
            ]
        };
        for w in [2usize, 4, 6, 18, 34, 66, 130] {
            for h in [1usize, 2, 3, 5, 6, 7] {
                for fill in 0..4 {
                    let stride = w * 2 + 2 * usize::from(next() % 3);
                    let data: Vec<u8> = (0..stride * h)
                        .map(|_| match fill {
                            0 => next(),
                            1 => [0, 255][usize::from(next() & 1)],
                            2 => 0,
                            _ => 255,
                        })
                        .collect();
                    let view = FrameView {
                        format: PixelFormat::Yuy2,
                        color: Default::default(),
                        w: w as u32,
                        h: h as u32,
                        stride,
                        data: &data,
                        dirty: &[],
                    };
                    let mut out = Vec::new();
                    to_bt709_nv12(&view, &mut out);
                    assert_eq!(out.len(), w * (h + h.div_ceil(2)));
                    let at = |r: usize, i: usize| f64::from(data[r * stride + i]);
                    for r in 0..h {
                        for x in 0..w {
                            let (cb, cr) = (at(r, x / 2 * 4 + 1), at(r, x / 2 * 4 + 3));
                            let want = to709(at(r, 2 * x), cb, cr)[0].clamp(0.0, 255.0);
                            let err = (f64::from(out[r * w + x]) - want).abs();
                            assert!(
                                err <= 0.51,
                                "w {w} h {h} fill {fill}: luma ({x},{r}) {} vs {want}",
                                out[r * w + x]
                            );
                        }
                    }
                    for r in 0..h.div_ceil(2) {
                        let below = (2 * r + 1).min(h - 1);
                        for k in 0..w / 2 {
                            let avg = |i: usize| (at(2 * r, k * 4 + i) + at(below, k * 4 + i)) / 2.0;
                            let want = to709(16.0, avg(1), avg(3));
                            for i in 0..2 {
                                let got = f64::from(out[w * h + r * w + 2 * k + i]);
                                let want = want[1 + i].clamp(0.0, 255.0);
                                assert!(
                                    (got - want).abs() <= 0.51,
                                    "w {w} h {h} fill {fill}: chroma ({k},{r}) plane {i} {got} vs {want}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn mirror_flips_and_pan_moves_the_visible_part() {
        // Left half red, right half blue.
        let data: Vec<u8> =
            (0..40 * 20).flat_map(|i| if i % 40 < 20 { [0, 0, 255, 255] } else { [255, 0, 0, 255] }).collect();
        let camera = view(PixelFormat::Bgra, (40, 20), &data);
        let wide = |mirror, zoom, pan| CameraLayout {
            aspect: 2.0,
            shape: Shape::Rect { radius: 0.0 },
            mirror,
            zoom,
            pan,
            ..base()
        };
        let (red, blue) = ([0, 0, 255, 255], [255, 0, 0, 255]);
        let sides = |l: &CameraLayout| {
            let layer = renderer(l).render(&camera).unwrap();
            (pixel(&layer, 30, 90), pixel(&layer, layer.image.w - 30, 90))
        };
        assert_eq!(sides(&wide(false, 1.0, (0.0, 0.0))), (red, blue));
        assert_eq!(sides(&wide(true, 1.0, (0.0, 0.0))), (blue, red));
        assert_eq!(sides(&wide(false, 2.0, (-1.0, 0.0))), (red, red));
        assert_eq!(sides(&wide(false, 2.0, (1.0, 0.0))), (blue, blue));
        assert_eq!(sides(&wide(true, 2.0, (1.0, 0.0))), (red, red), "pan follows the mirrored picture");
    }

    #[test]
    fn the_camera_stays_inside_a_picture_of_any_shape() {
        for output in [(1920, 1080), (960, 1080), (300, 1080), (100, 1080)] {
            let mut r = CameraRenderer::new(output);
            for center in [CameraLayout::default().center, (0.0, 0.0), (1.0, 1.0)] {
                r.set_layout(&CameraLayout { center, ..CameraLayout::default() }).unwrap();
                let layer = r.render(&view(PixelFormat::Bgra, (16, 16), &[255; 16 * 16 * 4])).unwrap();
                let (right, bottom) = (layer.x + layer.image.w as i32, layer.y + layer.image.h as i32);
                assert!(layer.y >= 0 && bottom <= output.1 as i32, "{output:?} {center:?}");
                if layer.image.w <= output.0 {
                    assert!(layer.x >= 0 && right <= output.0 as i32, "{output:?} {center:?}");
                } else {
                    assert!((layer.x + right - output.0 as i32).abs() <= 1, "too wide, so centred");
                }
            }
        }
    }

    #[test]
    fn moving_resizing_aside_keeps_the_cached_mask() {
        let mut r = renderer(&base());
        let before = r.mask.as_ref().unwrap().cover.as_ptr();
        r.set_layout(&CameraLayout { center: (0.2, 0.3), zoom: 2.0, pan: (0.5, 0.0), mirror: true, ..base() }).unwrap();
        assert_eq!(r.mask.as_ref().unwrap().cover.as_ptr(), before);
        r.set_layout(&CameraLayout { size: 0.4, ..base() }).unwrap();
        assert_ne!(r.mask.as_ref().unwrap().cover.as_ptr(), before);
    }

    fn png(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(rgba).unwrap();
        out
    }

    fn temp(name: &str, bytes: &[u8]) -> PathBuf {
        let path = std::env::temp_dir().join(format!("opr-camera-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn frame_png_clips_the_outside_and_shows_the_camera_in_its_hole() {
        // A red ring (3..9) with a transparent hole in the middle and a transparent outside.
        let rgba: Vec<u8> = (0..144)
            .flat_map(|i| {
                if (3..9).contains(&(i % 12))
                    && (3..9).contains(&(i / 12))
                    && !((5..7).contains(&(i % 12)) && (5..7).contains(&(i / 12)))
                {
                    [255, 0, 0, 255]
                } else {
                    [0; 4]
                }
            })
            .collect();
        let path = temp("frame.png", &png(12, 12, &rgba));
        let layout = CameraLayout { frame: Some(path.clone()), shape: Shape::Rect { radius: 0.0 }, ..base() };
        let camera = view(PixelFormat::Bgra, (16, 16), &[255; 16 * 16 * 4]);
        let layer = renderer(&layout).render(&camera).unwrap();
        std::fs::remove_file(path).unwrap();
        // The sprite is 180 px, so each frame pixel is 15 px.
        assert_eq!(pixel(&layer, 5, 5), [0; 4], "outside is clipped");
        assert_eq!(pixel(&layer, 45 + 7, 90), [0, 0, 255, 255], "the ring is drawn over the camera");
        assert_eq!(pixel(&layer, 90, 90), [255; 4], "the camera shows in the hole");
    }

    #[test]
    fn a_shadow_darkens_around_the_shape_within_the_same_sprite_and_leaves_the_camera_alone() {
        let data = [235u8, 128].repeat(64 * 36);
        let camera = view(PixelFormat::Yuy2, (64, 36), &data);
        let plain = CameraLayout { shape: Shape::Rect { radius: 0.0 }, size: 0.5, ..base() };
        let without = renderer(&plain).render(&camera).unwrap();
        let with = renderer(&CameraLayout { shadow: true, ..plain.clone() }).render(&camera).unwrap();
        // 180 x 180 with 11 pixels of room.
        assert_eq!((with.x, with.y, with.image.w, with.image.h), (without.x, without.y, 180, 180));
        assert_eq!(pixel(&with, 90, 90), pixel(&without, 90, 90));
        assert_eq!(pixel(&with, 11, 90)[3], 255, "the camera starts where its room ends");
        let shade = |x, y| {
            let [b, g, r, a] = pixel(&with, x, y);
            assert_eq!([b, g, r], [0; 3], "a shadow has no light of its own");
            a
        };
        assert!(shade(9, 90) > shade(5, 90) && shade(5, 90) > 0, "it fades outwards");
        assert_eq!(shade(0, 0), 0, "nothing is cut off at the corner");
        assert!(shade(90, 172) > shade(90, 7), "it falls downwards");
        // A frame brings its own look.
        let path = temp("opr-shadow.png", &png(1, 1, &[0, 0, 0, 0]));
        let framed = renderer(&CameraLayout { shadow: true, frame: Some(path.clone()), ..plain });
        assert!(framed.mask.unwrap().shade.is_empty());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn border_runs_along_the_inside_of_the_edge() {
        let layout = CameraLayout { border: Some(Border { width: 0.1, rgb: [10, 20, 30] }), ..base() };
        let layer = renderer(&layout).render(&view(PixelFormat::Bgra, (16, 16), &[255; 16 * 16 * 4])).unwrap();
        assert_eq!(pixel(&layer, 4, 90), [30, 20, 10, 255]);
        assert_eq!(pixel(&layer, 90, 90), [255; 4]);
        assert_eq!(pixel(&layer, 30, 90), [255; 4], "30 px in is beyond the 18 px border");
    }

    #[test]
    fn hostile_layouts_are_refused_and_the_previous_one_stays() {
        let svg = |body: &str| {
            Shape::Svg(format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 10 10">{body}</svg>"#
            ))
        };
        let mut bad_png = png(4097, 1, &[0; 4097 * 4]);
        let too_wide = temp("wide.png", &bad_png);
        bad_png.truncate(40);
        let truncated = temp("cut.png", &bad_png);
        let hostile = [
            CameraLayout { center: (f32::NAN, 0.5), ..base() },
            CameraLayout { zoom: f32::INFINITY, ..base() },
            CameraLayout { border: Some(Border { width: f32::NAN, rgb: [0; 3] }), ..base() },
            CameraLayout { shape: Shape::Rect { radius: f32::NAN }, ..base() },
            CameraLayout { shape: Shape::Outline(vec![(0.0, 0.0), (1.0, 1.0)]), ..base() },
            CameraLayout { shape: Shape::Outline(vec![(0.1, 0.1); 4097]), ..base() },
            CameraLayout { shape: Shape::Outline(vec![(0.0, 0.0), (f32::NAN, 1.0), (1.0, 0.0)]), ..base() },
            CameraLayout { shape: Shape::Outline(vec![(0.5, 0.5); 5]), ..base() },
            CameraLayout { shape: Shape::Svg("x".repeat(MAX_SVG + 1)), ..base() },
            CameraLayout { shape: Shape::Svg("<svg".into()), ..base() },
            CameraLayout { shape: svg(""), ..base() },
            CameraLayout { shape: svg(r#"<text x="1" y="8">hi</text>"#), ..base() },
            CameraLayout { shape: svg(r#"<image xlink:href="C:/Windows/win.ini" width="10" height="10"/>"#), ..base() },
            CameraLayout { shape: Shape::Svg(r#"<!DOCTYPE svg [<!ENTITY a "aaaaaaaaaa"><!ENTITY b "&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;">]><svg xmlns="http://www.w3.org/2000/svg"><text>&b;</text></svg>"#.into()), ..base() },
            CameraLayout { shape: svg(&format!(r##"<g id="a0"><rect width="1" height="1"/></g>{}<use href="#a20"/>"##, (1..=20).map(|i| format!(r##"<g id="a{i}"><use href="#a{}"/><use href="#a{}"/></g>"##, i - 1, i - 1)).collect::<String>())), ..base() },
            CameraLayout { shape: svg(r##"<filter id="f"><feFlood/></filter><rect width="9" height="9" filter="url(#f)"/>"##), ..base() },
            CameraLayout { shape: svg(r##"<pattern id="p" width="1" height="1"><rect width="1" height="1"/></pattern><rect width="9" height="9" fill="url(#p)"/>"##), ..base() },
            CameraLayout { frame: Some("no such file.png".into()), ..base() },
            CameraLayout { frame: Some(too_wide.clone()), ..base() },
            CameraLayout { frame: Some(truncated.clone()), ..base() },
        ];
        let mut r = renderer(&base());
        for layout in &hostile {
            assert!(r.set_layout(layout).is_err(), "{layout:?}");
        }
        std::fs::remove_file(too_wide).unwrap();
        std::fs::remove_file(truncated).unwrap();
        let layer = r.render(&view(PixelFormat::Bgra, (16, 16), &[255; 16 * 16 * 4])).unwrap();
        assert_eq!(layer.image.w, 180, "the accepted layout is still in force");

        // Numbers out of range are clamped, not refused.
        r.set_layout(&CameraLayout { size: 100.0, zoom: 100.0, aspect: -3.0, pan: (9.0, -9.0), ..base() }).unwrap();
        let layer = r.render(&view(PixelFormat::Bgra, (16, 16), &[255; 16 * 16 * 4])).unwrap();
        assert_eq!((layer.image.w, layer.image.h), (72, 360));
        // Bad camera frames yield no layer instead of a panic.
        assert!(r.render(&view(PixelFormat::Nv12, (64, 48), &[0; 10])).is_none());
    }

    #[test]
    fn svg_shapes_are_drawn_where_the_svg_paints() {
        let heart = Shape::Svg(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect x="0" y="0" width="5" height="10"/></svg>"#.into());
        let layer = renderer(&CameraLayout { shape: heart, ..base() })
            .render(&view(PixelFormat::Bgra, (16, 16), &[255; 16 * 16 * 4]))
            .unwrap();
        assert_eq!((pixel(&layer, 40, 90), pixel(&layer, 140, 90)), ([255; 4], [0; 4]));
    }
}
