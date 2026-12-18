//! Measures what a webcam costs in bytes: a synthetic desktop (typing twice a second) with a synthetic
//! noisy face bubble, through the real renderer, scheduler and canvas, encoded by the machine's own
//! Media Foundation encoder. Never opens a real camera.
//!
//! `cargo run --release --example camsize -- [seconds] [record_fps] [camera_fps] [sigma]`
//! prints bytes per minute, frames encoded and CPU time per frame for: screen only, the overlay without
//! and with the filter, and the camera's own file.

use opr_engine::{
    camera::{CameraLayout, CameraRenderer},
    frame::{FrameView, Layer, PixelFormat, Rect},
    platform::{self, Quality},
    schedule::Scheduler,
    soft::Canvas,
    video::{Change, Nv12Encoder, VideoPacket, merge},
};
use std::{fs, time::Instant};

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

const SCREEN: (u32, u32) = (1920, 1080);
const CAM: (u32, u32) = (1280, 720);

/// A face-like picture number `n`: a swaying head on a gradient, a moving disc, noise of `sigma` levels.
fn camera_picture(n: u64, sigma: f32) -> Vec<u8> {
    let (w, h) = (CAM.0 as usize, CAM.1 as usize);
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ n.wrapping_mul(0x2545_F491_4F6C_DD1D) | 1);
    let t = n as f32;
    let cx = 0.5 + 0.012 * (t * 0.1).sin();
    let mut out = vec![0u8; w * h * 3 / 2];
    let at = |u: f32, v: f32| {
        let e = ((u - cx) / 0.22).powi(2) + ((v - 0.5) / 0.36).powi(2);
        let face = ((1.0 - e) * 8.0).clamp(0.0, 1.0);
        let eye = |x: f32| (-(((u - x) / 0.035).powi(2) + ((v - 0.42) / 0.02).powi(2))).exp();
        let y = (70.0 + 50.0 * u + 20.0 * v) * (1.0 - face) + (175.0 - 45.0 * e) * face
            - 70.0 * (eye(cx - 0.07) + eye(cx + 0.07));
        let (dx, dy) = (0.1 + (t * 0.004) % 0.8 - u, 0.75 - v);
        let cover = ((0.07 - (dx * dx * 16.0 / 9.0 + dy * dy).sqrt()) * 360.0).clamp(0.0, 1.0);
        (y + (235.0 - y) * cover, 128.0 - 8.0 * face, 128.0 + 18.0 * face)
    };
    for y in 0..h {
        for x in 0..w {
            let v = at((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32).0 + rng.gauss() * sigma;
            out[y * w + x] = v.round().clamp(0.0, 255.0) as u8;
        }
    }
    for y in 0..h / 2 {
        for x in 0..w / 2 {
            let (_, cb, cr) = at((2 * x + 1) as f32 / w as f32, (2 * y + 1) as f32 / h as f32);
            for (k, c) in [cb, cr].into_iter().enumerate() {
                out[w * h + y * w + 2 * x + k] = (c + rng.gauss() * sigma / 2.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// A desktop of text-like stripes; `n` changes the typing line.
fn desktop(n: u64, bgra: &mut [u8]) {
    let w = SCREEN.0 as usize;
    for (i, px) in bgra.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = (i % w, i / w);
        let ink = (y % 24 < 14) && ((x / 9 + y / 24 * 7) % 5 != 0) && x > 120;
        let v = if ink { 40 } else { 238 };
        px.copy_from_slice(&[v, v, v, 255]);
    }
    for (i, px) in bgra.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = (i % w, i / w);
        if (200..520).contains(&y) && (400..800).contains(&x) && (x / 7 + n as usize).is_multiple_of(3) && y % 24 < 14 {
            px.copy_from_slice(&[200, 80, 20, 255]);
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    ScreenOnly,
    Overlay { filter: bool },
    CameraFile,
}

struct Report {
    bytes: usize,
    frames: usize,
    pictures: usize,
    render_us: f64,
    convert_us: f64,
    encode_us: f64,
    stream: Vec<u8>,
    /// The noise-free luma of every encoded camera-file frame, to compare the decode with.
    refs: Vec<u8>,
}

fn run(mode: Mode, seconds: u64, fps: u32, cam_fps: u32, sigma: f32, quality: Quality) -> Report {
    let size = if mode == Mode::CameraFile { CAM } else { SCREEN };
    let mut encoder = platform::camera_encoder(size, fps).expect("a Media Foundation H.264 encoder");
    let mut scheduler = if mode == Mode::CameraFile {
        Scheduler::camera_file(quality, size, fps)
    } else {
        Scheduler::new(quality, size, fps)
    };
    let mut canvas = Canvas::new(size.0, size.1);
    let mut renderer = CameraRenderer::new(size);
    renderer.set_layout(&CameraLayout::default()).unwrap();
    if mode == (Mode::Overlay { filter: true }) {
        renderer.set_denoise(true);
    }
    let mut screen = vec![0u8; (SCREEN.0 * SCREEN.1 * 4) as usize];
    let mut report = Report {
        bytes: 0,
        frames: 0,
        pictures: 0,
        render_us: 0.0,
        convert_us: 0.0,
        encode_us: 0.0,
        stream: Vec::new(),
        refs: Vec::new(),
    };
    let mut sink_bytes = 0usize;
    let (poll, cam_step, type_step) = (1_000_000_000 / (fps as i64 * 8), 1_000_000_000 / cam_fps as i64, 500_000_000);
    let (mut layers, mut seen, mut typed): (Vec<Layer>, u64, i64) = (Vec::new(), u64::MAX, -1);
    let (mut changed, mut camera_changed, mut hold, mut last_pts) = (Some(Change::WHOLE), false, 0i64, -1i64);
    let mut t = 0i64;
    while t < seconds as i64 * 1_000_000_000 {
        t += poll;
        if t < hold {
            continue;
        }
        if mode != Mode::CameraFile && t / type_step != typed {
            typed = t / type_step;
            desktop(typed as u64, &mut screen);
            let dirty = [Rect { x: 400, y: 200, w: 400, h: 320 }];
            let view = FrameView {
                format: PixelFormat::Bgra,
                w: SCREEN.0,
                h: SCREEN.1,
                stride: SCREEN.0 as usize * 4,
                data: &screen,
                dirty: if typed == 0 { &[] } else { &dirty },
            };
            let c = Instant::now();
            canvas.set_screen(&view);
            report.convert_us += c.elapsed().as_secs_f64() * 1e6;
            changed = merge(changed, Some(Change::of(SCREEN.0, SCREEN.1, view.dirty)));
        }
        let number = (t / cam_step) as u64;
        let fresh = number != seen;
        if mode != Mode::ScreenOnly && fresh {
            seen = number;
            report.pictures += 1;
            let nv12 = camera_picture(number, sigma);
            let cam = FrameView {
                format: PixelFormat::Nv12,
                w: CAM.0,
                h: CAM.1,
                stride: CAM.0 as usize,
                data: &nv12,
                dirty: &[],
            };
            if mode == Mode::CameraFile {
                // What CameraFeed lends: the NV12 picture as it is, which the canvas copies.
                let c = Instant::now();
                canvas.set_screen(&cam);
                report.convert_us += c.elapsed().as_secs_f64() * 1e6;
                changed = Some(Change::WHOLE);
            } else {
                let c = Instant::now();
                layers = renderer.render(&cam).into_iter().collect();
                report.render_us += c.elapsed().as_secs_f64() * 1e6;
                camera_changed = true;
            }
        }
        if t <= last_pts {
            continue;
        }
        if let Some(hint) = scheduler.tick(t, changed, camera_changed) {
            let c = Instant::now();
            let frame = canvas.compose(&layers);
            report.convert_us += c.elapsed().as_secs_f64() * 1e6;
            let c = Instant::now();
            let stream = &mut report.stream;
            let mut sink = |p: VideoPacket| {
                sink_bytes += p.data.len();
                stream.extend_from_slice(&p.data);
                Ok(())
            };
            encoder.encode(frame, t, hint, &mut sink).unwrap();
            report.encode_us += c.elapsed().as_secs_f64() * 1e6;
            scheduler.spent(std::mem::take(&mut sink_bytes));
            report.frames += 1;
            if mode == Mode::CameraFile && std::env::var("CAMSIZE_DUMP").is_ok() {
                report.refs.extend_from_slice(&camera_picture(seen, 0.0)[..(CAM.0 * CAM.1) as usize]);
            }
            hold = t + scheduler.rest(t);
            last_pts = t;
            (changed, camera_changed) = (None, false);
        }
    }
    let mut sink = |p: VideoPacket| {
        report.stream.extend_from_slice(&p.data);
        Ok(())
    };
    encoder.finish(&mut sink).unwrap();
    report.bytes = report.stream.len();
    report
}

fn main() {
    let args: Vec<f32> = std::env::args().skip(1).map(|a| a.parse().unwrap()).collect();
    let (seconds, fps, cam_fps, sigma) = (
        args.first().map_or(20, |&v| v as u64),
        args.get(1).map_or(30, |&v| v as u32),
        args.get(2).map_or(30, |&v| v as u32),
        args.get(3).copied().unwrap_or(3.0),
    );
    println!(
        "synthetic scene, {seconds} s, record {fps} fps, camera {cam_fps} fps, sensor sigma {sigma}; encoder {}",
        platform::camera_encoder((1280, 720), 30).unwrap().name()
    );
    println!(
        "{:<22} {:>10} {:>8} {:>9} {:>11} {:>10} {:>10}",
        "case", "KB/min", "frames", "pictures", "render ms", "conv ms", "enc ms"
    );
    for (name, mode) in [
        ("screen only", Mode::ScreenOnly),
        ("overlay", Mode::Overlay { filter: false }),
        ("overlay + denoise", Mode::Overlay { filter: true }),
        ("camera file", Mode::CameraFile),
    ] {
        // CAMSIZE_QP=<16..40> fixes the quantiser instead of Automatic.
        let quality = std::env::var("CAMSIZE_QP")
            .ok()
            .map_or(Quality::Automatic, |q| Quality::Custom(((q.parse::<u32>().unwrap() - 16) * 100 / 24) as u8));
        let r = run(mode, seconds, fps, cam_fps, sigma, quality);
        let per = |us: f64, n: usize| if n == 0 { 0.0 } else { us / n as f64 / 1000.0 };
        println!(
            "{name:<22} {:>10.0} {:>8} {:>9} {:>11.2} {:>10.2} {:>10.2}",
            r.bytes as f64 / 1000.0 * 60.0 / seconds as f64,
            r.frames,
            r.pictures,
            per(r.render_us, r.pictures),
            per(r.convert_us, r.frames),
            per(r.encode_us, r.frames),
        );
        if let Ok(dir) = std::env::var("CAMSIZE_DUMP") {
            let stem = name.replace([' ', '+'], "_");
            fs::write(format!("{dir}/{stem}.h264"), &r.stream).unwrap();
            if !r.refs.is_empty() {
                fs::write(format!("{dir}/{stem}.ref.gray"), &r.refs).unwrap();
            }
        }
    }
}
