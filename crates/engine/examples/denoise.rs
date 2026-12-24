//! Measures the camera noise filter on synthetic webcam pictures: a face-like gradient with Gaussian
//! sensor noise, still or with a moving disc and a swaying head.
//!
//! `cargo run --release --example denoise -- <dir> [frames]` prints the cost per picture and the luma
//! PSNR against the noise-free sprites, and writes NV12 files of the clean, raw (noisy, no filter) and
//! filtered sprites into `dir`, ready to be encoded at a fixed QP.

use opr_engine::{
    camera::{CameraLayout, CameraRenderer, Shape},
    frame::{FrameView, PixelFormat},
};
use std::{fs, path::PathBuf, time::Instant};

struct Rng(u64);

impl Rng {
    fn unit(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1 << 24) as f32
    }

    fn gauss(&mut self) -> f32 {
        let (a, b) = (self.unit().max(1e-7), self.unit());
        (-2.0 * a.ln()).sqrt() * (std::f32::consts::TAU * b).cos()
    }
}

/// (name, output size, camera size, bubble height as a fraction of the output, sigmas to test)
type Case = (&'static str, (u32, u32), (u32, u32), f32, &'static [f32]);
const CASES: [Case; 3] = [
    ("360p", (640, 360), (640, 360), 1.0, &[2.0, 3.0, 4.0]),
    ("720p", (1280, 720), (1280, 720), 1.0, &[3.0]),
    ("bubble", (1920, 1080), (1280, 720), 0.3, &[2.0, 3.0, 4.0]),
];

/// Y, U, V of the scene at (x, y) in unit coordinates, picture number `t`.
fn scene(u: f32, v: f32, t: usize, moving: bool, scale: f32) -> (f32, f32, f32) {
    let cx = 0.5 + if moving { 0.012 * (t as f32 * 0.2).sin() } else { 0.0 };
    let e = ((u - cx) / 0.22).powi(2) + ((v - 0.5) / 0.36).powi(2);
    let face = ((1.0 - e) * 8.0).clamp(0.0, 1.0);
    let dark = |x: f32, y: f32, rx: f32, ry: f32| (-(((u - x) / rx).powi(2) + ((v - y) / ry).powi(2))).exp();
    let features = 70.0 * (dark(cx - 0.07, 0.42, 0.035, 0.02) + dark(cx + 0.07, 0.42, 0.035, 0.02))
        + 60.0 * dark(cx, 0.64, 0.07, 0.015);
    let y = (70.0 + 50.0 * u + 20.0 * v) * (1.0 - face) + (175.0 - 45.0 * e) * face - features;
    let (mut y, mut cb, mut cr) = (y, 128.0 - 8.0 * face, 128.0 + 18.0 * face);
    if moving {
        // A bright disc crossing the picture, 4 pixels per picture at 640 wide.
        let (dx, dy) = (0.1 + (t as f32 * 4.0 * scale / 640.0) % 0.8 - u, 0.75 - v);
        let r = 0.07;
        let cover = ((r - (dx * dx * 16.0 / 9.0 + dy * dy).sqrt()) * 360.0 * scale.max(1.0)).clamp(0.0, 1.0);
        (y, cb, cr) = (y + (235.0 - y) * cover, cb + (90.0 - cb) * cover, cr + (200.0 - cr) * cover);
    }
    (y, cb, cr)
}

fn clean_frame((w, h): (u32, u32), t: usize, moving: bool) -> Vec<u8> {
    let (w, h) = (w as usize, h as usize);
    let scale = w as f32 / 640.0;
    let mut out = vec![0u8; w * h * 3 / 2];
    for y in 0..h {
        for x in 0..w {
            out[y * w + x] =
                scene((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32, t, moving, scale).0.round() as u8;
        }
    }
    for y in 0..h / 2 {
        for x in 0..w / 2 {
            let (_, cb, cr) = scene((2 * x + 1) as f32 / w as f32, (2 * y + 1) as f32 / h as f32, t, moving, scale);
            out[w * h + y * w + 2 * x..][..2].copy_from_slice(&[cb.round() as u8, cr.round() as u8]);
        }
    }
    out
}

fn add_noise(clean: &[u8], (w, h): (u32, u32), sigma: f32, rng: &mut Rng) -> Vec<u8> {
    let luma = (w * h) as usize;
    clean
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            (v as f32 + rng.gauss() * if i < luma { sigma } else { sigma / 2.0 }).round().clamp(0.0, 255.0) as u8
        })
        .collect()
}

/// BT.709 limited range, 2 x 2 averaged chroma, like the engine's own conversion.
fn nv12(bgra: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = vec![0u8; w * h * 3 / 2];
    let px = |x: usize, y: usize| {
        let p = &bgra[(y * w + x) * 4..];
        (p[2] as i32, p[1] as i32, p[0] as i32)
    };
    for y in 0..h {
        for x in 0..w {
            let (r, g, b) = px(x, y);
            out[y * w + x] = (((47 * r + 157 * g + 16 * b + 128) >> 8) + 16) as u8;
        }
    }
    for y in 0..h / 2 {
        for x in 0..w / 2 {
            let s = [px(2 * x, 2 * y), px(2 * x + 1, 2 * y), px(2 * x, 2 * y + 1), px(2 * x + 1, 2 * y + 1)];
            let (r, g, b) = s.iter().fold((0, 0, 0), |a, p| (a.0 + p.0, a.1 + p.1, a.2 + p.2));
            let (r, g, b) = ((r + 2) / 4, (g + 2) / 4, (b + 2) / 4);
            out[w * h + y * w + 2 * x] = (((-26 * r - 87 * g + 112 * b + 128) >> 8) + 128).clamp(0, 255) as u8;
            out[w * h + y * w + 2 * x + 1] = (((112 * r - 102 * g - 10 * b + 128) >> 8) + 128).clamp(0, 255) as u8;
        }
    }
    out
}

fn renderer(output: (u32, u32), size: f32, filter: bool) -> CameraRenderer {
    let mut r = CameraRenderer::new(output);
    r.set_denoise(filter);
    let layout = CameraLayout {
        size,
        aspect: 16.0 / 9.0,
        shape: Shape::Rect { radius: 0.0 },
        mirror: false,
        ..CameraLayout::default()
    };
    r.set_layout(&layout).unwrap();
    r
}

/// The sprites the recorder would draw for these camera pictures, as NV12, and the time per picture.
fn render(output: (u32, u32), cam: (u32, u32), size: f32, filter: bool, frames: &[Vec<u8>]) -> (Vec<Vec<u8>>, f64) {
    let mut r = renderer(output, size, filter);
    let (mut sprites, mut micros) = (Vec::new(), Vec::new());
    for data in frames {
        let view = FrameView {
            format: PixelFormat::Nv12,
            color: Default::default(),
            w: cam.0,
            h: cam.1,
            stride: cam.0 as usize,
            data,
            dirty: &[],
        };
        let t = Instant::now();
        let layer = r.render(&view).unwrap();
        micros.push(t.elapsed().as_secs_f64() * 1e6);
        sprites.push(nv12(&layer.image.data, layer.image.w as usize, layer.image.h as usize));
    }
    micros.sort_by(f64::total_cmp);
    (sprites, micros[micros.len() / 2])
}

/// Median render time without and with the filter, alternating picture by picture so that other load
/// on the machine hits both the same way.
fn time(output: (u32, u32), cam: (u32, u32), size: f32, frames: &[Vec<u8>]) -> (f64, f64) {
    let (mut off, mut on) = (renderer(output, size, false), renderer(output, size, true));
    let (mut a, mut b) = (Vec::new(), Vec::new());
    for _ in 0..10 {
        for data in frames {
            let view = FrameView {
                format: PixelFormat::Nv12,
                color: Default::default(),
                w: cam.0,
                h: cam.1,
                stride: cam.0 as usize,
                data,
                dirty: &[],
            };
            for (r, micros) in [(&mut off, &mut a), (&mut on, &mut b)] {
                let t = Instant::now();
                std::hint::black_box(r.render(&view));
                micros.push(t.elapsed().as_secs_f64() * 1e6);
            }
        }
    }
    let median = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    (median(a), median(b))
}

/// Pixels that moved between two pictures, grown by 3.
fn moved(a: &[u8], b: &[u8], w: usize, h: usize) -> Vec<bool> {
    let hit: Vec<bool> = (0..w * h).map(|i| a[i].abs_diff(b[i]) > 24).collect();
    let near = |i: usize| {
        let (x, y) = (i % w, i / w);
        (y.saturating_sub(3)..(y + 4).min(h)).any(|yy| (x.saturating_sub(3)..(x + 4).min(w)).any(|xx| hit[yy * w + xx]))
    };
    (0..w * h).map(near).collect()
}

fn psnr(sse: f64, n: f64) -> f64 {
    10.0 * (255.0 * 255.0 * n / sse.max(1e-9)).log10()
}

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = PathBuf::from(args.next().expect("usage: denoise <dir> [frames]"));
    let frames: usize = args.next().map_or(60, |n| n.parse().unwrap());
    fs::create_dir_all(&dir).unwrap();
    println!("luma PSNR in dB against the noise-free sprites (all pixels / where something moved), before encoding");
    for (name, output, cam, size, sigmas) in CASES {
        let n = if name == "720p" { frames.min(30) } else { frames };
        for moving in [false, true] {
            let clean: Vec<Vec<u8>> = (0..n).map(|t| clean_frame(cam, t, moving)).collect();
            let scene_name = if moving { "moving" } else { "still" };
            let (reference, _) = render(output, cam, size, false, &clean);
            let sprite = {
                let r = renderer(output, size, false);
                let view = FrameView {
                    format: PixelFormat::Nv12,
                    color: Default::default(),
                    w: cam.0,
                    h: cam.1,
                    stride: cam.0 as usize,
                    data: &clean[0],
                    dirty: &[],
                };
                let mut r = r;
                let l = r.render(&view).unwrap();
                (l.image.w as usize, l.image.h as usize)
            };
            fs::write(dir.join(format!("{name}_{scene_name}_clean.nv12")), reference.concat()).unwrap();
            let bands: Vec<Vec<bool>> =
                (1..n).map(|t| moved(&reference[t - 1], &reference[t], sprite.0, sprite.1)).collect();
            for &sigma in sigmas {
                let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ sigma as u64);
                let noisy: Vec<Vec<u8>> = clean.iter().map(|c| add_noise(c, cam, sigma, &mut rng)).collect();
                let mut row = format!("{name:7} {scene_name:6} sigma {sigma}:");
                for (label, filter) in [("raw", false), ("denoised", true)] {
                    let (sprites, _) = render(output, cam, size, filter, &noisy);
                    fs::write(
                        dir.join(format!("{name}_{scene_name}_s{sigma}_{}.nv12", if filter { "dn" } else { "raw" })),
                        sprites.concat(),
                    )
                    .unwrap();
                    let luma = sprite.0 * sprite.1;
                    let (mut all, mut band, mut band_n) = (0f64, 0f64, 0f64);
                    for t in 1..n {
                        for i in 0..luma {
                            let e = (sprites[t][i] as f64 - reference[t][i] as f64).powi(2);
                            all += e;
                            if bands[t - 1][i] {
                                band += e;
                                band_n += 1.0;
                            }
                        }
                    }
                    let band = if band_n > 0.0 { format!("{:.2}", psnr(band, band_n)) } else { "-".into() };
                    row += &format!("  {label} {:.2}/{band}", psnr(all, (luma * (n - 1)) as f64));
                }
                println!("{row}");
            }
            if !moving {
                continue;
            }
            let noisy: Vec<Vec<u8>> = clean.iter().map(|c| add_noise(c, cam, 3.0, &mut Rng(1))).collect();
            let (off, on) = time(output, cam, size, &noisy);
            println!(
                "{name:7} sprite {}x{}: render {off:.0} us without, {on:.0} us with the filter (+{:.0} us)",
                sprite.0,
                sprite.1,
                on - off
            );
        }
    }
}
