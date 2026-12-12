//! Tiny software 2D toolkit: images, clipped canvas, glyph cache, hashing and noise.
use fontdue::{Font, FontSettings};
use std::collections::HashMap;

pub type Rgb = [u8; 3];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }
    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }
    pub fn union(self, o: Rect) -> Rect {
        if self.is_empty() {
            return o;
        }
        if o.is_empty() {
            return self;
        }
        let x0 = self.x.min(o.x);
        let y0 = self.y.min(o.y);
        let x1 = (self.x + self.w).max(o.x + o.w);
        let y1 = (self.y + self.h).max(o.y + o.h);
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }
    pub fn clip(self, w: i32, h: i32) -> Rect {
        let x0 = self.x.max(0);
        let y0 = self.y.max(0);
        let x1 = (self.x + self.w).min(w);
        let y1 = (self.y + self.h).min(h);
        Rect::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
    }
    pub fn inflate(self, d: i32) -> Rect {
        Rect::new(self.x - d, self.y - d, self.w + 2 * d, self.h + 2 * d)
    }
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
}

// ---------- deterministic hashing / noise ----------
pub fn splitmix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}
pub fn hash2(a: u64, b: u64) -> u64 {
    splitmix(a ^ splitmix(b.wrapping_add(0x1234_5678_9ABC_DEF1)))
}
/// uniform [0,1)
pub fn hf(a: u64, b: u64) -> f32 {
    (hash2(a, b) >> 40) as f32 / 16_777_216.0
}
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
pub fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
/// ease in-out (smootherstep)
pub fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}
pub fn ease_out(t: f32) -> f32 {
    let t = 1.0 - t.clamp(0.0, 1.0);
    1.0 - t * t * t
}
pub fn vnoise(seed: u64, x: f32, y: f32) -> f32 {
    let (xi, yi) = (x.floor(), y.floor());
    let (fx, fy) = (smooth(x - xi), smooth(y - yi));
    let g = |dx: i32, dy: i32| hf(seed, ((xi as i32 + dx) as u32 as u64) << 32 | (yi as i32 + dy) as u32 as u64);
    lerp(lerp(g(0, 0), g(1, 0), fx), lerp(g(0, 1), g(1, 1), fx), fy)
}
pub fn fbm(seed: u64, x: f32, y: f32, oct: u32) -> f32 {
    let (mut a, mut f, mut s, mut n) = (0.5, 1.0, 0.0, 0.0);
    for o in 0..oct {
        s += a * vnoise(seed.wrapping_add(o as u64 * 77), x * f, y * f);
        n += a;
        a *= 0.5;
        f *= 2.0;
    }
    s / n
}
pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = splitmix(self.0);
        self.0
    }
    pub fn f(&mut self) -> f32 {
        (self.next() >> 40) as f32 / 16_777_216.0
    }
    pub fn range(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    pub fn pick<'a, T>(&mut self, v: &'a [T]) -> &'a T {
        &v[self.range(v.len())]
    }
}

// ---------- images ----------
#[derive(Clone)]
pub struct Img {
    pub w: i32,
    pub h: i32,
    /// BGRA
    pub d: Vec<u8>,
}
impl Img {
    pub fn new(w: i32, h: i32, c: Rgb) -> Img {
        let mut d = vec![255u8; (w * h * 4) as usize];
        for p in d.chunks_exact_mut(4) {
            p[0] = c[2];
            p[1] = c[1];
            p[2] = c[0];
        }
        Img { w, h, d }
    }
    pub fn transparent(w: i32, h: i32) -> Img {
        Img { w, h, d: vec![0u8; (w * h * 4) as usize] }
    }
    pub fn cv(&mut self) -> Canvas<'_> {
        let (w, h) = (self.w, self.h);
        Canvas { d: &mut self.d, stride: (w * 4) as usize, w, h }
    }
    pub fn px(&self, x: i32, y: i32) -> [u8; 4] {
        let o = ((y * self.w + x) * 4) as usize;
        [self.d[o], self.d[o + 1], self.d[o + 2], self.d[o + 3]]
    }
}

pub struct Canvas<'a> {
    pub d: &'a mut [u8],
    pub stride: usize,
    pub w: i32,
    pub h: i32,
}

#[inline]
fn mix(dst: u8, src: u8, a: u32) -> u8 {
    ((dst as u32 * (255 - a) + src as u32 * a + 127) / 255) as u8
}

impl<'a> Canvas<'a> {
    pub fn fill(&mut self, r: Rect, c: Rgb) {
        let r = r.clip(self.w, self.h);
        if r.is_empty() {
            return;
        }
        let px = [c[2], c[1], c[0], 255];
        for y in r.y..r.y + r.h {
            let o = y as usize * self.stride + r.x as usize * 4;
            for p in self.d[o..o + r.w as usize * 4].chunks_exact_mut(4) {
                p.copy_from_slice(&px);
            }
        }
    }
    pub fn fill_a(&mut self, r: Rect, c: Rgb, a: u8) {
        let r = r.clip(self.w, self.h);
        let a = a as u32;
        for y in r.y..r.y + r.h {
            let o = y as usize * self.stride + r.x as usize * 4;
            for p in self.d[o..o + r.w as usize * 4].chunks_exact_mut(4) {
                p[0] = mix(p[0], c[2], a);
                p[1] = mix(p[1], c[1], a);
                p[2] = mix(p[2], c[0], a);
            }
        }
    }
    pub fn frame(&mut self, r: Rect, t: i32, c: Rgb) {
        self.fill(Rect::new(r.x, r.y, r.w, t), c);
        self.fill(Rect::new(r.x, r.y + r.h - t, r.w, t), c);
        self.fill(Rect::new(r.x, r.y, t, r.h), c);
        self.fill(Rect::new(r.x + r.w - t, r.y, t, r.h), c);
    }
    pub fn vgrad(&mut self, r: Rect, c0: Rgb, c1: Rgb) {
        for i in 0..r.h {
            let t = i as f32 / (r.h - 1).max(1) as f32;
            let c = [0, 1, 2].map(|k| lerp(c0[k] as f32, c1[k] as f32, t) as u8);
            self.fill(Rect::new(r.x, r.y + i, r.w, 1), c);
        }
    }
    /// Opaque copy of src rect sr to (dx,dy), clipped.
    pub fn blit(&mut self, src: &Img, sr: Rect, dx: i32, dy: i32) {
        let mut sr = sr.clip(src.w, src.h);
        let (mut dx, mut dy) = (dx + (sr.x - sr.x), dy);
        // clip against destination
        if dx < 0 {
            sr.x -= dx;
            sr.w += dx;
            dx = 0;
        }
        if dy < 0 {
            sr.y -= dy;
            sr.h += dy;
            dy = 0;
        }
        sr.w = sr.w.min(self.w - dx);
        sr.h = sr.h.min(self.h - dy);
        if sr.w <= 0 || sr.h <= 0 {
            return;
        }
        let n = sr.w as usize * 4;
        for r in 0..sr.h {
            let so = ((sr.y + r) * src.w + sr.x) as usize * 4;
            let o = (dy + r) as usize * self.stride + dx as usize * 4;
            self.d[o..o + n].copy_from_slice(&src.d[so..so + n]);
        }
    }
    /// Alpha blit using src alpha, optionally scaled by extra (0..255).
    pub fn blit_a(&mut self, src: &Img, dx: i32, dy: i32, extra: u32) {
        for sy in 0..src.h {
            let y = dy + sy;
            if y < 0 || y >= self.h {
                continue;
            }
            for sx in 0..src.w {
                let x = dx + sx;
                if x < 0 || x >= self.w {
                    continue;
                }
                let so = ((sy * src.w + sx) * 4) as usize;
                let a = src.d[so + 3] as u32 * extra / 255;
                if a == 0 {
                    continue;
                }
                let o = y as usize * self.stride + x as usize * 4;
                for k in 0..3 {
                    self.d[o + k] = mix(self.d[o + k], src.d[so + k], a);
                }
            }
        }
    }
    pub fn text(&mut self, f: &Face, x: i32, base: i32, s: &str, c: Rgb) -> i32 {
        let mut pen = x;
        for ch in s.chars() {
            if let Some(g) = f.glyph(ch) {
                self.glyph(g, pen, base, c);
                pen += g.adv;
            }
        }
        pen - x
    }
    #[inline]
    pub fn glyph(&mut self, g: &Glyph, pen: i32, base: i32, c: Rgb) {
        let gx = pen + g.xmin;
        let gy = base - g.ymin - g.h;
        for r in 0..g.h {
            let y = gy + r;
            if y < 0 || y >= self.h {
                continue;
            }
            let row = &g.cov[(r * g.w) as usize..((r + 1) * g.w) as usize];
            for (i, &a) in row.iter().enumerate() {
                if a == 0 {
                    continue;
                }
                let x = gx + i as i32;
                if x < 0 || x >= self.w {
                    continue;
                }
                let o = y as usize * self.stride + x as usize * 4;
                let a = a as u32;
                self.d[o] = mix(self.d[o], c[2], a);
                self.d[o + 1] = mix(self.d[o + 1], c[1], a);
                self.d[o + 2] = mix(self.d[o + 2], c[0], a);
            }
        }
    }
    /// Anti-aliased rounded rect.
    pub fn rrect(&mut self, r: Rect, rad: i32, c: Rgb) {
        let rad = rad.min(r.w / 2).min(r.h / 2).max(0);
        self.fill(Rect::new(r.x + rad, r.y, r.w - 2 * rad, r.h), c);
        self.fill(Rect::new(r.x, r.y + rad, rad, r.h - 2 * rad), c);
        self.fill(Rect::new(r.x + r.w - rad, r.y + rad, rad, r.h - 2 * rad), c);
        for (cx, cy, sx, sy) in [(r.x + rad, r.y + rad, -1, -1), (r.x + r.w - rad, r.y + rad, 1, -1), (r.x + rad, r.y + r.h - rad, -1, 1), (r.x + r.w - rad, r.y + r.h - rad, 1, 1)] {
            for j in 0..rad {
                for i in 0..rad {
                    let px = if sx < 0 { cx - 1 - i } else { cx + i };
                    let py = if sy < 0 { cy - 1 - j } else { cy + j };
                    let d = ((i as f32 + 0.5).powi(2) + (j as f32 + 0.5).powi(2)).sqrt();
                    let a = ((rad as f32 - d + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
                    self.fill_a(Rect::new(px, py, 1, 1), c, a);
                }
            }
        }
    }
    pub fn circle(&mut self, cx: f32, cy: f32, rad: f32, c: Rgb) {
        let r = Rect::new((cx - rad - 1.0) as i32, (cy - rad - 1.0) as i32, (2.0 * rad + 3.0) as i32, (2.0 * rad + 3.0) as i32).clip(self.w, self.h);
        for y in r.y..r.y + r.h {
            for x in r.x..r.x + r.w {
                let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
                let a = ((rad - d + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
                if a > 0 {
                    self.fill_a(Rect::new(x, y, 1, 1), c, a);
                }
            }
        }
    }
    pub fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, th: f32, c: Rgb) {
        let r = Rect::new(x0.min(x1) as i32 - th as i32 - 2, y0.min(y1) as i32 - th as i32 - 2, (x1 - x0).abs() as i32 + 2 * th as i32 + 5, (y1 - y0).abs() as i32 + 2 * th as i32 + 5).clip(self.w, self.h);
        let (dx, dy) = (x1 - x0, y1 - y0);
        let l2 = (dx * dx + dy * dy).max(1e-6);
        for y in r.y..r.y + r.h {
            for x in r.x..r.x + r.w {
                let (px, py) = (x as f32 + 0.5 - x0, y as f32 + 0.5 - y0);
                let t = ((px * dx + py * dy) / l2).clamp(0.0, 1.0);
                let d = ((px - t * dx).powi(2) + (py - t * dy).powi(2)).sqrt();
                let a = ((th * 0.5 - d + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
                if a > 0 {
                    self.fill_a(Rect::new(x, y, 1, 1), c, a);
                }
            }
        }
    }
}

// ---------- fonts ----------
pub struct Glyph {
    pub w: i32,
    pub h: i32,
    pub xmin: i32,
    pub ymin: i32,
    pub adv: i32,
    pub cov: Vec<u8>,
}
pub struct Face {
    ascii: Vec<Option<Glyph>>,
    other: HashMap<char, Glyph>,
    pub px: f32,
    pub ascent: i32,
    pub line_h: i32,
}
impl Face {
    pub fn new(ttf: &[u8], px: f32) -> Face {
        let font = Font::from_bytes(ttf, FontSettings::default()).expect("font");
        let mk = |c: char| {
            let (m, cov) = font.rasterize(c, px);
            Glyph { w: m.width as i32, h: m.height as i32, xmin: m.xmin, ymin: m.ymin, adv: m.advance_width.round() as i32, cov }
        };
        let ascii = (0u8..128).map(|c| if c >= 32 { Some(mk(c as char)) } else { None }).collect();
        let other = "\u{2022}\u{2192}\u{2713}\u{00b7}\u{00e9}".chars().map(|c| (c, mk(c))).collect();
        let lm = font.horizontal_line_metrics(px).expect("line metrics");
        Face { ascii, other, px, ascent: lm.ascent.round() as i32, line_h: (lm.ascent - lm.descent + lm.line_gap).round() as i32 }
    }
    pub fn glyph(&self, c: char) -> Option<&Glyph> {
        if (c as u32) < 128 {
            self.ascii[c as usize].as_ref()
        } else {
            self.other.get(&c)
        }
    }
    pub fn width(&self, s: &str) -> i32 {
        s.chars().filter_map(|c| self.glyph(c)).map(|g| g.adv).sum()
    }
    pub fn adv(&self) -> i32 {
        self.glyph('0').map(|g| g.adv).unwrap_or(8)
    }
    pub fn wrap(&self, text: &str, max_w: i32) -> Vec<String> {
        let mut lines = vec![];
        let mut cur = String::new();
        for w in text.split_whitespace() {
            let t = if cur.is_empty() { w.to_string() } else { format!("{cur} {w}") };
            if self.width(&t) > max_w && !cur.is_empty() {
                lines.push(std::mem::take(&mut cur));
                cur = w.to_string();
            } else {
                cur = t;
            }
        }
        if !cur.is_empty() {
            lines.push(cur);
        }
        lines
    }
}

// ---------- procedural content ----------
pub const WORDS: &[&str] = &[
    "the", "recorder", "captures", "every", "frame", "of", "your", "screen", "and", "saves", "it", "locally", "without", "accounts", "or", "network", "access", "quality", "depends", "on", "motion", "text", "stays", "sharp", "when", "nothing", "moves", "audio", "from", "microphone", "and", "speakers", "is", "mixed", "into", "one", "track", "settings", "are", "simple", "compact", "files", "share", "easily", "open", "source", "license", "fast", "reliable", "window", "region", "display", "camera", "overlay", "timeline", "keyboard", "shortcut", "pause", "resume", "export", "encoder", "hardware", "software", "bitrate", "keyframe", "preview", "scroll", "document", "browser", "terminal", "project", "release", "notes", "feature", "design", "memory", "thread", "buffer", "cursor", "click", "menu", "theme", "colour", "contrast", "readable", "smooth", "latency", "stream", "format", "native", "portable", "tutorial", "lesson", "demo", "meeting", "course", "student", "teacher", "report",
];
pub fn sentence(r: &mut Rng, min: usize, max: usize) -> String {
    let n = min + r.range(max - min + 1);
    let mut s = String::new();
    for i in 0..n {
        let w = *r.pick(WORDS);
        if i == 0 {
            let mut c = w.chars();
            s.push(c.next().unwrap().to_ascii_uppercase());
            s.push_str(c.as_str());
        } else {
            s.push(' ');
            s.push_str(w);
        }
    }
    s.push('.');
    s
}
pub fn paragraph(r: &mut Rng, sentences: usize) -> String {
    (0..sentences).map(|_| sentence(r, 7, 16)).collect::<Vec<_>>().join(" ")
}

/// Photo-like image: sky gradient, fbm hills, grain.
pub fn photo(w: i32, h: i32, seed: u64) -> Img {
    let mut img = Img::new(w, h, [0, 0, 0]);
    let hue = hf(seed, 1);
    for y in 0..h {
        for x in 0..w {
            let (u, v) = (x as f32 / h as f32, y as f32 / h as f32);
            let ridge = 0.55 + 0.25 * fbm(seed, u * 3.0, 0.5, 4) + 0.1 * fbm(seed + 9, u * 9.0, 2.0, 3);
            let o = ((y * w + x) * 4) as usize;
            let (r, g, b);
            if v < ridge {
                let t = v / ridge;
                r = lerp(40.0 + 80.0 * hue, 235.0, t);
                g = lerp(90.0, 190.0 + 40.0 * hue, t);
                b = lerp(190.0, 170.0, t);
            } else {
                let t = fbm(seed + 3, u * 14.0, v * 14.0, 4);
                let k = 0.35 + 0.65 * t;
                r = (60.0 + 90.0 * hue) * k;
                g = 120.0 * k + 20.0;
                b = 55.0 * k;
            }
            let n = (hf(seed ^ 0xAB, (y * w + x) as u64) - 0.5) * 14.0;
            img.d[o] = (b + n).clamp(0.0, 255.0) as u8;
            img.d[o + 1] = (g + n).clamp(0.0, 255.0) as u8;
            img.d[o + 2] = (r + n).clamp(0.0, 255.0) as u8;
        }
    }
    img
}
