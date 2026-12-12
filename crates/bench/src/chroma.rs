//! Quantify RGB error from limited/full range and 4:2:0 chroma subsampling on screen content (no codec involved).
use crate::convert::{bgra_to_yuv, Range};
use crate::scenes::Scene;

fn inv(y: f32, cb: f32, cr: f32, range: Range) -> [f32; 3] {
    let (yn, cbn, crn) = match range {
        Range::Limited => ((y - 16.0) * 255.0 / 219.0, (cb - 128.0) * 255.0 / 224.0, (cr - 128.0) * 255.0 / 224.0),
        Range::Full => (y, cb - 128.0, cr - 128.0),
    };
    let r = yn + 1.5748 * crn;
    let b = yn + 1.8556 * cbn;
    let g = (yn - 0.2126 * r - 0.0722 * b) / 0.7152;
    [r, g, b]
}

#[derive(Default, Clone, Copy)]
pub struct Acc {
    sse: f64,
    n: f64,
    abs: f64,
    bad: f64,
}
impl Acc {
    fn add(&mut self, e: [f32; 3]) {
        for v in e {
            self.sse += (v * v) as f64;
            self.abs += v.abs() as f64;
        }
        self.n += 3.0;
        if e.iter().any(|v| v.abs() > 16.0) {
            self.bad += 1.0;
        }
    }
    pub fn psnr(&self) -> f64 {
        if self.sse <= 0.0 { 99.0 } else { 10.0 * (255.0 * 255.0 * self.n / self.sse).log10() }
    }
    pub fn mae(&self) -> f64 {
        self.abs / self.n.max(1.0)
    }
    /// fraction of pixels with any channel error > 16
    pub fn bad_frac(&self) -> f64 {
        self.bad / (self.n / 3.0).max(1.0)
    }
}

pub struct Row {
    pub variant: &'static str,
    pub all: Acc,
    pub edge: Acc,
    pub color_edge: Acc,
}

/// variants: 444 limited, 444 full, 420 limited (nearest / bilinear upsample), 420 full (nearest / bilinear)
pub fn run(scene: &Scene, fps: f64, frames: &[u64]) -> Vec<Row> {
    let (w, h) = (scene.w as usize, scene.h as usize);
    let names = ["444_limited", "444_full", "420_limited_nearest", "420_limited_bilinear", "420_full_nearest", "420_full_bilinear"];
    let mut rows: Vec<Row> = names.iter().map(|n| Row { variant: n, all: Acc::default(), edge: Acc::default(), color_edge: Acc::default() }).collect();
    let mut bgra = vec![0u8; w * h * 4];
    let mut yuv = vec![0u8; w * h * 3 / 2];
    for &f in frames {
        scene.render(f, fps, &mut bgra, w * 4);
        let luma = |x: usize, y: usize| {
            let o = (y * w + x) * 4;
            0.2126 * bgra[o + 2] as f32 + 0.7152 * bgra[o + 1] as f32 + 0.0722 * bgra[o] as f32
        };
        // edge mask: Sobel L1 of source luma >= 128 within 1px dilation
        let mut edge = vec![false; w * h];
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let g = |dx: usize, dy: usize| luma(x + dx - 1, y + dy - 1);
                let gx = (g(2, 0) + 2.0 * g(2, 1) + g(2, 2)) - (g(0, 0) + 2.0 * g(0, 1) + g(0, 2));
                let gy = (g(0, 2) + 2.0 * g(1, 2) + g(2, 2)) - (g(0, 0) + 2.0 * g(1, 0) + g(2, 0));
                edge[y * w + x] = gx.abs() + gy.abs() >= 128.0;
            }
        }
        let mut score = |idx: usize, x: usize, y: usize, rec: [f32; 3]| {
            let o = (y * w + x) * 4;
            let src = [bgra[o + 2] as f32, bgra[o + 1] as f32, bgra[o] as f32];
            let e = [0, 1, 2].map(|k| rec[k].round().clamp(0.0, 255.0) - src[k]);
            rows[idx].all.add(e);
            if edge[y * w + x] {
                rows[idx].edge.add(e);
                let sat = src.iter().cloned().fold(0.0, f32::max) - src.iter().cloned().fold(255.0, f32::min);
                if sat >= 64.0 {
                    rows[idx].color_edge.add(e);
                }
            }
        };
        // 4:4:4
        for (idx, range) in [(0, Range::Limited), (1, Range::Full)] {
            let (ys, cs, yo) = match range {
                Range::Limited => (219.0 / 255.0, 224.0 / 255.0, 16.0),
                Range::Full => (1.0, 1.0, 0.0),
            };
            for y in 0..h {
                for x in 0..w {
                    let o = (y * w + x) * 4;
                    let (b, g, r) = (bgra[o] as f32, bgra[o + 1] as f32, bgra[o + 2] as f32);
                    let yy = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                    let q = |v: f32| v.round().clamp(0.0, 255.0);
                    let yq = q(yo + yy * ys);
                    let cb = q(128.0 + (b - yy) / 1.8556 * cs);
                    let cr = q(128.0 + (r - yy) / 1.5748 * cs);
                    score(idx, x, y, inv(yq, cb, cr, range));
                }
            }
        }
        // 4:2:0
        for (range, i0) in [(Range::Limited, 2), (Range::Full, 4)] {
            bgra_to_yuv(&bgra, w * 4, w, h, range, false, &mut yuv);
            let (yp, uv) = yuv.split_at(w * h);
            let (cw, ch) = (w / 2, h / 2);
            let cval = |cx: i32, cy: i32, k: usize| uv[(cy.clamp(0, ch as i32 - 1) as usize) * w + 2 * (cx.clamp(0, cw as i32 - 1) as usize) + k] as f32;
            for y in 0..h {
                for x in 0..w {
                    let (cb, cr) = (cval((x / 2) as i32, (y / 2) as i32, 0), cval((x / 2) as i32, (y / 2) as i32, 1));
                    score(i0, x, y, inv(yp[y * w + x] as f32, cb, cr, range));
                    // bilinear, chroma siting: centre of 2x2 luma block (x+0.5)/2 - 0.5
                    let (fx, fy) = ((x as f32 + 0.5) / 2.0 - 0.5, (y as f32 + 0.5) / 2.0 - 0.5);
                    let (x0, y0) = (fx.floor() as i32, fy.floor() as i32);
                    let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
                    let bl = |k: usize| {
                        let a = cval(x0, y0, k) * (1.0 - tx) + cval(x0 + 1, y0, k) * tx;
                        let b = cval(x0, y0 + 1, k) * (1.0 - tx) + cval(x0 + 1, y0 + 1, k) * tx;
                        a * (1.0 - ty) + b * ty
                    };
                    score(i0 + 1, x, y, inv(yp[y * w + x] as f32, bl(0), bl(1), range));
                }
            }
        }
    }
    rows
}
