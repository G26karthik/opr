//! The CPU-only video path: converts, scales and blends in NV12 without any GPU.

mod blend;

use crate::{
    Result,
    color::{self, Planes},
    frame::{FrameView, Layer, Nv12, PixelFormat, Rect},
    scale::{Scratch, Taps, resample},
    video::{Change, CpuCapture, FrameHint, Nv12Encoder, PacketSink, VideoPath},
};
use std::{ops::Range, time::Duration};

/// Output rows converted per resampling pass, so the intermediate strip stays in cache.
const BAND: usize = 16;
/// More stale rects than this are merged into their bounding box.
const MAX_STALE: usize = 32;

/// A region of the output in pixels. Edges are even, so it holds whole 2x2 chroma blocks.
struct Area {
    x: Range<usize>,
    y: Range<usize>,
}

/// Working memory of one conversion thread.
#[derive(Default)]
struct Work {
    strip: Vec<u8>,
    scratch: Scratch,
}

/// Converts output columns `cols` of a screen picture; rows are chosen per call so that threads can share it.
struct Job<'a> {
    screen: &'a FrameView<'a>,
    taps: Option<&'a (Taps, Taps)>,
    cols: Range<usize>,
    stride: usize,
}

impl Job<'_> {
    /// Converts output rows `rows` into `y` and `uv`, which start at the first of them.
    fn run(&self, rows: Range<usize>, y: &mut [u8], uv: &mut [u8], work: &mut Work) {
        let (s, stride, w) = (self.screen, self.stride, self.cols.len());
        // The column before the region, when there is one, is the left neighbour of its first chroma sample.
        let left = self.cols.start > 0;
        let cols = self.cols.start - usize::from(left)..self.cols.end;
        let Some((tx, ty)) = self.taps else {
            let from = rows.start * s.stride + cols.start * 4;
            return color::bgra_to_nv12(&s.data[from..], s.stride, (w, rows.len()), Planes { y, uv, stride }, left);
        };
        for top in rows.clone().step_by(BAND) {
            let band = top..(top + BAND).min(rows.end);
            let off = band.start - rows.start;
            let sw = cols.len();
            work.strip.resize(sw * 4 * band.len(), 0);
            resample::<4>(s.data, s.stride, (tx, ty), cols.clone(), band.clone(), &mut work.strip, &mut work.scratch);
            let planes = Planes { y: &mut y[off * stride..], uv: &mut uv[off / 2 * stride..], stride };
            color::bgra_to_nv12(&work.strip, sw * 4, (w, band.len()), planes, left);
        }
    }
}

/// Copies `rows` rows of `w` bytes from `src` (data, row stride) into `dst`, whose rows are `w` apart.
fn copy_rows(dst: &mut [u8], w: usize, (src, stride): (&[u8], usize), rows: usize) {
    for (d, s) in dst.chunks_exact_mut(w).zip(src.chunks(stride)).take(rows) {
        d.copy_from_slice(&s[..w]);
    }
}

/// Keeps the converted screen picture and blends layers into it.
pub struct Canvas {
    /// The converted screen, black outside the fitted picture.
    clean: Nv12,
    /// `clean` plus layers; equal to `clean` outside `stale`. Only there while there are layers.
    comp: Option<Nv12>,
    /// Size of the screen picture in `clean`; (0, 0) before the first one.
    source: (u32, u32),
    /// Where the source picture lands in the output.
    fit: Area,
    /// Source to fit resampling; `None` when both have the same size.
    taps: Option<(Taps, Taps)>,
    /// Where `comp` may differ from `clean`.
    stale: Vec<Area>,
    /// One per conversion thread.
    works: Vec<Work>,
    /// When `set_screen` next converts the whole picture whatever its regions say.
    refresh_at: i64,
}

impl Canvas {
    pub fn new(w: u32, h: u32) -> Self {
        Self {
            clean: Nv12::new(w, h),
            comp: None,
            source: (0, 0),
            fit: Area { x: 0..0, y: 0..0 },
            taps: None,
            stale: Vec::new(),
            works: (0..std::thread::available_parallelism().map_or(1, |n| n.get().min(4)))
                .map(|_| Work::default())
                .collect(),
            refresh_at: 0,
        }
    }

    pub fn size(&self) -> (u32, u32) {
        (self.clean.w, self.clean.h)
    }

    /// Converts the changed parts of `screen`, scaled to fit with black bars if the aspect differs.
    pub fn set_screen(&mut self, screen: &FrameView) {
        let (w, h) = (screen.w as usize, screen.h as usize);
        if screen.format == PixelFormat::Nv12 {
            return self.copy_nv12(screen);
        }
        // The signature cannot report a malformed frame; the previous picture stays.
        let sane = w > 0 && h > 0 && screen.stride >= w * 4 && screen.data.len() >= (h - 1) * screen.stride + w * 4;
        if screen.format != PixelFormat::Bgra || !sane {
            return;
        }
        let whole = [Rect { x: 0, y: 0, w: screen.w, h: screen.h }];
        let mut dirty = screen.dirty;
        if self.source != (screen.w, screen.h) {
            self.reset(w, h);
            dirty = &[];
        }
        // shortcut: trusts the reported regions for up to 5 s, a whole conversion then repairs what a
        // compositor missed. The caller derives the change from the regions, so quality does not pulse.
        let now = crate::platform::now();
        if now >= self.refresh_at {
            dirty = &[];
            self.refresh_at = now + 5 * crate::timeline::SECOND;
        }
        for r in if dirty.is_empty() { &whole } else { dirty } {
            let span = |at: i32, len: u32, max: usize| {
                let (a, b) = (at as i64, at as i64 + len as i64);
                a.clamp(0, max as i64) as usize..b.clamp(0, max as i64) as usize
            };
            let (x, y) = (span(r.x, r.w, w), span(r.y, r.h, h));
            if !x.is_empty() && !y.is_empty() {
                self.convert(screen, x, y);
            }
        }
    }

    /// Takes an NV12 picture of exactly the canvas size as it is: no conversion, no scaling.
    /// Anything else is ignored and the previous picture stays.
    fn copy_nv12(&mut self, s: &FrameView) {
        let (w, h) = (s.w as usize, s.h as usize);
        if (s.w, s.h) != self.size() || s.stride < w || s.data.len() < s.stride * (h + h / 2) {
            return;
        }
        if self.source != (s.w, s.h) {
            self.reset(w, h);
        }
        let (luma, chroma) = self.clean.planes_mut();
        copy_rows(luma, w, (s.data, s.stride), h);
        copy_rows(chroma, w, (&s.data[s.stride * h..], s.stride), h / 2);
        self.mark(Area { x: 0..w, y: 0..h });
    }

    /// Adopts a new source size: refits it and blanks the bars.
    fn reset(&mut self, w: usize, h: usize) {
        let (ow, oh) = (self.clean.w as usize, self.clean.h as usize);
        // Round to even so the picture and its offset keep the chroma grid.
        let even = |v: usize| (v + 1) & !1;
        let (fw, fh) = if w * oh >= h * ow { (ow, even(h * ow / w).min(oh)) } else { (even(w * oh / h).min(ow), oh) };
        let (x, y) = (((ow - fw) / 2) & !1, ((oh - fh) / 2) & !1);
        self.source = (w as u32, h as u32);
        self.fit = Area { x: x..x + fw, y: y..y + fh };
        self.taps = (fw != w || fh != h)
            .then(|| (Taps::new(0.0, w as f64, fw, w, false), Taps::new(0.0, h as f64, fh, h, false)));
        self.clean = Nv12::new(ow as u32, oh as u32);
        self.stale.clear();
        self.mark(Area { x: 0..ow, y: 0..oh });
    }

    /// Converts the source region `x` x `y` into `clean`.
    fn convert(&mut self, s: &FrameView, x: Range<usize>, y: Range<usize>) {
        let (cols, rows) = match &self.taps {
            None => (x, y),
            Some((tx, ty)) => (tx.influenced(x), ty.influenced(y)),
        };
        // Whole 2x2 chroma blocks, and columns in blocks of 64 so that the converter's vector loops
        // handle the same pixels as in a full-frame pass; both keep partial updates exact. A chroma
        // sample also reads the column left of its block, so the block after the last one changes too.
        let cols = cols.start & !63..((cols.end + 64) & !63).min(self.fit.x.len());
        let rows = rows.start & !1..(rows.end + 1) & !1;
        if cols.is_empty() || rows.is_empty() {
            return;
        }
        let stride = self.clean.w as usize;
        let (ox, oy) = (self.fit.x.start + cols.start, self.fit.y.start + rows.start);
        let (luma, chroma) = self.clean.planes_mut();
        let (mut dy, mut duv) = (&mut luma[oy * stride + ox..], &mut chroma[oy / 2 * stride + ox..]);
        let job = Job { screen: s, taps: self.taps.as_ref(), cols: cols.clone(), stride };
        // Threads pay off only for pictures of about 4K; smaller ones finish in a few milliseconds.
        let pixels = cols.len() * rows.len();
        let threads = if pixels >= if self.taps.is_some() { 1 << 20 } else { 6 << 20 } { self.works.len() } else { 1 };
        let per = (rows.len().div_ceil(threads) + 1) & !1;
        std::thread::scope(|scope| {
            for (i, work) in self.works.iter_mut().take(threads).enumerate() {
                let band = (rows.start + i * per).min(rows.end)..(rows.start + (i + 1) * per).min(rows.end);
                let n = band.len();
                let (cut, cut_uv) = ((n * stride).min(dy.len()), (n / 2 * stride).min(duv.len()));
                let (y, rest) = std::mem::take(&mut dy).split_at_mut(cut);
                let (uv, rest_uv) = std::mem::take(&mut duv).split_at_mut(cut_uv);
                (dy, duv) = (rest, rest_uv);
                if i + 1 == threads {
                    job.run(band, y, uv, work);
                } else {
                    scope.spawn(|| job.run(band, y, uv, work));
                }
            }
        });
        self.mark(Area { x: ox..ox + cols.len(), y: oy..oy + rows.len() });
    }

    fn mark(&mut self, a: Area) {
        self.stale.push(a);
        if self.stale.len() > MAX_STALE {
            let hull = |f: fn(&Area) -> &Range<usize>| {
                let all = self.stale.iter().map(f);
                all.clone().map(|r| r.start).min().unwrap()..all.map(|r| r.end).max().unwrap()
            };
            let all = Area { x: hull(|a| &a.x), y: hull(|a| &a.y) };
            self.stale = vec![all];
        }
    }

    /// The screen with `layers` blended in, in order.
    pub fn compose(&mut self, layers: &[Layer]) -> &Nv12 {
        if layers.is_empty() {
            self.comp = None;
            self.stale.clear();
            return &self.clean;
        }
        let mut comp = self.comp.take().unwrap_or_else(|| {
            self.stale.clear();
            Nv12 { data: self.clean.data.clone(), ..self.clean }
        });
        // Only what the last frame's layers and the new screen content touched needs restoring.
        let w = self.clean.w as usize;
        let luma = w * self.clean.h as usize;
        let h = self.clean.h;
        for a in self.stale.drain(..) {
            for y in a.y.clone() {
                let at = y * w;
                comp.data[at + a.x.start..at + a.x.end].copy_from_slice(&self.clean.data[at + a.x.start..at + a.x.end]);
            }
            for y in a.y.start / 2..a.y.end / 2 {
                let at = luma + y * w;
                comp.data[at + a.x.start..at + a.x.end].copy_from_slice(&self.clean.data[at + a.x.start..at + a.x.end]);
            }
        }
        for layer in layers {
            let (y, uv) = comp.planes_mut();
            if let Some(a) = blend::blend((y, w), (uv, w), (w as u32, h), layer) {
                self.mark(a);
            }
        }
        self.comp.insert(comp)
    }
}

pub struct SoftwarePath<C, E> {
    capture: C,
    encoder: E,
    canvas: Canvas,
    /// Screen change since the last encoded frame, for the encoder's long-term references.
    change: Option<Change>,
    /// Why the hardware encoder was not used, shown with the name; empty when it was not tried.
    why: String,
    scale: f32,
    /// The capture has lent no picture yet, so the canvas is empty.
    blank: bool,
}

/// Where the camera is: the bounds of the layers.
// shortcut: the camera is the only layer today (session.rs); upgrade when annotations or masks become
// layers, so that the encoder keeps quality on the camera alone.
pub(crate) fn camera_rect(layers: &[Layer]) -> Option<Rect> {
    layers.iter().map(|l| Rect { x: l.x, y: l.y, w: l.image.w, h: l.image.h }).reduce(|a, b| Rect::bounds(&[a, b]))
}

/// The even-aligned part of a `w`x`h` picture that blending `layer` reads and writes. Blending into a copy of
/// just this part (`blend_part`) and writing it back gives the same pixels as blending into the whole picture,
/// so a GPU path can blend a layer without copying the whole frame through memory.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn patch(layer: &Layer, w: u32, h: u32) -> Option<Rect> {
    let img = &layer.image;
    let clip = |at: i32, len: u32, max: u32| (at as i64).max(0)..(at as i64 + len as i64).min(max as i64);
    let (vx, vy) = (clip(layer.x, img.w, w), clip(layer.y, img.h, h));
    if vx.is_empty() || vy.is_empty() || img.data.len() < img.w as usize * img.h as usize * 4 {
        return None;
    }
    // One chroma block more on the left, so `blend` treats the part's left edge like the inside of the picture.
    let x = ((vx.start & !1) - 2).max(0);
    let (y, right) = (vy.start & !1, ((vx.end + 2) & !1).min(w as i64));
    Some(Rect { x: x as i32, y: y as i32, w: (right - x) as u32, h: (((vy.end + 1) & !1) - y) as u32 })
}

/// Blends `layer` into the planes of `part`, the picture's `patch` at `at`, in place.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn blend_part(luma: (&mut [u8], usize), chroma: (&mut [u8], usize), at: Rect, layer: &Layer) {
    let layer = Layer { image: layer.image.clone(), x: layer.x - at.x, y: layer.y - at.y };
    blend::blend(luma, chroma, (at.w, at.h), &layer);
}

/// Blends `layers` into an NV12 picture held as two planes with their row strides, in place.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn blend_planes(luma: (&mut [u8], usize), chroma: (&mut [u8], usize), w: u32, h: u32, layers: &[Layer]) {
    for layer in layers {
        blend::blend((&mut *luma.0, luma.1), (&mut *chroma.0, chroma.1), (w, h), layer);
    }
}

impl<C: CpuCapture, E: Nv12Encoder> SoftwarePath<C, E> {
    pub fn new(capture: C, encoder: E, w: u32, h: u32) -> Self {
        Self { capture, encoder, canvas: Canvas::new(w, h), change: None, why: String::new(), scale: 1.0, blank: true }
    }

    /// See `VideoPath::display_scale`.
    pub fn viewed_at(self, scale: f32) -> Self {
        Self { scale, ..self }
    }

    pub fn because(self, why: String) -> Self {
        Self { why, ..self }
    }
}

impl<C: CpuCapture, E: Nv12Encoder> VideoPath for SoftwarePath<C, E> {
    fn update(&mut self) -> Result<Option<Change>> {
        let (canvas, mut change) = (&mut self.canvas, None);
        self.capture.latest(&mut |frame| {
            change = Some(Change::of(frame.w, frame.h, frame.dirty));
            canvas.set_screen(&frame);
        })?;
        self.change = crate::video::merge(self.change, change);
        self.blank &= change.is_none();
        Ok(change)
    }

    fn wait(&mut self, poll: Duration, still: Duration) {
        self.capture.wait(poll, still);
    }

    fn encode(&mut self, layers: &[Layer], pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        // A path opened mid-recording (DMA-BUF falling back to memory) keeps the last frame shown
        // rather than an empty canvas.
        // shortcut: a compositor that sends no memory frame until the screen changes also holds the
        // camera overlay still until then; upgrade by keeping the last GPU picture for the canvas.
        if self.blank {
            return Ok(());
        }
        self.encoder.scene(self.change.take(), camera_rect(layers));
        self.encoder.encode(self.canvas.compose(layers), pts, hint, sink)
    }

    fn collect(&mut self, sink: PacketSink) -> Result<()> {
        self.encoder.collect(sink)
    }

    fn finish(&mut self, sink: PacketSink) -> Result<()> {
        self.encoder.finish(sink)
    }

    fn size(&self) -> (u32, u32) {
        self.canvas.size()
    }

    fn warning(&self) -> Option<&'static str> {
        self.capture.warning()
    }

    fn name(&self) -> String {
        let name = format!("{}, CPU, {}", self.capture.name(), self.encoder.name());
        if self.why.is_empty() { name } else { format!("{name} (the hardware encoder failed: {})", self.why) }
    }

    fn display_scale(&self) -> f32 {
        self.scale
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::Image;
    use std::sync::Arc;

    struct Rng(u64);

    impl Rng {
        fn next(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as usize % n
        }

        fn bytes(&mut self, n: usize) -> Vec<u8> {
            (0..n).map(|_| self.next(256) as u8).collect()
        }
    }

    fn view<'a>(w: usize, h: usize, data: &'a [u8], dirty: &'a [Rect]) -> FrameView<'a> {
        FrameView {
            format: PixelFormat::Bgra,
            color: Default::default(),
            w: w as u32,
            h: h as u32,
            stride: w * 4,
            data,
            dirty,
        }
    }

    fn picture(canvas: &mut Canvas, w: usize, h: usize, data: &[u8], dirty: &[Rect], layers: &[Layer]) -> Vec<u8> {
        canvas.set_screen(&view(w, h, data, dirty));
        canvas.compose(layers).data.clone()
    }

    #[test]
    fn dirty_updates_equal_full_conversion() {
        let mut rng = Rng(7);
        // Unscaled, shrunk, grown and letterboxed sources, all into a 200x48 output.
        for (w, h) in [(200, 48), (420, 100), (33, 25), (130, 48), (200, 20)] {
            let mut screen = rng.bytes(w * h * 4);
            let mut canvas = Canvas::new(200, 48);
            picture(&mut canvas, w, h, &screen, &[], &[]);
            for _ in 0..40 {
                let r = Rect {
                    x: rng.next(w) as i32 - 3,
                    y: rng.next(h) as i32 - 3,
                    w: 1 + rng.next(w / 2) as u32,
                    h: 1 + rng.next(h / 2) as u32,
                };
                for y in r.y.max(0)..(r.y + r.h as i32).min(h as i32) {
                    for x in r.x.max(0)..(r.x + r.w as i32).min(w as i32) {
                        screen[(y as usize * w + x as usize) * 4..][..4].copy_from_slice(&rng.bytes(4));
                    }
                }
                let got = picture(&mut canvas, w, h, &screen, &[r], &[]);
                let want = picture(&mut Canvas::new(200, 48), w, h, &screen, &[], &[]);
                let worst = got.iter().zip(&want).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
                assert!(worst == 0, "{w}x{h} {r:?} off by {worst}");
            }
        }
    }

    #[test]
    fn an_nv12_picture_of_the_canvas_size_is_copied_not_converted() {
        let (w, h, stride) = (16usize, 8usize, 20usize);
        let data = Rng(3).bytes(stride * (h + h / 2));
        let mut canvas = Canvas::new(w as u32, h as u32);
        let nv12 = FrameView {
            format: PixelFormat::Nv12,
            color: Default::default(),
            w: w as u32,
            h: h as u32,
            stride,
            data: &data,
            dirty: &[],
        };
        canvas.set_screen(&nv12);
        let got = canvas.compose(&[]).data.clone();
        let rows = |plane: usize, n: usize| (0..n).flat_map(move |y| (0..w).map(move |x| plane + y * stride + x));
        let want: Vec<u8> = rows(0, h).chain(rows(stride * h, h / 2)).map(|i| data[i]).collect();
        assert!(got == want);
        // Another size is refused and the old picture stays.
        canvas.set_screen(&FrameView { w: 7, ..nv12 });
        assert!(canvas.compose(&[]).data == got);
    }

    #[test]
    fn whole_refresh_repairs_unreported_changes() {
        let mut canvas = Canvas::new(8, 8);
        let one = Rect { x: 0, y: 0, w: 1, h: 1 };
        let black = picture(&mut canvas, 8, 8, &[0; 8 * 8 * 4], &[], &[]);
        // Damage that misses the change: the old picture stays until the refresh is due.
        assert_eq!(picture(&mut canvas, 8, 8, &[255; 8 * 8 * 4], &[one], &[])[63], black[63]);
        canvas.refresh_at = 0;
        assert_eq!(picture(&mut canvas, 8, 8, &[255; 8 * 8 * 4], &[one], &[])[63], 235);
    }

    #[test]
    fn threads_do_not_change_the_picture() {
        let screen = Rng(5).bytes(1400 * 900 * 4);
        let mut threaded = Canvas::new(1280, 832);
        let mut single = Canvas::new(1280, 832);
        single.works.truncate(1);
        assert!(
            picture(&mut threaded, 1400, 900, &screen, &[], &[]) == picture(&mut single, 1400, 900, &screen, &[], &[])
        );
    }

    #[test]
    fn size_change_clears_the_bars() {
        let mut canvas = Canvas::new(64, 48);
        picture(&mut canvas, 64, 48, &[255; 64 * 48 * 4], &[], &[]);
        let nv12 = picture(&mut canvas, 32, 48, &[255; 32 * 48 * 4], &[], &[]);
        assert_eq!((nv12[0], nv12[63], nv12[16], nv12[47]), (16, 16, 235, 235));
        assert_eq!(nv12[64 * 48..][..2], [128, 128]);
    }

    fn sprite(rng: &mut Rng) -> Layer {
        let (w, h) = (1 + rng.next(30), 1 + rng.next(30));
        // Valid premultiplied pixels: colour never exceeds alpha.
        let data = (0..w * h).flat_map(|_| {
            let a = [0, 255, rng.next(256)][rng.next(3)];
            [rng.next(a + 1) as u8, rng.next(a + 1) as u8, rng.next(a + 1) as u8, a as u8]
        });
        Layer {
            image: Arc::new(Image { w: w as u32, h: h as u32, data: data.collect() }),
            x: rng.next(100) as i32 - 30,
            y: rng.next(80) as i32 - 30,
        }
    }

    #[test]
    fn the_camera_rect_is_the_bounds_of_the_layers() {
        let at = |x, y| Layer { image: Arc::new(Image { w: 4, h: 2, data: vec![0; 32] }), x, y };
        assert_eq!(camera_rect(&[]), None);
        assert_eq!(camera_rect(&[at(10, -3)]), Some(Rect { x: 10, y: -3, w: 4, h: 2 }));
        assert_eq!(camera_rect(&[at(10, 5), at(0, 0)]), Some(Rect { x: 0, y: 0, w: 14, h: 7 }));
    }

    /// A premultiplied noise sprite of up to 13 x 13 pixels, at a position partly outside a `w` x `h` picture.
    fn noise_layer(rng: &mut Rng, w: usize, h: usize) -> Layer {
        let (iw, ih) = (1 + rng.next(13), 1 + rng.next(13));
        let data = (0..iw * ih)
            .flat_map(|_| {
                let a = rng.next(256);
                [rng.next(a + 1), rng.next(a + 1), rng.next(a + 1), a].map(|v| v as u8)
            })
            .collect();
        let (x, y) = (rng.next(w + 16) as i32 - 8, rng.next(h + 16) as i32 - 8);
        Layer { image: Arc::new(Image { w: iw as u32, h: ih as u32, data }), x, y }
    }

    /// The path of the VA-API blend: the layer's `patch` is a picture of its own in padded planes (a VA image has
    /// pitches), blended in place and written back; the result must equal blending the whole picture.
    #[test]
    fn blending_a_patch_in_place_matches_the_whole_picture() {
        let (w, h) = (40usize, 24usize);
        let mut rng = Rng(11);
        for _ in 0..500 {
            let layer = noise_layer(&mut rng, w, h);
            let mut frame = Nv12 { w: w as u32, h: h as u32, data: rng.bytes(w * h * 3 / 2) };
            let mut whole = Nv12 { w: w as u32, h: h as u32, data: frame.data.clone() };
            let (wy, wuv) = whole.planes_mut();
            blend::blend((wy, w), (wuv, w), (w as u32, h as u32), &layer);
            let Some(at) = patch(&layer, w as u32, h as u32) else { continue };
            let (x, y, pw, ph) = (at.x as usize, at.y as usize, at.w as usize, at.h as usize);
            let stride = pw + 6;
            let (luma, chroma) = frame.data.split_at_mut(w * h);
            let cut = |plane: &[u8], y: usize, rows: usize| -> Vec<u8> {
                (0..rows).flat_map(|r| plane[(y + r) * w + x..][..pw].iter().copied().chain([0xEE; 6])).collect()
            };
            let (mut part_y, mut part_uv) = (cut(luma, y, ph), cut(chroma, y / 2, ph / 2));
            blend_part((&mut part_y, stride), (&mut part_uv, stride), at, &layer);
            for (plane, part, y) in [(luma, &part_y, y), (chroma, &part_uv, y / 2)] {
                for (r, row) in part.chunks_exact(stride).enumerate() {
                    assert_eq!(row[pw..], [0xEE; 6], "padding written");
                    plane[(y + r) * w + x..][..pw].copy_from_slice(&row[..pw]);
                }
            }
            assert!(frame.data == whole.data, "layer at {},{}", layer.x, layer.y);
        }
    }

    #[test]
    fn blending_into_padded_planes_matches_the_whole_picture() {
        let (w, h) = (40usize, 24usize);
        let mut rng = Rng(7);
        for _ in 0..500 {
            let layer = noise_layer(&mut rng, w, h);
            let (iw, ih, x, y) = (layer.image.w, layer.image.h, layer.x, layer.y);
            let mut frame = Nv12 { w: w as u32, h: h as u32, data: rng.bytes(w * h * 3 / 2) };
            let mut whole = Nv12 { w: w as u32, h: h as u32, data: frame.data.clone() };
            let (wy, wuv) = whole.planes_mut();
            blend::blend((wy, w), (wuv, w), (w as u32, h as u32), &layer);
            // The picture as two planes with padded rows, the padding marked so writes outside the picture show.
            let stride = w + 6;
            let padded = |plane: &[u8], rows: usize| -> Vec<u8> {
                (0..rows).flat_map(|r| plane[r * w..][..w].iter().copied().chain([0xEE; 6])).collect()
            };
            let (mut luma, mut chroma) = (padded(&frame.data[..w * h], h), padded(&frame.data[w * h..], h / 2));
            blend_planes((&mut luma, stride), (&mut chroma, stride), w as u32, h as u32, &[layer]);
            let unpad = |plane: &[u8]| plane.chunks_exact(stride).flat_map(|r| r[..w].to_vec()).collect::<Vec<_>>();
            frame.data = [unpad(&luma), unpad(&chroma)].concat();
            assert!(frame.data == whole.data, "layer {iw}x{ih} at {x},{y}");
            assert!([&luma, &chroma].iter().all(|p| p.chunks_exact(stride).all(|r| r[w..] == [0xEE; 6])));
        }
    }

    #[test]
    fn moved_sprites_compose_like_a_fresh_canvas() {
        let mut rng = Rng(99);
        let mut screen = rng.bytes(64 * 48 * 4);
        let mut canvas = Canvas::new(64, 48);
        for step in 0..60 {
            let layers: Vec<Layer> = (0..rng.next(4)).map(|_| sprite(&mut rng)).collect();
            let mut dirty = Vec::new();
            if step % 3 == 0 {
                screen[..64 * 4 * 5].copy_from_slice(&rng.bytes(64 * 4 * 5));
                dirty.push(Rect { x: 0, y: 0, w: 64, h: 5 });
            }
            let got = picture(&mut canvas, 64, 48, &screen, &dirty, &layers);
            assert!(got == picture(&mut Canvas::new(64, 48), 64, 48, &screen, &[], &layers), "step {step}");
        }
    }

    /// Frames where only random rectangles change while a camera bubble and a cursor move about: the canvas
    /// that was updated incrementally must equal a fresh canvas given the same frame, byte for byte. No tolerance:
    /// partial updates are exact by design (see `convert`), so any difference is a stale or missed pixel. Both sides share `blend`, so the size of a blended area is
    /// not checked here; `sprites_get_type_0_chroma_too` does that.
    #[test]
    fn random_dirty_rects_and_moving_overlays_compose_like_a_fresh_canvas() {
        let (ow, oh) = (96usize, 64usize);
        // Unscaled, shrunk, grown, letterboxed, pillarboxed and odd-sized sources.
        let sizes = [(96, 64), (200, 130), (51, 33), (96, 30), (40, 64), (97, 63)];
        for seed in 1..=8u64 {
            let mut rng = Rng(seed * 0x9E37_79B9 + 1);
            let (mut w, mut h) = sizes[rng.next(sizes.len())];
            let mut screen = rng.bytes(w * h * 4);
            let mut canvas = Canvas::new(ow as u32, oh as u32);
            let (mut bubble, mut cursor) = (sprite(&mut rng), sprite(&mut rng));
            for step in 0..40 {
                // A new size is a new picture; the same size would need a whole-frame report.
                let size = sizes[rng.next(sizes.len())];
                if rng.next(20) == 0 && size != (w, h) {
                    (w, h) = size;
                    screen = rng.bytes(w * h * 4);
                }
                let mut dirty = Vec::new();
                for _ in 0..rng.next(4) {
                    let r = Rect {
                        x: rng.next(w) as i32 - 3,
                        y: rng.next(h) as i32 - 3,
                        w: 1 + rng.next(w / 2 + 1) as u32,
                        h: 1 + rng.next(h / 2 + 1) as u32,
                    };
                    for y in r.y.max(0)..(r.y + r.h as i32).min(h as i32) {
                        for x in r.x.max(0)..(r.x + r.w as i32).min(w as i32) {
                            screen[(y as usize * w + x as usize) * 4..][..4].copy_from_slice(&rng.bytes(4));
                        }
                    }
                    dirty.push(r);
                }
                // Each overlay stays, drifts or jumps (also partly or wholly off the picture); the cursor
                // sometimes changes its image and either may be absent.
                for layer in [&mut bubble, &mut cursor] {
                    match rng.next(4) {
                        0 => {}
                        1 => (layer.x, layer.y) = (layer.x + rng.next(7) as i32 - 3, layer.y + rng.next(7) as i32 - 3),
                        _ => (layer.x, layer.y) = (rng.next(ow + 40) as i32 - 30, rng.next(oh + 40) as i32 - 30),
                    }
                }
                if rng.next(10) == 0 {
                    let (x, y) = (cursor.x, cursor.y);
                    cursor = Layer { x, y, ..sprite(&mut rng) };
                }
                let layers: Vec<Layer> = [&bubble, &cursor].into_iter().filter(|_| rng.next(8) != 0).cloned().collect();
                let got = picture(&mut canvas, w, h, &screen, &dirty, &layers);
                let want = picture(&mut Canvas::new(ow as u32, oh as u32), w, h, &screen, &[], &layers);
                let at = got.iter().zip(&want).position(|(a, b)| a != b);
                assert!(
                    at.is_none(),
                    "seed {seed} step {step} source {w}x{h} dirty {dirty:?} first difference at byte {at:?}"
                );
            }
        }
    }

    #[test]
    fn sprites_get_type_0_chroma_too() {
        // A one pixel wide red sprite on black, as in color.rs: weights 1, 2, 1 over columns 2k-1, 2k, 2k+1.
        for x in [0usize, 1, 20, 21, 62, 63] {
            let red =
                Layer { image: Arc::new(Image { w: 1, h: 8, data: [0, 0, 255, 255].repeat(8) }), x: x as i32, y: 0 };
            let nv12 = Canvas::new(64, 8).compose(&[red]).data.clone();
            for k in 0..32usize {
                let quarters = [(2 * k).saturating_sub(1), 2 * k, 2 * k + 1]
                    .into_iter()
                    .zip([1.0, 2.0, 1.0])
                    .filter(|&(at, _)| at == x)
                    .map(|(_, w)| w)
                    .sum::<f32>();
                let want = [128.0 - 26.0 * quarters / 4.0, 128.0 + 112.0 * quarters / 4.0];
                for (got, want) in nv12[64 * 8 + 2 * k..][..2].iter().zip(want) {
                    assert!((f32::from(*got) - want).abs() <= 1.0, "column {x}, sample {k}: {got}, expected {want}");
                }
            }
        }
    }

    #[test]
    fn opaque_and_clear_sprites_blend_exactly() {
        let mut canvas = Canvas::new(8, 8);
        let solid = |c: [u8; 4], x, y| Layer { image: Arc::new(Image { w: 2, h: 2, data: c.repeat(4) }), x, y };
        let white = canvas.compose(&[solid([255; 4], 2, 2), solid([0; 4], 4, 4)]).data.clone();
        assert_eq!((white[2 * 8 + 2], white[4 * 8 + 4], white[64 + 8 + 2]), (235, 16, 128));
        // Clipped sprites at the border and odd positions touch no pixel outside themselves.
        let edge = canvas.compose(&[solid([255; 4], -1, 7)]).data.clone();
        assert_eq!((edge[7 * 8], edge[7 * 8 + 1], edge[6 * 8]), (235, 16, 16));
    }

    /// A capture that lends its picture only once it has one, like a stream just reconnected.
    struct Later(Option<Vec<u8>>);

    impl CpuCapture for Later {
        fn latest(&mut self, lend: &mut dyn FnMut(FrameView)) -> Result<bool> {
            let Some(data) = &self.0 else { return Ok(false) };
            lend(view(8, 8, data, &[]));
            Ok(true)
        }
        fn name(&self) -> String {
            "later".into()
        }
    }

    struct Pictures(Vec<Vec<u8>>);

    impl Nv12Encoder for Pictures {
        fn encode(&mut self, frame: &Nv12, _: i64, _: FrameHint, _: PacketSink) -> Result<()> {
            self.0.push(frame.data.clone());
            Ok(())
        }
        fn finish(&mut self, _: PacketSink) -> Result<()> {
            Ok(())
        }
        fn name(&self) -> String {
            "pictures".into()
        }
    }

    #[test]
    fn nothing_is_encoded_before_the_capture_lends_its_first_picture() {
        // A fallback (DMA-BUF to memory) opens this path mid-recording: until the new stream
        // delivers, encoding would show an empty canvas instead of keeping the last frame.
        let mut path = SoftwarePath::new(Later(None), Pictures(Vec::new()), 8, 8);
        let hint = FrameHint { key: false, qp: 24, camera: 0 };
        assert!(path.update().unwrap().is_none());
        path.encode(&[], 0, hint, &mut |_| Ok(())).unwrap();
        assert!(path.encoder.0.is_empty(), "a blank picture was encoded");
        path.capture.0 = Some(vec![200; 8 * 8 * 4]);
        assert!(path.update().unwrap().is_some());
        path.encode(&[], 1, hint, &mut |_| Ok(())).unwrap();
        assert_eq!(path.encoder.0.len(), 1);
    }
}

/// Bounded model checks, run with `cargo kani -p opr-engine` (docs/dev/PROGRESS.md, "Formal checks").
#[cfg(kani)]
mod proofs {
    use super::*;
    use crate::frame::Image;
    use std::sync::Arc;

    /// A sprite of up to 3 x 3 pixels at any position (a whole `Layer` has an owned buffer, so its size is bounded).
    fn any_layer() -> Layer {
        let (w, h): (u32, u32) = (kani::any(), kani::any());
        kani::assume(w <= 3 && h <= 3);
        Layer { image: Arc::new(Image { w, h, data: vec![0; 36] }), x: kani::any(), y: kani::any() }
    }

    /// For any even picture the patch is even-aligned, lies inside it, covers every visible pixel of the
    /// layer, and is absent only when nothing of the layer is visible. `blend_planes` indexes the planes with it.
    #[kani::proof]
    #[kani::unwind(40)]
    fn patch_is_even_inside_the_picture_and_covers_the_layer() {
        let (w, h): (u32, u32) = (kani::any(), kani::any());
        kani::assume(w >= 2 && h >= 2 && w % 2 == 0 && h % 2 == 0 && w <= i32::MAX as u32 && h <= i32::MAX as u32);
        let layer = any_layer();
        let (iw, ih) = (layer.image.w as i64, layer.image.h as i64);
        let seen_x = (layer.x as i64).max(0)..(layer.x as i64 + iw).min(w as i64);
        let seen_y = (layer.y as i64).max(0)..(layer.y as i64 + ih).min(h as i64);
        match patch(&layer, w, h) {
            None => assert!(seen_x.is_empty() || seen_y.is_empty()),
            Some(r) => {
                let (x1, y1) = (r.x as i64 + r.w as i64, r.y as i64 + r.h as i64);
                assert!(r.x >= 0 && r.y >= 0 && r.w > 0 && r.h > 0);
                assert!(r.x % 2 == 0 && r.y % 2 == 0 && r.h % 2 == 0);
                assert!(x1 <= w as i64 && y1 <= h as i64);
                assert!(!seen_x.is_empty() && !seen_y.is_empty());
                assert!(r.x as i64 <= seen_x.start && x1 >= seen_x.end);
                assert!(r.y as i64 <= seen_y.start && y1 >= seen_y.end);
            }
        }
    }
}
