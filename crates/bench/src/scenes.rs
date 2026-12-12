//! Deterministic synthetic screen-content scenes. Pure functions of (kind, w, h, seed, frame, fps).
use crate::gfx::*;

const MONO_TTF: &[u8] = include_bytes!("../assets/JetBrainsMono-Regular.ttf");
const SANS_TTF: &[u8] = include_bytes!("../assets/IBMPlexSans-Regular.ttf");
const SANS_B_TTF: &[u8] = include_bytes!("../assets/IBMPlexSans-SemiBold.ttf");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    StaticDoc,
    CodeTyping,
    Slides,
    BrowserScroll,
    Desktop,
    RapidMotion,
    WebcamOverlay,
    AvSync,
}
impl Kind {
    pub const ALL: [Kind; 8] = [Kind::StaticDoc, Kind::CodeTyping, Kind::Slides, Kind::BrowserScroll, Kind::Desktop, Kind::RapidMotion, Kind::WebcamOverlay, Kind::AvSync];
    pub fn name(self) -> &'static str {
        match self {
            Kind::StaticDoc => "staticdoc",
            Kind::CodeTyping => "codetyping",
            Kind::Slides => "slides",
            Kind::BrowserScroll => "browserscroll",
            Kind::Desktop => "desktop",
            Kind::RapidMotion => "rapidmotion",
            Kind::WebcamOverlay => "webcamoverlay",
            Kind::AvSync => "avsync",
        }
    }
    pub fn parse(s: &str) -> Option<Kind> {
        let s = s.to_ascii_lowercase().replace(['_', '-'], "");
        Kind::ALL.into_iter().find(|k| k.name() == s)
    }
}

pub(crate) trait SceneImpl: Send + Sync {
    fn render(&self, f: u64, fps: f64, cv: &mut Canvas);
    /// Rects whose pixels may differ between frame f-1 and f (f > 0).
    fn dirty(&self, f: u64, fps: f64) -> Vec<Rect>;
}

pub struct Scene {
    pub kind: Kind,
    pub w: i32,
    pub h: i32,
    pub seed: u64,
    inner: Box<dyn SceneImpl>,
}

impl Scene {
    pub fn new(kind: Kind, w: i32, h: i32, seed: u64) -> Scene {
        assert!(w >= 160 && h >= 90, "scene too small");
        let inner: Box<dyn SceneImpl> = match kind {
            Kind::StaticDoc => Box::new(StaticDoc::new(w, h, seed)),
            Kind::CodeTyping => Box::new(Editor::new(w, h, seed)),
            Kind::Slides => Box::new(Slides::new(w, h, seed)),
            Kind::BrowserScroll => Box::new(Browser::new(w, h, seed)),
            Kind::Desktop => Box::new(Desktop::new(w, h, seed)),
            Kind::RapidMotion => Box::new(Rapid::new(w, h, seed)),
            Kind::WebcamOverlay => Box::new(Webcam::new(w, h, seed)),
            Kind::AvSync => Box::new(crate::avsync::AvSync { w, h }),
        };
        Scene { kind, w, h, seed, inner }
    }
    /// Renders the whole frame (BGRA, alpha 255) into bgra with the given stride (bytes).
    pub fn render(&self, frame_index: u64, fps: f64, bgra: &mut [u8], stride: usize) {
        assert!(stride >= self.w as usize * 4 && bgra.len() >= stride * (self.h as usize - 1) + self.w as usize * 4);
        let mut cv = Canvas { d: bgra, stride, w: self.w, h: self.h };
        self.inner.render(frame_index, fps, &mut cv);
    }
    /// Changed regions versus the previous frame (frame 0: the whole frame).
    pub fn dirty(&self, frame_index: u64, fps: f64) -> Vec<Rect> {
        if frame_index == 0 {
            return vec![Rect::new(0, 0, self.w, self.h)];
        }
        self.inner.dirty(frame_index, fps).into_iter().map(|r| r.clip(self.w, self.h)).filter(|r| !r.is_empty()).collect()
    }
}

fn sc(h: i32) -> f32 {
    h as f32 / 1080.0
}
fn rgb(r: u8, g: u8, b: u8) -> Rgb {
    [r, g, b]
}
fn copy_img(cv: &mut Canvas, img: &Img) {
    cv.blit(img, Rect::new(0, 0, img.w, img.h), 0, 0);
}

// =============== code colouring + generator ===============
const KEYWORDS: &[&str] = &["fn", "let", "mut", "pub", "if", "else", "for", "in", "match", "return", "struct", "impl", "use", "while", "loop", "const", "enum", "as", "where"];
const C_DEF: Rgb = [212, 212, 212];
const C_KW: Rgb = [86, 156, 214];
const C_CTL: Rgb = [197, 134, 192];
const C_VAR: Rgb = [156, 220, 254];
const C_FN: Rgb = [220, 220, 170];
const C_TY: Rgb = [78, 201, 176];
const C_STR: Rgb = [206, 145, 120];
const C_NUM: Rgb = [181, 206, 168];
const C_CMT: Rgb = [106, 153, 85];

pub fn colorize(line: &str) -> Vec<(char, Rgb)> {
    let cs: Vec<char> = line.chars().collect();
    let mut out = Vec::with_capacity(cs.len());
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        if c == '/' && i + 1 < cs.len() && cs[i + 1] == '/' {
            out.extend(cs[i..].iter().map(|&c| (c, C_CMT)));
            break;
        } else if c == '"' {
            let mut j = i + 1;
            while j < cs.len() && cs[j] != '"' {
                j += 1;
            }
            let j = (j + 1).min(cs.len());
            out.extend(cs[i..j].iter().map(|&c| (c, C_STR)));
            i = j;
        } else if c.is_ascii_alphabetic() || c == '_' {
            let mut j = i;
            while j < cs.len() && (cs[j].is_ascii_alphanumeric() || cs[j] == '_') {
                j += 1;
            }
            let word: String = cs[i..j].iter().collect();
            let next = cs.get(j).copied().unwrap_or(' ');
            let col = if matches!(word.as_str(), "if" | "else" | "for" | "match" | "return" | "while" | "loop" | "use") {
                C_CTL
            } else if KEYWORDS.contains(&word.as_str()) {
                C_KW
            } else if next == '(' || next == '!' {
                C_FN
            } else if matches!(word.as_str(), "Some" | "None" | "Ok" | "Err") || c.is_ascii_uppercase() {
                C_TY
            } else {
                C_VAR
            };
            out.extend(cs[i..j].iter().map(|&c| (c, col)));
            i = j;
        } else if c.is_ascii_digit() {
            let mut j = i;
            while j < cs.len() && (cs[j].is_ascii_digit() || cs[j] == '.' || cs[j] == '_') {
                j += 1;
            }
            out.extend(cs[i..j].iter().map(|&c| (c, C_NUM)));
            i = j;
        } else {
            out.push((c, C_DEF));
            i += 1;
        }
    }
    out
}

const IDS: &[&str] = &["frame", "buffer", "timeline", "encoder", "packet", "stream", "region", "config", "cursor", "window", "sample", "clock", "queue", "bitrate", "keyframe", "mixer", "device", "session", "output", "chunk"];
const TYS: &[&str] = &["Frame", "Packet", "Region", "Config", "Sample", "Session", "Encoder", "Buffer", "Duration", "Timestamp"];
const METHODS: &[&str] = &["push", "write", "flush", "reserve", "encode", "poll", "submit", "resize", "clone", "lock", "next", "update"];

fn gen_stmt(r: &mut Rng, out: &mut Vec<String>, depth: usize) {
    let ind = "    ".repeat(depth);
    let (a, b, c) = (*r.pick(IDS), *r.pick(IDS), *r.pick(IDS));
    let m = *r.pick(METHODS);
    let ty = *r.pick(TYS);
    let n = [1, 2, 4, 8, 16, 30, 60, 64, 100, 256, 1024, 4096][r.range(12)];
    let sel = if depth >= 3 { r.range(4) } else { r.range(9) };
    match sel {
        0 => out.push(format!("{ind}let {a} = self.{b}.{m}({c})?;")),
        1 => out.push(format!("{ind}let mut {a}: Vec<{ty}> = Vec::with_capacity({n});")),
        2 => out.push(format!("{ind}self.{a}.{m}({b}, {n});")),
        3 => out.push(format!("{ind}// {}", sentence(r, 4, 8).to_lowercase().trim_end_matches('.'))),
        4 => {
            out.push(format!("{ind}if {a}.len() > {n} {{"));
            for _ in 0..1 + r.range(3) {
                gen_stmt(r, out, depth + 1);
            }
            out.push(format!("{ind}}}"));
        }
        5 => {
            out.push(format!("{ind}for {a} in 0..{n} {{"));
            for _ in 0..1 + r.range(3) {
                gen_stmt(r, out, depth + 1);
            }
            out.push(format!("{ind}}}"));
        }
        6 => out.push(format!("{ind}println!(\"{}: {{}}\", {a});", *r.pick(WORDS))),
        7 => {
            out.push(format!("{ind}match self.{a}.{m}() {{"));
            out.push(format!("{ind}    Some(v) => {b} += v,"));
            out.push(format!("{ind}    None => return Err(Error::{ty}),"));
            out.push(format!("{ind}}}"));
        }
        _ => out.push(format!("{ind}while let Some({a}) = {b}.pop() {{ {c}.{m}({a}); }}")),
    }
}
pub fn gen_code(seed: u64, min_lines: usize) -> Vec<String> {
    let mut r = Rng(seed ^ 0xC0DE);
    let mut out = vec![];
    while out.len() < min_lines {
        if r.range(5) == 0 {
            out.push(format!("pub struct {} {{", r.pick(TYS)));
            for _ in 0..2 + r.range(4) {
                out.push(format!("    pub {}: {},", r.pick(IDS), ["u32", "u64", "f32", "bool", "Vec<u8>", "Option<Frame>"][r.range(6)]));
            }
            out.push("}".into());
        } else {
            out.push(format!("pub fn {}_{}(&mut self, {}: {}) -> Result<{}, Error> {{", r.pick(IDS), r.pick(METHODS), r.pick(IDS), r.pick(TYS), r.pick(TYS)));
            for _ in 0..3 + r.range(6) {
                gen_stmt(&mut r, &mut out, 1);
            }
            out.push("    Ok(())".into());
            out.push("}".into());
        }
        out.push(String::new());
    }
    out
}

// =============== StaticDoc ===============
struct StaticDoc {
    img: Img,
    caret: Rect,
    blink: f64,
}
impl StaticDoc {
    fn new(w: i32, h: i32, seed: u64) -> Self {
        let s = sc(h);
        let p = |v: f32| (v * s).round() as i32;
        let mut img = Img::new(w, h, rgb(232, 234, 237));
        let sans = Face::new(SANS_TTF, 19.0 * s);
        let bold = Face::new(SANS_B_TTF, 40.0 * s);
        let b2 = Face::new(SANS_B_TTF, 25.0 * s);
        let mono = Face::new(MONO_TTF, 16.0 * s);
        let small = Face::new(SANS_TTF, 14.0 * s);
        let mut cv = img.cv();
        // toolbar
        cv.fill(Rect::new(0, 0, w, p(48.0)), rgb(255, 255, 255));
        cv.fill(Rect::new(0, p(48.0), w, 1.max(p(1.0))), rgb(218, 220, 224));
        for (i, t) in ["File", "Edit", "View", "Insert", "Format", "Tools", "Help"].iter().enumerate() {
            cv.text(&small, p(24.0) + i as i32 * p(70.0), p(30.0), t, rgb(60, 64, 67));
        }
        // paper
        let px = w / 2 - p(480.0);
        let pw = p(960.0);
        cv.fill(Rect::new(px, p(64.0), pw, h - p(64.0)), rgb(255, 255, 255));
        cv.frame(Rect::new(px, p(64.0), pw, h - p(64.0)), 1.max(p(1.0)), rgb(218, 220, 224));
        let mut r = Rng(seed ^ 0xD0C);
        let left = px + p(72.0);
        let col_w = pw - p(144.0);
        let mut y = p(150.0);
        cv.text(&bold, left, y, "Quarterly report: screen capture", rgb(32, 33, 36));
        y += p(46.0);
        cv.text(&small, left, y, "Last edited by you, 3 minutes ago", rgb(95, 99, 104));
        y += p(48.0);
        cv.text(&b2, left, y, "1. Summary", rgb(26, 115, 232));
        y += p(36.0);
        let mut last = Rect::default();
        for para in 0..3 {
            let t = paragraph(&mut r, 3);
            for line in sans.wrap(&t, col_w).iter() {
                cv.text(&sans, left, y, line, rgb(32, 33, 36));
                y += p(29.0);
                if para == 2 {
                    last = Rect::new(left + sans.width(line) + 1, y - p(29.0) - p(17.0), 1.max(p(2.0)), p(25.0));
                }
            }
            y += p(16.0);
        }
        cv.text(&b2, left, y + p(10.0), "2. Results", rgb(26, 115, 232));
        y += p(52.0);
        // table with coloured numbers
        let cols = [("Metric", 0), ("Before", 1), ("After", 2), ("Change", 3)];
        let cw = col_w / 4;
        cv.fill(Rect::new(left, y - p(24.0), col_w, p(34.0)), rgb(232, 240, 254));
        for (name, i) in cols {
            cv.text(&small, left + i * cw + p(10.0), y - p(2.0), name, rgb(32, 33, 36));
        }
        for row in 0..5 {
            y += p(34.0);
            cv.fill(Rect::new(left, y - p(24.0), col_w, 1), rgb(218, 220, 224));
            let (a, b) = (40 + (hash2(seed, row) % 50) as i32, 40 + (hash2(seed, row + 9) % 50) as i32);
            cv.text(&small, left + p(10.0), y - p(2.0), &format!("Region {}", row + 1), rgb(32, 33, 36));
            cv.text(&small, left + cw + p(10.0), y - p(2.0), &format!("{a}.{}", row), rgb(32, 33, 36));
            cv.text(&small, left + 2 * cw + p(10.0), y - p(2.0), &format!("{b}.{}", row * 3 % 10), rgb(32, 33, 36));
            let col = if b >= a { rgb(13, 128, 56) } else { rgb(197, 34, 31) };
            cv.text(&small, left + 3 * cw + p(10.0), y - p(2.0), &format!("{:+}%", b - a), col);
        }
        y += p(60.0);
        // code box
        cv.fill(Rect::new(left, y - p(20.0), col_w, p(86.0)), rgb(241, 243, 244));
        for (i, l) in ["fn main() {", "    println!(\"hello, world: {}\", 42);", "}"].iter().enumerate() {
            let mut x = left + p(14.0);
            for (ch, c) in colorize(l) {
                let c = if c == C_DEF { rgb(32, 33, 36) } else { [(c[0] as f32 * 0.6) as u8, (c[1] as f32 * 0.6) as u8, (c[2] as f32 * 0.6) as u8] };
                x += cv.text(&mono, x, y + i as i32 * p(24.0), &ch.to_string(), c);
            }
        }
        StaticDoc { img, caret: last, blink: 0.53 }
    }
}
impl StaticDoc {
    fn on(&self, f: u64, fps: f64) -> bool {
        ((f as f64 / fps / self.blink) as u64) % 2 == 0
    }
}
impl SceneImpl for StaticDoc {
    fn render(&self, f: u64, fps: f64, cv: &mut Canvas) {
        copy_img(cv, &self.img);
        if self.on(f, fps) {
            cv.fill(self.caret, rgb(0, 0, 0));
        }
    }
    fn dirty(&self, f: u64, fps: f64) -> Vec<Rect> {
        if self.on(f, fps) != self.on(f - 1, fps) { vec![self.caret] } else { vec![] }
    }
}

// =============== Editor (CodeTyping) ===============
#[derive(PartialEq, Clone, Copy, Debug)]
struct EdState {
    units: usize,
    top: usize,
    caret: bool,
}
struct Editor {
    w: i32,
    h: i32,
    bg: Img,
    mono: Face,
    ui: Face,
    lines: Vec<Vec<(char, Rgb)>>,
    pre: usize,
    /// cumulative units at end of line (for typed lines only: line pre+i)
    line_end_units: Vec<usize>,
    times: Vec<f64>,
    gutter_x: i32,
    code_x: i32,
    code_y: i32,
    line_h: i32,
    vis: usize,
    status_h: i32,
}
impl Editor {
    fn new(w: i32, h: i32, seed: u64) -> Self {
        let s = sc(h);
        let p = |v: f32| (v * s).round() as i32;
        let mono = Face::new(MONO_TTF, 17.0 * s);
        let ui = Face::new(SANS_TTF, 14.0 * s);
        let mut bg = Img::new(w, h, rgb(30, 30, 30));
        let status_h = p(26.0);
        let side = p(48.0);
        let tree_w = p(250.0);
        {
            let mut cv = bg.cv();
            cv.fill(Rect::new(0, 0, w, p(32.0)), rgb(50, 50, 51));
            let title = "main.rs - opr-recorder - Code Editor";
            cv.text(&ui, (w - ui.width(title)) / 2, p(21.0), title, rgb(204, 204, 204));
            for i in 0..3 {
                cv.frame(Rect::new(w - p(40.0) * (i + 1) + p(14.0), p(10.0), p(11.0), p(11.0)), 1, rgb(204, 204, 204));
            }
            cv.fill(Rect::new(0, p(32.0), side, h - p(32.0)), rgb(51, 51, 51));
            for i in 0..5 {
                cv.rrect(Rect::new(p(14.0), p(52.0) + i * p(52.0), p(22.0), p(22.0)), p(4.0), if i == 0 { rgb(255, 255, 255) } else { rgb(133, 133, 133) });
            }
            cv.fill(Rect::new(side, p(32.0), tree_w, h - p(32.0)), rgb(37, 37, 38));
            cv.text(&ui, side + p(20.0), p(58.0), "EXPLORER", rgb(187, 187, 187));
            let files = ["v opr-recorder", "   v src", "        main.rs", "        lib.rs", "        timeline.rs", "        encoder.rs", "        mixer.rs", "   v tests", "        smoke.rs", "     Cargo.toml", "     README.md"];
            for (i, f) in files.iter().enumerate() {
                let col = if *f == "        main.rs" { rgb(255, 255, 255) } else { rgb(204, 204, 204) };
                if *f == "        main.rs" {
                    cv.fill(Rect::new(side, p(80.0) + i as i32 * p(24.0) - p(17.0), tree_w, p(24.0)), rgb(55, 55, 61));
                }
                cv.text(&ui, side + p(14.0), p(80.0) + i as i32 * p(24.0), f, col);
            }
            let ex = side + tree_w;
            cv.fill(Rect::new(ex, p(32.0), w - ex, p(36.0)), rgb(37, 37, 38));
            for (i, t) in ["main.rs", "lib.rs", "timeline.rs"].iter().enumerate() {
                let r = Rect::new(ex + i as i32 * p(150.0), p(32.0), p(150.0), p(36.0));
                if i == 0 {
                    cv.fill(r, rgb(30, 30, 30));
                    cv.fill(Rect::new(r.x, r.y, r.w, p(2.0)), rgb(0, 122, 204));
                }
                cv.text(&ui, r.x + p(16.0), r.y + p(23.0), t, if i == 0 { rgb(255, 255, 255) } else { rgb(150, 150, 150) });
            }
            cv.text(&ui, ex + p(80.0), p(84.0), "src > main.rs > session_encode", rgb(150, 150, 150));
            cv.fill(Rect::new(0, h - status_h, w, status_h), rgb(0, 122, 204));
            cv.text(&ui, p(14.0), h - p(8.0), "main*   0 errors   0 warnings", rgb(255, 255, 255));
        }
        let line_h = p(24.0);
        let code_y = p(112.0);
        let gutter_x = side + tree_w;
        let code_x = gutter_x + p(78.0);
        let vis = ((h - status_h - code_y) / line_h) as usize;
        let src = gen_code(seed, 400);
        let pre = 22usize;
        let lines: Vec<Vec<(char, Rgb)>> = src.iter().map(|l| colorize(l)).collect();
        // typing schedule over typed lines
        let mut r = Rng(seed ^ 0x717E);
        let mut times = vec![];
        let mut line_end_units = vec![];
        let mut t = 0.8;
        let mut units = 0usize;
        let mut since_think = 0;
        for li in pre..lines.len() {
            let content: String = lines[li].iter().map(|c| c.0).collect::<String>();
            let content_len = content.trim_start().chars().count();
            for _ in 0..content_len + 1 {
                // fast typist ~8 cps with jitter
                let mut dt = 0.07 + 0.11 * r.f() as f64;
                since_think += 1;
                if since_think > 25 + r.range(50) {
                    dt += 0.8 + 2.4 * r.f() as f64;
                    since_think = 0;
                }
                t += dt;
                times.push(t);
                units += 1;
            }
            t += 0.15 + 0.5 * r.f() as f64; // pause after enter
            line_end_units.push(units);
            if t > 1500.0 {
                break;
            }
        }
        Editor { w, h, bg, mono, ui, lines, pre, line_end_units, times, gutter_x, code_x, code_y, line_h, vis, status_h }
    }
    /// (typed line offset, col units within the line)
    fn locate(&self, units: usize) -> (usize, usize) {
        let li = self.line_end_units.partition_point(|&e| e <= units);
        let li = li.min(self.line_end_units.len() - 1);
        let start = if li == 0 { 0 } else { self.line_end_units[li - 1] };
        (li, units - start)
    }
    fn state(&self, f: u64, fps: f64) -> EdState {
        let t = f as f64 / fps;
        let units = self.times.partition_point(|&x| x <= t);
        let last = if units == 0 { 0.0 } else { self.times[units - 1] };
        let caret = if t - last < 0.6 { true } else { (((t - last - 0.6) / 0.53) as u64) % 2 == 1 };
        let (li, _) = self.locate(units);
        let cur = self.pre + li;
        let top = (cur + 1).saturating_sub(self.vis.saturating_sub(2));
        EdState { units, top, caret }
    }
    fn row_rect(&self, line: usize, top: usize) -> Rect {
        Rect::new(self.gutter_x, self.code_y + (line.saturating_sub(top)) as i32 * self.line_h - self.line_h + self.line_h / 4, self.w - self.gutter_x, self.line_h)
    }
    fn caret_rect(&self, st: &EdState) -> Rect {
        let (li, col) = self.locate(st.units);
        let cur = self.pre + li;
        let indent = self.lines[cur].iter().take_while(|c| c.0 == ' ').count();
        let x = self.code_x + (indent + col.min(self.lines[cur].len() - indent)) as i32 * self.mono.adv();
        let y = self.code_y + (cur - st.top) as i32 * self.line_h - self.line_h + self.line_h / 4;
        Rect::new(x, y, 2.max(self.line_h / 12), self.line_h)
    }
    fn draw(&self, st: &EdState, cv: &mut Canvas) {
        copy_img(cv, &self.bg);
        let (li, col) = self.locate(st.units);
        let cur = self.pre + li;
        let adv = self.mono.adv();
        cv.fill(self.row_rect(cur, st.top), rgb(40, 40, 40));
        for line in st.top..=cur {
            let base = self.code_y + (line - st.top) as i32 * self.line_h;
            let num = format!("{}", line + 1);
            let c = if line == cur { rgb(200, 200, 200) } else { rgb(110, 118, 129) };
            cv.text(&self.mono, self.code_x - self.mono.adv() * 3 - num.len() as i32 * adv, base, &num, c);
            let l = &self.lines[line];
            let indent = l.iter().take_while(|c| c.0 == ' ').count();
            let shown = if line == cur { indent + col.min(l.len() - indent) } else { l.len() };
            for (i, (ch, c)) in l.iter().take(shown).enumerate() {
                if *ch != ' ' {
                    if let Some(g) = self.mono.glyph(*ch) {
                        cv.glyph(g, self.code_x + i as i32 * adv, base, *c);
                    }
                }
            }
        }
        if st.caret {
            cv.fill(self.caret_rect(st), rgb(174, 175, 174));
        }
        let (ln, cl) = (cur + 1, col + 1 + self.lines[cur].iter().take_while(|c| c.0 == ' ').count());
        cv.text(&self.ui, self.w - self.ui.px as i32 * 22, self.h - self.status_h / 3, &format!("Ln {ln}, Col {cl}   Spaces: 4   UTF-8   Rust"), rgb(255, 255, 255));
    }
}
impl SceneImpl for Editor {
    fn render(&self, f: u64, fps: f64, cv: &mut Canvas) {
        self.draw(&self.state(f, fps), cv);
    }
    fn dirty(&self, f: u64, fps: f64) -> Vec<Rect> {
        let (a, b) = (self.state(f - 1, fps), self.state(f, fps));
        if a == b {
            return vec![];
        }
        let status = Rect::new(self.w / 2, self.h - self.status_h, self.w / 2, self.status_h);
        let mut v = vec![];
        if a.top != b.top {
            v.push(Rect::new(self.gutter_x, self.code_y - self.line_h, self.w - self.gutter_x, self.vis as i32 * self.line_h + self.line_h));
            v.push(status);
            return v;
        }
        if a.units != b.units {
            let (la, _) = self.locate(a.units);
            let (lb, _) = self.locate(b.units);
            v.push(self.row_rect(self.pre + la, a.top).union(self.row_rect(self.pre + lb, b.top)));
            v.push(status);
        } else {
            v.push(self.caret_rect(&a));
        }
        v
    }
}

// =============== Slides ===============
struct Slides {
    slides: Vec<Img>,
    cuts: Vec<f64>,
    fade_len: f64,
    fade_cut: usize,
}
impl Slides {
    fn new(w: i32, h: i32, seed: u64) -> Self {
        let s = sc(h);
        let p = |v: f32| (v * s).round() as i32;
        let title = Face::new(SANS_B_TTF, 64.0 * s);
        let big = Face::new(SANS_B_TTF, 96.0 * s);
        let body = Face::new(SANS_TTF, 34.0 * s);
        let small = Face::new(SANS_TTF, 24.0 * s);
        let mono = Face::new(MONO_TTF, 26.0 * s);
        let mut slides = vec![];
        let accent = [rgb(26, 115, 232), rgb(217, 48, 37), rgb(24, 128, 56), rgb(249, 171, 0), rgb(142, 36, 170), rgb(0, 150, 136)];
        // 0 title
        let mut a = Img::new(w, h, rgb(0, 0, 0));
        {
            let mut cv = a.cv();
            cv.vgrad(Rect::new(0, 0, w, h), rgb(20, 40, 120), rgb(120, 40, 160));
            cv.text(&big, p(120.0), p(480.0), "Record your screen", rgb(255, 255, 255));
            cv.text(&body, p(124.0), p(560.0), "No accounts. No watermark. No network.", rgb(220, 225, 255));
            cv.rrect(Rect::new(p(124.0), p(640.0), p(260.0), p(64.0)), p(12.0), rgb(255, 255, 255));
            cv.text(&body, p(160.0), p(684.0), "Download", rgb(20, 40, 120));
        }
        slides.push(a);
        // 1 bullets + photo
        let mut a = Img::new(w, h, rgb(255, 255, 255));
        {
            let mut cv = a.cv();
            cv.text(&title, p(100.0), p(160.0), "What you get", rgb(26, 60, 140));
            for (i, t) in ["Screen, window or region capture", "Webcam overlay and system audio", "Hardware or software encoding", "Compact MP4 files, ready to share", "Open source, MIT or Apache-2.0"].iter().enumerate() {
                let y = p(280.0) + i as i32 * p(90.0);
                cv.circle(p(120.0) as f32, (y - p(12.0)) as f32, p(9.0) as f32, accent[i]);
                cv.text(&body, p(160.0), y, t, rgb(32, 33, 36));
            }
            let ph = photo(p(640.0), p(480.0), seed ^ 5);
            cv.blit(&ph, Rect::new(0, 0, ph.w, ph.h), w - p(760.0), p(260.0));
            cv.frame(Rect::new(w - p(762.0), p(258.0), ph.w + 4, ph.h + 4), 2.max(p(2.0)), rgb(60, 64, 67));
            cv.text(&small, w - p(760.0), p(790.0), "Figure 1. Region capture at 4K", rgb(95, 99, 104));
        }
        slides.push(a);
        // 2 code
        let mut a = Img::new(w, h, rgb(30, 30, 30));
        {
            let mut cv = a.cv();
            cv.text(&title, p(100.0), p(150.0), "A tiny API", rgb(255, 255, 255));
            let code = ["let mut rec = Recorder::new(config)?;", "rec.start()?;", "// capture runs on its own thread", "while rec.elapsed() < 30.0 {", "    rec.poll()?;", "}", "let file = rec.finish(\"demo.mp4\")?;", "println!(\"saved {} bytes\", file.size());"];
            for (i, l) in code.iter().enumerate() {
                let mut x = p(120.0);
                let y = p(260.0) + i as i32 * p(46.0);
                for (ch, c) in colorize(l) {
                    x += cv.text(&mono, x, y, &ch.to_string(), c);
                }
            }
            for i in 0..3 {
                cv.rrect(Rect::new(p(1200.0), p(260.0) + i * p(150.0), p(560.0), p(120.0)), p(14.0), accent[i as usize]);
                cv.text(&body, p(1230.0), p(330.0) + i * p(150.0), ["Fast start", "Small files", "Sharp text"][i as usize], rgb(255, 255, 255));
            }
        }
        slides.push(a);
        // 3 bar chart
        let mut a = Img::new(w, h, rgb(250, 250, 250));
        {
            let mut cv = a.cv();
            cv.text(&title, p(100.0), p(150.0), "Bitrate by encoder (Mbit/s)", rgb(32, 33, 36));
            let (x0, y0, cw, ch) = (p(180.0), p(280.0), p(1500.0), p(560.0));
            for g in 0..=5 {
                let y = y0 + ch - g * ch / 5;
                cv.fill(Rect::new(x0, y, cw, 1.max(p(1.0))), rgb(218, 220, 224));
                cv.text(&small, x0 - p(70.0), y + p(8.0), &format!("{}", g * 4), rgb(95, 99, 104));
            }
            for i in 0..6 {
                let v = 0.25 + 0.7 * hf(seed, 40 + i as u64);
                let bh = (v * ch as f32) as i32;
                let bw = p(150.0);
                let bx = x0 + p(50.0) + i * (cw - p(100.0)) / 6;
                cv.fill(Rect::new(bx, y0 + ch - bh, bw, bh), accent[i as usize]);
                cv.text(&small, bx + p(10.0), y0 + ch + p(36.0), ["x264", "NVENC", "AMF", "MF", "AV1", "VP9"][i as usize], rgb(60, 64, 67));
                cv.text(&small, bx + p(30.0), y0 + ch - bh - p(10.0), &format!("{:.1}", v * 20.0), rgb(32, 33, 36));
            }
        }
        slides.push(a);
        // 4 diagram
        let mut a = Img::new(w, h, rgb(255, 255, 255));
        {
            let mut cv = a.cv();
            cv.text(&title, p(100.0), p(150.0), "Pipeline", rgb(32, 33, 36));
            for (i, t) in ["Capture", "Compose", "Encode", "Mux"].iter().enumerate() {
                let x = p(120.0) + i as i32 * p(440.0);
                cv.rrect(Rect::new(x, p(400.0), p(300.0), p(150.0)), p(18.0), accent[i]);
                cv.text(&body, x + p(60.0), p(490.0), t, rgb(255, 255, 255));
                if i < 3 {
                    cv.line((x + p(310.0)) as f32, p(475.0) as f32, (x + p(430.0)) as f32, p(475.0) as f32, p(5.0) as f32, rgb(60, 64, 67));
                    cv.line((x + p(412.0)) as f32, p(458.0) as f32, (x + p(432.0)) as f32, p(475.0) as f32, p(5.0) as f32, rgb(60, 64, 67));
                    cv.line((x + p(412.0)) as f32, p(492.0) as f32, (x + p(432.0)) as f32, p(475.0) as f32, p(5.0) as f32, rgb(60, 64, 67));
                }
                cv.text(&small, x + p(10.0), p(600.0), ["WGC / DXGI", "CPU NV12", "H.264 CQP", "fMP4"][i], rgb(95, 99, 104));
            }
        }
        slides.push(a);
        // 5 table
        let mut a = Img::new(w, h, rgb(255, 255, 255));
        {
            let mut cv = a.cv();
            cv.text(&title, p(100.0), p(150.0), "Test matrix", rgb(32, 33, 36));
            let cw = p(380.0);
            for r in 0..7 {
                let y = p(240.0) + r * p(80.0);
                if r == 0 {
                    cv.fill(Rect::new(p(100.0), y, 4 * cw, p(70.0)), rgb(26, 115, 232));
                } else if r % 2 == 0 {
                    cv.fill(Rect::new(p(100.0), y, 4 * cw, p(70.0)), rgb(241, 243, 244));
                }
                for c in 0..4 {
                    let x = p(120.0) + c * cw;
                    let (t, col) = if r == 0 {
                        (["Case", "Windows", "macOS", "Linux"][c as usize].to_string(), rgb(255, 255, 255))
                    } else if c == 0 {
                        (format!("Scenario {r}"), rgb(32, 33, 36))
                    } else if hash2(seed, (r * 4 + c) as u64) % 5 == 0 {
                        ("FAIL".to_string(), rgb(197, 34, 31))
                    } else {
                        ("OK".to_string(), rgb(13, 128, 56))
                    };
                    cv.text(&body, x, y + p(48.0), &t, col);
                }
            }
        }
        slides.push(a);
        // cuts
        let mut cuts = vec![0.0];
        for i in 0..400u64 {
            let last = *cuts.last().unwrap();
            cuts.push(last + 4.5 + hf(seed, 100 + i) as f64);
        }
        Slides { slides, cuts, fade_len: 0.9, fade_cut: 2 }
    }
    /// (current slide, previous slide, blend 0..=255)
    fn key(&self, f: u64, fps: f64) -> (usize, usize, u32) {
        let t = f as f64 / fps;
        let k = self.cuts.partition_point(|&c| c <= t) - 1;
        let cur = k % 6;
        if k == self.fade_cut && t < self.cuts[k] + self.fade_len {
            let u = ((t - self.cuts[k]) / self.fade_len) as f32;
            return (cur, (k - 1) % 6, (ease(u) * 255.0) as u32);
        }
        (cur, cur, 255)
    }
}
impl SceneImpl for Slides {
    fn render(&self, f: u64, fps: f64, cv: &mut Canvas) {
        let (c, p, b) = self.key(f, fps);
        if b >= 255 || c == p {
            return copy_img(cv, &self.slides[c]);
        }
        let (a, bimg) = (&self.slides[p], &self.slides[c]);
        let row = (cv.w * 4) as usize;
        for y in 0..cv.h as usize {
            let o = y * cv.stride;
            let (sa, sb) = (&a.d[y * row..(y + 1) * row], &bimg.d[y * row..(y + 1) * row]);
            for ((d, &x), &z) in cv.d[o..o + row].iter_mut().zip(sa).zip(sb) {
                *d = ((x as u32 * (255 - b) + z as u32 * b + 127) / 255) as u8;
            }
        }
    }
    fn dirty(&self, f: u64, fps: f64) -> Vec<Rect> {
        let (a, b) = (self.key(f - 1, fps), self.key(f, fps));
        if a == b { vec![] } else { vec![Rect::new(0, 0, i32::MAX / 2, i32::MAX / 2)] }
    }
}

// =============== BrowserScroll ===============
struct Burst {
    t0: f64,
    t1: f64,
    p0: f32,
    p1: f32,
}
struct Browser {
    w: i32,
    h: i32,
    chrome: Img,
    page: Img,
    chrome_h: i32,
    bursts: Vec<Burst>,
    max_pos: f32,
}
impl Browser {
    fn new(w: i32, h: i32, seed: u64) -> Self {
        let s = sc(h);
        let p = |v: f32| (v * s).round() as i32;
        let chrome_h = p(88.0);
        let ui = Face::new(SANS_TTF, 15.0 * s);
        let mut chrome = Img::new(w, chrome_h, rgb(222, 225, 230));
        {
            let mut cv = chrome.cv();
            for (i, t) in ["Screen recording tips", "Docs", "New Tab"].iter().enumerate() {
                let r = Rect::new(p(10.0) + i as i32 * p(230.0), p(6.0), p(220.0), p(30.0));
                if i == 0 {
                    cv.rrect(r, p(8.0), rgb(255, 255, 255));
                }
                cv.text(&ui, r.x + p(14.0), r.y + p(20.0), t, rgb(32, 33, 36));
            }
            cv.fill(Rect::new(0, p(38.0), w, chrome_h - p(38.0)), rgb(255, 255, 255));
            cv.rrect(Rect::new(p(120.0), p(46.0), w - p(260.0), p(32.0)), p(16.0), rgb(241, 243, 244));
            cv.text(&ui, p(144.0), p(67.0), "https://example.org/blog/screen-recording-tips", rgb(60, 64, 67));
            for i in 0..3 {
                cv.circle(p(30.0) as f32 + i as f32 * p(34.0) as f32, p(62.0) as f32, p(9.0) as f32, rgb(95, 99, 104));
            }
        }
        // page
        let ph = 6 * h;
        let mut page = Img::new(w, ph, rgb(255, 255, 255));
        let body = Face::new(SANS_TTF, 20.0 * s);
        let h1 = Face::new(SANS_B_TTF, 44.0 * s);
        let h2 = Face::new(SANS_B_TTF, 28.0 * s);
        let mono = Face::new(MONO_TTF, 16.0 * s);
        let btn = Face::new(SANS_B_TTF, 17.0 * s);
        let mut r = Rng(seed ^ 0xB105);
        {
            let mut cv = page.cv();
            let left = p(300.0);
            let col_w = p(1000.0);
            let mut y = p(110.0);
            cv.fill(Rect::new(0, 0, w, p(70.0)), rgb(24, 32, 48));
            cv.text(&h2, left, p(46.0), "The Screen Journal", rgb(255, 255, 255));
            let accents = [rgb(26, 115, 232), rgb(217, 48, 37), rgb(24, 128, 56), rgb(249, 171, 0), rgb(142, 36, 170)];
            let mut sec = 0u64;
            while y < ph - p(500.0) {
                sec += 1;
                cv.text(&h1, left, y + p(30.0), &sentence(&mut r, 3, 6).trim_end_matches('.').to_string(), rgb(24, 32, 48));
                y += p(90.0);
                for _ in 0..2 + r.range(2) {
                    let ns = 3 + r.range(3);
                    for line in body.wrap(&paragraph(&mut r, ns), col_w) {
                        cv.text(&body, left, y, &line, rgb(52, 58, 64));
                        y += p(30.0);
                    }
                    y += p(22.0);
                }
                match sec % 4 {
                    0 | 1 => {
                        let img = photo(col_w, p(420.0), seed + sec * 31);
                        cv.blit(&img, Rect::new(0, 0, img.w, img.h), left, y);
                        y += img.h + p(14.0);
                        cv.text(&body, left, y + p(14.0), &sentence(&mut r, 5, 9), rgb(110, 118, 129));
                        y += p(60.0);
                    }
                    2 => {
                        cv.fill(Rect::new(left, y, col_w, p(190.0)), rgb(30, 30, 30));
                        for (i, l) in gen_code(seed + sec, 10).iter().take(6).enumerate() {
                            let mut x = left + p(20.0);
                            for (ch, c) in colorize(l) {
                                x += cv.text(&mono, x, y + p(34.0) + i as i32 * p(26.0), &ch.to_string(), c);
                            }
                        }
                        y += p(230.0);
                    }
                    _ => {
                        cv.fill(Rect::new(left, y, p(8.0), p(110.0)), accents[(sec % 5) as usize]);
                        for (i, line) in h2.wrap(&sentence(&mut r, 10, 16), col_w - p(50.0)).iter().enumerate() {
                            cv.text(&h2, left + p(30.0), y + p(40.0) + i as i32 * p(40.0), line, rgb(60, 64, 67));
                        }
                        y += p(150.0);
                        for i in 0..3 {
                            let br = Rect::new(left + i * p(230.0), y, p(210.0), p(52.0));
                            cv.rrect(br, p(8.0), accents[((sec + i as u64) % 5) as usize]);
                            cv.text(&btn, br.x + p(30.0), br.y + p(33.0), ["Download", "Learn more", "Release notes"][i as usize], rgb(255, 255, 255));
                        }
                        y += p(110.0);
                    }
                }
            }
            // sidebar cards
            let mut cy = p(130.0);
            while cy < ph - p(400.0) {
                let cr = Rect::new(w - p(330.0), cy, p(240.0), p(300.0));
                cv.rrect(cr, p(10.0), rgb(241, 243, 244));
                let im = photo(p(200.0), p(120.0), seed + cy as u64);
                cv.blit(&im, Rect::new(0, 0, im.w, im.h), cr.x + p(20.0), cr.y + p(20.0));
                for (i, l) in body.wrap(&sentence(&mut r, 8, 12), p(200.0)).iter().enumerate().take(4) {
                    cv.text(&body, cr.x + p(20.0), cr.y + p(180.0) + i as i32 * p(26.0), l, rgb(52, 58, 64));
                }
                cy += p(900.0);
            }
        }
        // scroll schedule
        let viewport = (h - chrome_h) as f32;
        let max_pos = ph as f32 - viewport;
        let mut bursts = vec![];
        let (mut t, mut pos, mut dir) = (1.0f64, 0.0f32, 1.0f32);
        let mut i = 0u64;
        while t < 1800.0 {
            i += 1;
            t += 0.8 + 2.4 * hf(seed, i * 3) as f64;
            let d = (0.45 + 0.65 * hf(seed, i * 3 + 1)) as f64;
            let dist = (200.0 + 1300.0 * hf(seed, i * 3 + 2)) * s;
            if pos + dir * dist > max_pos || pos + dir * dist < 0.0 || hf(seed, i * 7) < 0.12 {
                dir = -dir;
            }
            let np = (pos + dir * dist).clamp(0.0, max_pos);
            bursts.push(Burst { t0: t, t1: t + d, p0: pos, p1: np });
            pos = np;
            t += d;
        }
        Browser { w, h, chrome, page, chrome_h, bursts, max_pos }
    }
    fn off(&self, f: u64, fps: f64) -> i32 {
        let t = f as f64 / fps;
        let i = self.bursts.partition_point(|b| b.t0 <= t);
        if i == 0 {
            return 0;
        }
        let b = &self.bursts[i - 1];
        let u = ((t - b.t0) / (b.t1 - b.t0)) as f32;
        lerp(b.p0, b.p1, ease(u)).round() as i32
    }
}
impl SceneImpl for Browser {
    fn render(&self, f: u64, fps: f64, cv: &mut Canvas) {
        let off = self.off(f, fps);
        cv.blit(&self.chrome, Rect::new(0, 0, self.w, self.chrome_h), 0, 0);
        let vp = self.h - self.chrome_h;
        cv.blit(&self.page, Rect::new(0, off, self.w, vp), 0, self.chrome_h);
        let tw = (12.0 * sc(self.h)).round() as i32;
        let th = ((vp as f32 * vp as f32 / self.page.h as f32) as i32).max(20);
        let ty = self.chrome_h + (off as f32 / self.max_pos * (vp - th) as f32) as i32;
        cv.fill(Rect::new(self.w - tw, self.chrome_h, tw, vp), rgb(241, 241, 241));
        cv.fill(Rect::new(self.w - tw + 2, ty, tw - 4, th), rgb(173, 173, 173));
    }
    fn dirty(&self, f: u64, fps: f64) -> Vec<Rect> {
        if self.off(f, fps) != self.off(f - 1, fps) { vec![Rect::new(0, self.chrome_h, self.w, self.h - self.chrome_h)] } else { vec![] }
    }
}

// =============== Desktop ===============
const CYCLE: f64 = 10.0;
struct Desktop {
    w: i32,
    h: i32,
    seed: u64,
    wall: Img,
    w1: Img,
    w1p: (i32, i32),
    w2: Img,
    w3: Img,
    w3p: (i32, i32),
    cursor: Img,
    ui: Face,
    menu_w: i32,
    item_h: i32,
    title_h: i32,
}
#[derive(PartialEq, Clone, Copy, Debug)]
struct DState {
    win: (i32, i32),
    cur: (i32, i32),
    menu: Option<(i32, i32, i32)>, // x, y, hover (-1 none)
}
const MENU_ITEMS: [&str; 8] = ["Open", "Open with...", "Cut", "Copy", "Paste", "Rename", "Properties", "Delete"];
impl Desktop {
    fn new(w: i32, h: i32, seed: u64) -> Self {
        let s = sc(h);
        let p = |v: f32| (v * s).round() as i32;
        let ui = Face::new(SANS_TTF, 15.0 * s);
        let ui_b = Face::new(SANS_B_TTF, 15.0 * s);
        let mono = Face::new(MONO_TTF, 15.0 * s);
        let title_h = p(34.0);
        // wallpaper
        let mut wall = Img::new(w, h, rgb(0, 0, 0));
        for y in 0..h {
            for x in 0..w {
                let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
                let n = fbm(seed, u * 2.5, v * 2.5, 3);
                let o = ((y * w + x) * 4) as usize;
                wall.d[o] = (150.0 + 90.0 * n + 40.0 * u) as u8;
                wall.d[o + 1] = (60.0 + 70.0 * n + 30.0 * v) as u8;
                wall.d[o + 2] = (40.0 + 60.0 * (1.0 - u) * n) as u8;
            }
        }
        {
            let mut cv = wall.cv();
            let tb = p(48.0);
            cv.fill(Rect::new(0, h - tb, w, tb), rgb(28, 28, 30));
            let cols = [rgb(26, 115, 232), rgb(217, 48, 37), rgb(24, 128, 56), rgb(249, 171, 0), rgb(142, 36, 170), rgb(0, 150, 136), rgb(230, 100, 40)];
            for (i, c) in cols.iter().enumerate() {
                cv.rrect(Rect::new(w / 2 - p(180.0) + i as i32 * p(52.0), h - tb + p(8.0), p(32.0), p(32.0)), p(8.0), *c);
            }
            cv.text(&ui, w - p(110.0), h - p(26.0), "10:42", rgb(255, 255, 255));
            cv.text(&ui, w - p(110.0), h - p(10.0), "12/12/2026", rgb(200, 200, 200));
            for i in 0..5 {
                cv.rrect(Rect::new(p(24.0), p(24.0) + i * p(100.0), p(56.0), p(56.0)), p(10.0), cols[(i % 7) as usize]);
                cv.text(&ui, p(18.0), p(104.0) + i * p(100.0), ["Recycle", "Projects", "Notes", "Photos", "Tools"][i as usize], rgb(255, 255, 255));
            }
        }
        let mk_window = |ww: i32, wh: i32, title: &str, body: Rgb| -> Img {
            let mut im = Img::new(ww, wh, body);
            let mut cv = im.cv();
            cv.fill(Rect::new(0, 0, ww, title_h), rgb(240, 242, 245));
            cv.text(&ui_b, p(14.0), title_h * 2 / 3, title, rgb(32, 33, 36));
            for i in 0..3 {
                cv.frame(Rect::new(ww - (i + 1) * p(46.0) + p(16.0), title_h / 3, p(12.0), p(12.0)), 1, rgb(60, 64, 67));
            }
            cv.frame(Rect::new(0, 0, ww, wh), 1, rgb(120, 124, 130));
            im
        };
        // W1 text editor
        let (w1w, w1h) = (p(760.0), p(600.0));
        let mut w1 = mk_window(w1w, w1h, "notes.txt - Notepad", rgb(255, 255, 255));
        {
            let mut cv = w1.cv();
            cv.fill(Rect::new(0, title_h, w1w, p(28.0)), rgb(250, 250, 250));
            for (i, m) in ["File", "Edit", "Format", "View", "Help"].iter().enumerate() {
                cv.text(&ui, p(14.0) + i as i32 * p(64.0), title_h + p(19.0), m, rgb(32, 33, 36));
            }
            let mut r = Rng(seed ^ 0x707);
            let mut y = title_h + p(60.0);
            while y < w1h - p(20.0) {
                for l in ui.wrap(&paragraph(&mut r, 2), w1w - p(40.0)) {
                    cv.text(&ui, p(20.0), y, &l, rgb(32, 33, 36));
                    y += p(22.0);
                }
                y += p(10.0);
            }
        }
        // W2 file explorer
        let (w2w, w2h) = (p(640.0), p(480.0));
        let mut w2 = mk_window(w2w, w2h, "Downloads - File Explorer", rgb(255, 255, 255));
        {
            let mut cv = w2.cv();
            cv.fill(Rect::new(0, title_h, p(150.0), w2h - title_h), rgb(243, 246, 250));
            for (i, t) in ["Home", "Desktop", "Downloads", "Documents", "Pictures", "Videos"].iter().enumerate() {
                cv.text(&ui, p(18.0), title_h + p(34.0) + i as i32 * p(30.0), t, if i == 2 { rgb(26, 115, 232) } else { rgb(32, 33, 36) });
            }
            let exts = [("pdf", rgb(217, 48, 37)), ("zip", rgb(249, 171, 0)), ("png", rgb(24, 128, 56)), ("mp4", rgb(142, 36, 170)), ("txt", rgb(95, 99, 104)), ("exe", rgb(26, 115, 232))];
            cv.text(&ui_b, p(180.0), title_h + p(26.0), "Name", rgb(60, 64, 67));
            cv.text(&ui_b, p(430.0), title_h + p(26.0), "Size", rgb(60, 64, 67));
            for i in 0..12 {
                let y = title_h + p(56.0) + i * p(30.0);
                let (e, c) = exts[(hash2(seed, i as u64) % 6) as usize];
                cv.rrect(Rect::new(p(166.0), y - p(14.0), p(18.0), p(20.0)), p(3.0), c);
                cv.text(&ui, p(194.0), y, &format!("{}_{:02}.{}", WORDS[(hash2(seed, i as u64 + 99) % 40) as usize], i, e), rgb(32, 33, 36));
                cv.text(&ui, p(430.0), y, &format!("{} KB", 10 + hash2(seed, i as u64 + 7) % 9000), rgb(95, 99, 104));
            }
        }
        // W3 terminal
        let (w3w, w3h) = (p(700.0), p(380.0));
        let mut w3 = mk_window(w3w, w3h, "Terminal", rgb(12, 12, 12));
        {
            let mut cv = w3.cv();
            cv.fill(Rect::new(0, 0, w3w, title_h), rgb(45, 45, 48));
            cv.text(&ui_b, p(14.0), title_h * 2 / 3, "Terminal", rgb(220, 220, 220));
            let lines = ["PS C:\\Users\\demo> cargo build --release", "   Compiling opr-engine v0.1.0", "   Compiling opr-bench v0.1.0", "warning: unused variable: 'x'", "    Finished release [optimized] in 41.2s", "PS C:\\Users\\demo> ffmpeg -i demo.mp4 -f null -", "frame= 600 fps=412 q=-0.0 size=N/A time=00:00:20", "PS C:\\Users\\demo> _"];
            for (i, l) in lines.iter().enumerate() {
                let col = if l.starts_with("warning") { rgb(249, 219, 80) } else if l.starts_with("PS") { rgb(80, 220, 120) } else { rgb(204, 204, 204) };
                cv.text(&mono, p(14.0), title_h + p(30.0) + i as i32 * p(22.0), l, col);
            }
        }
        // cursor sprite
        let k = 1.25 * s * 1.1;
        let poly: [(f32, f32); 7] = [(0.0, 0.0), (0.0, 16.0), (4.0, 12.5), (7.0, 19.0), (9.5, 18.0), (6.7, 11.8), (11.5, 11.8)];
        let poly: Vec<(f32, f32)> = poly.iter().map(|&(x, y)| (x * k + 1.0, y * k + 1.0)).collect();
        let (cw, ch) = ((13.0 * k) as i32 + 3, (20.0 * k) as i32 + 3);
        let mut cursor = Img::transparent(cw, ch);
        for y in 0..ch {
            for x in 0..cw {
                let (mut cov, mut white) = (0u32, 0u32);
                for sy in 0..3 {
                    for sx in 0..3 {
                        let (px, py) = (x as f32 + (sx as f32 + 0.5) / 3.0, y as f32 + (sy as f32 + 0.5) / 3.0);
                        let mut inside = false;
                        let mut dmin = f32::MAX;
                        for i in 0..poly.len() {
                            let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
                            if (a.1 > py) != (b.1 > py) && px < (b.0 - a.0) * (py - a.1) / (b.1 - a.1) + a.0 {
                                inside = !inside;
                            }
                            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                            let t = (((px - a.0) * dx + (py - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
                            dmin = dmin.min(((px - a.0 - t * dx).powi(2) + (py - a.1 - t * dy).powi(2)).sqrt());
                        }
                        let edge = dmin < 1.0 * k.max(1.0);
                        if inside || dmin < 0.9 {
                            cov += 1;
                            if edge || !inside {
                                white += 1;
                            }
                        }
                    }
                }
                if cov > 0 {
                    let o = ((y * cw + x) * 4) as usize;
                    // outline black (outside), inner fill white
                    let v = if cov > 0 { (white * 255 / cov) as u8 } else { 0 };
                    let v = 255 - v;
                    cursor.d[o..o + 3].copy_from_slice(&[v, v, v]);
                    cursor.d[o + 3] = (cov * 255 / 9) as u8;
                }
            }
        }
        Desktop { w, h, seed, wall, w1, w1p: (p(70.0), p(90.0)), w2, w3, w3p: (w - p(760.0), h - p(460.0)), cursor, ui, menu_w: p(210.0), item_h: p(30.0), title_h }
    }
    fn win_target(&self, k: i64) -> (i32, i32) {
        if k < 0 {
            return ((self.w as f32 * 0.45) as i32, (self.h as f32 * 0.12) as i32);
        }
        let k = k as u64;
        ((self.w as f32 * (0.03 + 0.5 * hf(self.seed, k * 11 + 1))) as i32, (self.h as f32 * (0.06 + 0.3 * hf(self.seed, k * 11 + 2))) as i32)
    }
    fn menu_anchor(&self, k: i64) -> (i32, i32) {
        let k = k as u64;
        (self.w1p.0 + (self.w1.w as f32 * (0.15 + 0.5 * hf(self.seed, k * 11 + 3))) as i32, self.w1p.1 + (self.w1.h as f32 * (0.2 + 0.3 * hf(self.seed, k * 11 + 4))) as i32)
    }
    fn menu_pos(&self, k: i64) -> (i32, i32) {
        let a = self.menu_anchor(k);
        let (mw, mh) = (self.menu_w, self.item_h * 8 + 8);
        (a.0.min(self.w - mw - 2), a.1.min(self.h - mh - 2))
    }
    fn cursor_end(&self, k: i64) -> (i32, i32) {
        if k < 0 {
            return ((self.w as f32 * 0.8) as i32, (self.h as f32 * 0.8) as i32);
        }
        let k = k as u64;
        ((self.w as f32 * (0.1 + 0.8 * hf(self.seed, k * 11 + 5))) as i32, (self.h as f32 * (0.1 + 0.7 * hf(self.seed, k * 11 + 6))) as i32)
    }
    fn state(&self, f: u64, fps: f64) -> DState {
        let t = f as f64 / fps;
        let k = (t / CYCLE).floor() as i64;
        let tau = t - k as f64 * CYCLE;
        let ws = self.win_target(k - 1);
        let wt = self.win_target(k);
        let grab = (self.w2.w * 3 / 10, self.title_h / 2);
        let mix2 = |a: (i32, i32), b: (i32, i32), u: f64| (lerp(a.0 as f32, b.0 as f32, ease(u as f32)).round() as i32, lerp(a.1 as f32, b.1 as f32, ease(u as f32)).round() as i32);
        let at = |a: (i32, i32), b: (i32, i32), t0: f64, t1: f64| mix2(a, b, ((tau - t0) / (t1 - t0)).clamp(0.0, 1.0));
        let cs = self.cursor_end(k - 1);
        let ws_grab = (ws.0 + grab.0, ws.1 + grab.1);
        let wt_grab = (wt.0 + grab.0, wt.1 + grab.1);
        let anchor = self.menu_anchor(k);
        let mp = self.menu_pos(k);
        let item = (hash2(self.seed, k as u64 * 5 + 77) % 8) as i32;
        let item_pt = (mp.0 + self.menu_w / 3, mp.1 + 4 + item * self.item_h + self.item_h / 2);
        let (win, cur);
        if tau < 1.0 {
            win = ws;
            cur = at(cs, ws_grab, 0.0, 1.0);
        } else if tau < 1.2 {
            win = ws;
            cur = ws_grab;
        } else if tau < 2.4 {
            win = at(ws, wt, 1.2, 2.4);
            cur = (win.0 + grab.0, win.1 + grab.1);
        } else if tau < 3.4 {
            win = wt;
            cur = wt_grab;
        } else if tau < 4.6 {
            win = wt;
            cur = at(wt_grab, anchor, 3.4, 4.6);
        } else if tau < 5.3 {
            win = wt;
            cur = anchor;
        } else if tau < 6.3 {
            win = wt;
            cur = at(anchor, item_pt, 5.3, 6.3);
        } else if tau < 7.6 {
            win = wt;
            cur = item_pt;
        } else if tau < 8.8 {
            win = wt;
            cur = at(item_pt, self.cursor_end(k), 7.6, 8.8);
        } else {
            win = wt;
            cur = self.cursor_end(k);
        }
        let menu = if (4.8..7.6).contains(&tau) {
            let inside = cur.0 >= mp.0 && cur.0 < mp.0 + self.menu_w && cur.1 >= mp.1 + 4 && cur.1 < mp.1 + 4 + 8 * self.item_h;
            Some((mp.0, mp.1, if inside { (cur.1 - mp.1 - 4) / self.item_h } else { -1 }))
        } else {
            None
        };
        DState { win, cur, menu }
    }
    fn menu_rect(&self, m: (i32, i32, i32)) -> Rect {
        Rect::new(m.0, m.1, self.menu_w + 6, self.item_h * 8 + 14)
    }
    fn cur_rect(&self, c: (i32, i32)) -> Rect {
        Rect::new(c.0, c.1, self.cursor.w, self.cursor.h)
    }
}
impl SceneImpl for Desktop {
    fn render(&self, f: u64, fps: f64, cv: &mut Canvas) {
        let st = self.state(f, fps);
        copy_img(cv, &self.wall);
        cv.blit(&self.w1, Rect::new(0, 0, self.w1.w, self.w1.h), self.w1p.0, self.w1p.1);
        cv.blit(&self.w3, Rect::new(0, 0, self.w3.w, self.w3.h), self.w3p.0, self.w3p.1);
        cv.blit(&self.w2, Rect::new(0, 0, self.w2.w, self.w2.h), st.win.0, st.win.1);
        if let Some(m) = st.menu {
            let r = Rect::new(m.0, m.1, self.menu_w, self.item_h * 8 + 8);
            cv.fill_a(Rect::new(r.x + 4, r.y + 4, r.w, r.h), rgb(0, 0, 0), 70);
            cv.fill(r, rgb(252, 252, 253));
            cv.frame(r, 1, rgb(160, 164, 170));
            for (i, t) in MENU_ITEMS.iter().enumerate() {
                let y = r.y + 4 + i as i32 * self.item_h;
                let hov = m.2 == i as i32;
                if hov {
                    cv.fill(Rect::new(r.x + 3, y, r.w - 6, self.item_h), rgb(0, 103, 192));
                }
                cv.text(&self.ui, r.x + self.item_h / 2, y + self.item_h * 2 / 3, t, if hov { rgb(255, 255, 255) } else { rgb(32, 33, 36) });
            }
        }
        cv.blit_a(&self.cursor, st.cur.0, st.cur.1, 255);
    }
    fn dirty(&self, f: u64, fps: f64) -> Vec<Rect> {
        let (a, b) = (self.state(f - 1, fps), self.state(f, fps));
        let mut v = vec![];
        if a.win != b.win {
            let wr = |p: (i32, i32)| Rect::new(p.0, p.1, self.w2.w, self.w2.h);
            v.push(wr(a.win).union(wr(b.win)));
        }
        if a.menu != b.menu {
            let r = [a.menu, b.menu].iter().flatten().fold(Rect::default(), |acc, &m| acc.union(self.menu_rect(m)));
            v.push(r);
        }
        if a.cur != b.cur {
            v.push(self.cur_rect(a.cur).union(self.cur_rect(b.cur)));
        }
        v
    }
}

// =============== RapidMotion ===============
struct Noise {
    nw: i32,
    d: Vec<i8>,
}
impl Noise {
    fn new(w: i32, h: i32, seed: u64, amp: f32) -> Noise {
        let (nw, nh) = (w + 1024, h + 512);
        let mut d = vec![0i8; (nw * nh * 4) as usize];
        for i in 0..(nw * nh) as usize {
            let v = ((hf(seed, i as u64 * 2) + hf(seed, i as u64 * 2 + 1) - 1.0) * amp) as i8;
            d[i * 4] = v;
            d[i * 4 + 1] = v;
            d[i * 4 + 2] = v;
        }
        Noise { nw, d }
    }
    /// add noise row to dst bytes (len = w*4) using offsets
    #[inline]
    fn add_row(&self, dst: &mut [u8], ox: i32, oy: i32, y: i32) {
        let o = (((oy + y) * self.nw + ox) * 4) as usize;
        let n = &self.d[o..o + dst.len()];
        for (d, &n) in dst.iter_mut().zip(n) {
            *d = (*d as i16 + n as i16).clamp(0, 255) as u8;
        }
    }
}
struct Rapid {
    w: i32,
    h: i32,
    tex: Img,
    noise: Noise,
    seed: u64,
}
impl Rapid {
    fn new(w: i32, h: i32, seed: u64) -> Self {
        let (tw, th) = (w * 3 / 2, h * 3 / 2);
        let (gw, gh) = (tw / 8 + 2, th / 8 + 2);
        let mut grid = vec![[0f32; 3]; (gw * gh) as usize];
        for y in 0..gh {
            for x in 0..gw {
                let (u, v) = (x as f32 * 0.09, y as f32 * 0.09);
                let a = (u.sin() + (v * 1.3).sin() + ((u + v) * 0.7).sin() + 3.0) / 6.0;
                let b = ((u * 0.6 - v).cos() + (v * 0.8).sin() + 2.0) / 4.0;
                grid[(y * gw + x) as usize] = [40.0 + 200.0 * a, 30.0 + 190.0 * b, 60.0 + 180.0 * (1.0 - a * b)];
            }
        }
        let mut tex = Img::new(tw, th, rgb(0, 0, 0));
        for y in 0..th {
            let (gy, fy) = (y / 8, (y % 8) as f32 / 8.0);
            for x in 0..tw {
                let (gx, fx) = (x / 8, (x % 8) as f32 / 8.0);
                let g = |dx: i32, dy: i32| grid[((gy + dy) * gw + gx + dx) as usize];
                let o = ((y * tw + x) * 4) as usize;
                for k in 0..3 {
                    let v = lerp(lerp(g(0, 0)[k], g(1, 0)[k], fx), lerp(g(0, 1)[k], g(1, 1)[k], fx), fy);
                    tex.d[o + (2 - k)] = v as u8;
                }
            }
        }
        Rapid { w, h, tex, noise: Noise::new(w, h, seed ^ 0x2A, 7.0), seed }
    }
    fn pan(&self, t: f64) -> (i32, i32) {
        let (mx, my) = ((self.tex.w - self.w) as f64, (self.tex.h - self.h) as f64);
        (((0.5 + 0.5 * (t * 0.9).sin()) * mx) as i32, ((0.5 + 0.5 * (t * 0.65 + 1.0).sin()) * my) as i32)
    }
}
impl SceneImpl for Rapid {
    fn render(&self, f: u64, fps: f64, cv: &mut Canvas) {
        let t = f as f64 / fps;
        let (px, py) = self.pan(t);
        cv.blit(&self.tex, Rect::new(px, py, self.w, self.h), 0, 0);
        let s = sc(self.h);
        let cols = [rgb(255, 80, 60), rgb(250, 230, 60), rgb(60, 230, 255), rgb(255, 255, 255), rgb(80, 255, 120)];
        for i in 0..5u64 {
            let ph = hf(self.seed, i) as f64 * 6.28;
            let (fx, fy) = (0.7 + 0.5 * i as f64, 0.9 + 0.3 * i as f64);
            let (cx, cy) = (self.w as f64 * (0.5 + 0.4 * (t * fx + ph).sin()), self.h as f64 * (0.5 + 0.38 * (t * fy + ph * 1.7).cos()));
            cv.circle(cx as f32, cy as f32, (70.0 + 25.0 * i as f32) * s, cols[i as usize]);
        }
        let (ox, oy) = ((hash2(self.seed, f) % 1024) as i32, (hash2(self.seed, f + 1_000_003) % 512) as i32);
        for y in 0..self.h {
            let o = y as usize * cv.stride;
            self.noise.add_row(&mut cv.d[o..o + self.w as usize * 4], ox, oy, y);
        }
    }
    fn dirty(&self, _f: u64, _fps: f64) -> Vec<Rect> {
        vec![Rect::new(0, 0, self.w, self.h)]
    }
}

// =============== WebcamOverlay ===============
struct Webcam {
    ed: Editor,
    d: i32,
    mask: Vec<u8>, // d*d alpha incl ring
    ring: Vec<u8>, // d*d ring coverage (white border)
    base: Img,
    noise: Noise,
    seed: u64,
}
impl Webcam {
    fn new(w: i32, h: i32, seed: u64) -> Self {
        let d = (0.27 * h as f32) as i32 / 2 * 2;
        let ed = Editor::new(w, h, seed);
        let r = d as f32 / 2.0;
        let bw = (4.0 * sc(h)).max(2.0);
        let (mut mask, mut ring) = (vec![0u8; (d * d) as usize], vec![0u8; (d * d) as usize]);
        for y in 0..d {
            for x in 0..d {
                let dist = ((x as f32 + 0.5 - r).powi(2) + (y as f32 + 0.5 - r).powi(2)).sqrt();
                mask[(y * d + x) as usize] = ((r - dist + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
                ring[(y * d + x) as usize] = ((dist - (r - bw) + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
            }
        }
        // base camera view (larger than the circle so it can sway)
        let bd = d * 3 / 2;
        let mut base = Img::new(bd, bd, rgb(0, 0, 0));
        for y in 0..bd {
            for x in 0..bd {
                let (u, v) = (x as f32 / bd as f32, y as f32 / bd as f32);
                let wall = fbm(seed + 3, u * 3.0, v * 3.0, 3);
                let o = ((y * bd + x) * 4) as usize;
                base.d[o] = (110.0 + 40.0 * wall) as u8;
                base.d[o + 1] = (140.0 + 40.0 * wall - 20.0 * v) as u8;
                base.d[o + 2] = (170.0 + 40.0 * wall - 30.0 * v) as u8;
            }
        }
        {
            let mut cv = base.cv();
            let b = bd as f32;
            cv.circle(b * 0.5, b * 1.08, b * 0.34, rgb(50, 60, 90)); // shoulders
            cv.circle(b * 0.5, b * 0.47, b * 0.19, rgb(200, 160, 135)); // head
            cv.circle(b * 0.43, b * 0.44, b * 0.017, rgb(40, 30, 30));
            cv.circle(b * 0.57, b * 0.44, b * 0.017, rgb(40, 30, 30));
            cv.line(b * 0.44, b * 0.55, b * 0.56, b * 0.55, b * 0.012, rgb(150, 70, 70));
            cv.circle(b * 0.5, b * 0.36, b * 0.17, rgb(60, 40, 30)); // hair
            cv.circle(b * 0.5, b * 0.44, b * 0.175, rgb(200, 160, 135));
            cv.circle(b * 0.43, b * 0.44, b * 0.017, rgb(40, 30, 30));
            cv.circle(b * 0.57, b * 0.44, b * 0.017, rgb(40, 30, 30));
        }
        Webcam { ed, d, mask, ring, base, noise: Noise::new(d, d, seed ^ 0x9, 30.0), seed }
    }
    fn pos(&self, t: f64) -> (i32, i32, i32, i32) {
        let (w, h) = (self.ed.w as f64, self.ed.h as f64);
        let d = self.d as f64;
        let x = w - d - 30.0 * sc(self.ed.h) as f64 - 0.12 * w * (0.5 + 0.5 * (t * 0.4).sin());
        let y = h - d - self.ed.status_h as f64 - 24.0 * sc(self.ed.h) as f64 - 0.10 * h * (0.5 + 0.5 * (t * 0.31 + 2.0).sin());
        let sw = (self.d as f64 * 0.05 * (t * 1.3).sin()).round() as i32;
        let sh = (self.d as f64 * 0.04 * (t * 0.9 + 1.0).sin()).round() as i32;
        (x.round() as i32, y.round() as i32, sw, sh)
    }
}
impl SceneImpl for Webcam {
    fn render(&self, f: u64, fps: f64, cv: &mut Canvas) {
        self.ed.render(f, fps, cv);
        let t = f as f64 / fps;
        let (x0, y0, sw, sh) = self.pos(t);
        let d = self.d;
        let (ox, oy) = ((hash2(self.seed, f) % 1024) as i32, (hash2(self.seed, f + 7) % 512) as i32);
        let flick = 1.0 + 0.015 * (hf(self.seed, f + 3) - 0.5) * 2.0;
        let off = (self.base.w - d) / 2;
        for y in 0..d {
            let sy = (y + off + sh).clamp(0, self.base.h - 1);
            for x in 0..d {
                let m = self.mask[(y * d + x) as usize] as u32;
                if m == 0 {
                    continue;
                }
                let (px, py) = (x0 + x, y0 + y);
                if px < 0 || py < 0 || px >= cv.w || py >= cv.h {
                    continue;
                }
                let sx = (x + off + sw).clamp(0, self.base.w - 1);
                let so = ((sy * self.base.w + sx) * 4) as usize;
                let no = (((oy + y) * self.noise.nw + ox + x) * 4) as usize;
                let n = self.noise.d[no] as f32;
                let rg = self.ring[(y * d + x) as usize] as u32;
                let o = py as usize * cv.stride + px as usize * 4;
                for k in 0..3 {
                    let mut v = (self.base.d[so + k] as f32 * flick + n).clamp(0.0, 255.0) as u32;
                    v = (v * (255 - rg) + 255 * rg + 127) / 255;
                    cv.d[o + k] = ((cv.d[o + k] as u32 * (255 - m) + v * m + 127) / 255) as u8;
                }
            }
        }
    }
    fn dirty(&self, f: u64, fps: f64) -> Vec<Rect> {
        let mut v = self.ed.dirty(f, fps);
        let r = |t: f64| {
            let (x, y, _, _) = self.pos(t);
            Rect::new(x, y, self.d, self.d)
        };
        v.push(r(f as f64 / fps).union(r((f - 1) as f64 / fps)));
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every pixel that differs between consecutive frames must lie inside a reported dirty rect.
    #[test]
    fn dirty_covers_changes_and_is_deterministic() {
        let (w, h, fps) = (640, 360, 30.0);
        for kind in Kind::ALL {
            let sc = Scene::new(kind, w, h, 7);
            let mut prev = vec![0u8; (w * h * 4) as usize];
            let mut cur = vec![0u8; (w * h * 4) as usize];
            let mut changed_frames = 0;
            let n: u64 = if kind == Kind::BrowserScroll || kind == Kind::Desktop || kind == Kind::Slides { 400 } else { 150 };
            for f in 0..n {
                cur.fill(0);
                sc.render(f, fps, &mut cur, (w * 4) as usize);
                assert!(cur.chunks_exact(4).all(|p| p[3] == 255), "{kind:?} alpha");
                if f > 0 {
                    let rects = sc.dirty(f, fps);
                    let mut any = false;
                    for y in 0..h {
                        for x in 0..w {
                            let o = ((y * w + x) * 4) as usize;
                            if prev[o..o + 4] != cur[o..o + 4] {
                                any = true;
                                assert!(rects.iter().any(|r| r.contains(x, y)), "{kind:?} frame {f}: pixel ({x},{y}) changed outside dirty {rects:?}");
                            }
                        }
                    }
                    changed_frames += any as u32;
                    if !rects.is_empty() && !any {
                        // over-reporting allowed but not for pure static scenes
                    }
                }
                std::mem::swap(&mut prev, &mut cur);
            }
            eprintln!("{kind:?}: {changed_frames}/{} frames changed", n - 1);
            let mut again = vec![0u8; (w * h * 4) as usize];
            sc.render(n - 1, fps, &mut again, (w * 4) as usize);
            let sc2 = Scene::new(kind, w, h, 7);
            let mut again2 = vec![0u8; (w * h * 4) as usize];
            sc2.render(n - 1, fps, &mut again2, (w * 4) as usize);
            assert!(again == again2, "{kind:?} not deterministic");
        }
    }
}
