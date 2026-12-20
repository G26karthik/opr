//! Does the hardware H.264 encoder honour a region-of-interest quantiser delta? (physical hardware; ignored)
//! Same method as the AMD measurement of docs/research/compression.md section 9.2: 8 frames of textured moving
//! content with a textured 480x270 sprite at 1400,700, one key frame then P frames, CQP, a ROI_AREA on every
//! sample, decoded with ffmpeg, luma PSNR against the BT.709 limited-range Y of the source, split by the sprite.
//! OPR_ROI_DIR is the output directory, OPR_ROI_GPU is AMD or NVIDIA (default NVIDIA).

use super::*;
use crate::frame::Rect;
use std::{
    io::Read,
    process::{Command, Stdio},
};
use windows::Win32::Media::MediaFoundation::{CODECAPI_AVEncVideoDirtyRectEnabled, CODECAPI_AVEncVideoROIEnabled};

const FRAMES: usize = 8;
const W: usize = 1920;
const H: usize = 1080;
const SPRITE: Rect = Rect { x: 1400, y: 700, w: 480, h: 270 };

fn noise(x: &mut u32) -> u8 {
    *x ^= *x << 13;
    *x ^= *x >> 17;
    *x ^= *x << 5;
    (*x >> 24) as u8
}

/// A textured, moving background (smooth gradients plus noise that is the same from frame to frame but slides
/// sideways) and a textured sprite of independent noise.
fn picture(i: usize) -> Vec<u8> {
    let mut p = vec![255u8; W * H * 4];
    let mut seed = 0x1357_9BDFu32;
    let base: Vec<u8> = (0..W * 2).map(|_| noise(&mut seed) / 3).collect();
    for y in 0..H {
        for x in 0..W {
            let n = base[(x + i * 3) % (W * 2)] as usize + base[(x * 7 + y * 13 + i * 5) % (W * 2)] as usize / 2;
            let v = (x + y + i * 4) / 8 % 128 + n;
            let at = (y * W + x) * 4;
            p[at..at + 3].copy_from_slice(&[(v + 20) as u8, (v / 2 + 60) as u8, (255 - v.min(255)) as u8]);
        }
    }
    let mut s = 0x2468_ACE1u32 ^ (i as u32).wrapping_mul(0x9E37_79B9);
    for y in SPRITE.y as usize..(SPRITE.y as usize + SPRITE.h as usize) {
        for x in SPRITE.x as usize..(SPRITE.x as usize + SPRITE.w as usize) {
            let at = (y * W + x) * 4;
            p[at..at + 3].copy_from_slice(&[noise(&mut s), noise(&mut s), noise(&mut s)]);
        }
    }
    p
}

fn luma(bgra: &[u8]) -> Vec<u8> {
    bgra.as_chunks::<4>()
        .0
        .iter()
        .map(|p| (16 + (16 * u32::from(p[0]) + 157 * u32::from(p[1]) + 47 * u32::from(p[2])) / 256) as u8)
        .collect()
}

fn mse(a: &[u8], b: &[u8], inside: bool) -> f64 {
    let (mut sum, mut n) = (0.0, 0u64);
    for y in 0..H {
        for x in 0..W {
            let in_rect = x >= SPRITE.x as usize
                && x < (SPRITE.x + SPRITE.w as i32) as usize
                && y >= SPRITE.y as usize
                && y < (SPRITE.y + SPRITE.h as i32) as usize;
            if in_rect == inside {
                sum += (f64::from(a[y * W + x]) - f64::from(b[y * W + x])).powi(2);
                n += 1;
            }
        }
    }
    10.0 * (255.0 * 255.0 / (sum / n as f64).max(1e-9)).log10()
}

struct Result_ {
    bytes: usize,
    inside: f64,
    outside: f64,
    ms: f64,
}

/// `delta` None leaves the camera out; the encoder takes the area from the product path (`camera`), with the
/// quantiser counted as raised. `qp` is the fixed quantiser.
fn run(vendor: u32, delta: Option<i32>, qp: u8, dir: &str) -> std::result::Result<Result_, String> {
    let pending = Pending::default();
    let mut hw = hardware(vendor, pending.clone(), VideoCodec::H264);
    hw.encoder.ltr = None;
    hw.encoder.base_qp = 0;
    hw.encoder.camera(delta.map(|_| SPRITE));
    hw.encoder.camera_delta = delta.unwrap_or(0);
    let mut spent = Duration::ZERO;
    let (mut sizes, mut stream) = (Vec::new(), Vec::new());
    let mut sink = |p: VideoPacket| {
        sizes.push(p.data.len());
        stream.extend_from_slice(&p.data);
        Ok(())
    };
    for i in 0..FRAMES {
        *pending.borrow_mut() = Some(picture(i));
        hw.update().map_err(|e| e.to_string())?;
        let started = Instant::now();
        let target = hw.encoder.acquire(&mut sink).map_err(|e| e.to_string())?;
        hw.composer.render(&hw.screen, hw.fresh, &[], target).map_err(|e| e.to_string())?;
        hw.fresh = false;
        hw.encoder
            .submit(i as i64 * 1_000_000_000 / 30, FrameHint { key: i == 0, qp }, &mut sink)
            .map_err(|e| e.to_string())?;
        spent += started.elapsed();
    }
    hw.finish(&mut sink).map_err(|e| e.to_string())?;
    drop(sink);
    let name = format!("{dir}/roi_{vendor:x}_{}_{qp}.h264", delta.map_or("none".into(), |d| d.to_string()));
    std::fs::write(&name, &stream).map_err(|e| e.to_string())?;
    let mut child = Command::new("ffmpeg")
        .args(["-v", "error", "-f", "h264", "-i", &name, "-f", "rawvideo", "-pix_fmt", "yuv420p", "-"])
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut out = child.stdout.take().expect("piped");
    let mut raw = vec![0u8; W * H * 3 / 2];
    let (mut inside, mut outside, mut n) = (0.0, 0.0, 0);
    while n < FRAMES && out.read_exact(&mut raw).is_ok() {
        let source = luma(&picture(n));
        inside += mse(&source, &raw[..W * H], true);
        outside += mse(&source, &raw[..W * H], false);
        n += 1;
    }
    let _ = child.wait();
    if n != FRAMES {
        return Err(format!("decoded {n}/{FRAMES}"));
    }
    Ok(Result_ {
        bytes: sizes.iter().sum(),
        inside: inside / n as f64,
        outside: outside / n as f64,
        ms: spent.as_secs_f64() * 1000.0 / FRAMES as f64,
    })
}

#[test]
#[ignore = "physical hardware; OPR_ROI_DIR is the output directory"]
fn roi_probe() {
    init_com();
    let dir = std::env::var("OPR_ROI_DIR").expect("OPR_ROI_DIR is not set");
    let (gpu, vendor) = match std::env::var("OPR_ROI_GPU").as_deref() {
        Ok("AMD") => ("AMD", 0x1002),
        _ => ("NVIDIA", 0x10DE),
    };
    {
        let hw = hardware(vendor, Pending::default(), VideoCodec::H264);
        let c = hw.encoder.codec();
        for (name, key) in
            [("ROIEnabled", CODECAPI_AVEncVideoROIEnabled), ("DirtyRectEnabled", CODECAPI_AVEncVideoDirtyRectEnabled)]
        {
            let s =
                unsafe { (windows::core::Interface::vtable(c).IsSupported)(windows::core::Interface::as_raw(c), &key) };
            println!("{gpu} ({}): {name} IsSupported {:#x}", hw.encoder.name, s.0);
        }
    }
    let deltas: Vec<Option<i32>> = std::env::var("OPR_ROI_DELTAS")
        .map_or(vec![None, Some(0), Some(-4), Some(-8), Some(-12), Some(-25), Some(4), Some(8), Some(25)], |v| {
            v.split(',').map(|d| d.parse().ok()).collect()
        });
    let qps: Vec<u8> =
        std::env::var("OPR_ROI_QPS").map_or(vec![34, 42], |v| v.split(',').filter_map(|q| q.parse().ok()).collect());
    for &qp in &qps {
        for &d in &deltas {
            match run(vendor, d, qp, &dir) {
                Ok(r) => println!(
                    "{gpu} qp {qp} delta {d:?}: {} bytes, inside {:.2} dB, outside {:.2} dB, {:.1} ms/frame",
                    r.bytes, r.inside, r.outside, r.ms
                ),
                Err(e) => println!("{gpu} qp {qp} delta {d:?}: {e}"),
            }
        }
    }
}
