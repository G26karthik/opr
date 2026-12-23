//! Long-term references on the hardware encoders (physical hardware only; both tests are ignored).
//!
//! `ltr_probe` asks the encoder directly: two 1080p pictures alternate in segments of 30 frames with a small
//! change on every frame, at a fixed quantiser, the kept picture is marked once and asked for on every return.
//! `ltr_end_to_end` runs the same scene through the real `Scheduler`, `Refs` and encoder with and without
//! long-term references. OPR_LTR_DIR is the directory for the streams; ffmpeg decodes them and the luma is
//! compared with the pictures that went in. OPR_LTR_CODEC=av1 runs `ltr_end_to_end` with AV1. OPR_LTR_GPU limits the run to AMD or NVIDIA (NVIDIA needs a test
//! executable that exports NvOptimusEnablement, see docs/research/compression.md).

use super::*;
use std::{
    fs::File,
    io::Read,
    process::{Command, Stdio},
};
use windows::Win32::{
    Media::MediaFoundation::{
        CODECAPI_AVEncVideoLTRBufferControl, CODECAPI_AVEncVideoMarkLTRFrame, CODECAPI_AVEncVideoMaxNumRefFrame,
        CODECAPI_AVEncVideoUseLTRFrame,
    },
    System::Variant::VARIANT,
};
use windows::core::GUID;

const SEGMENT: usize = 30;
const SEGMENTS: usize = 6;
const QP: u8 = 26;
const N: usize = SEGMENT * SEGMENTS;
const SIZE: (u32, u32) = (1920, 1080);
const FPS: u32 = 30;
const W: usize = SIZE.0 as usize;
const H: usize = SIZE.1 as usize;

/// Dense text-like cells on a plain background, so the picture costs what a screen of text costs.
fn base(dark: bool) -> Vec<u8> {
    let ([bg, fg], mut x) = if dark {
        ([[40u8, 30, 30], [140, 230, 120]], 0x1234_5678_9ABC_DEF1u64)
    } else {
        ([[255, 255, 255], [30, 30, 30]], 0x9E37_79B9_7F4A_7C15u64)
    };
    let mut p = vec![0u8; W * H * 4];
    for cy in 0..H / 18 {
        for cx in 0..W / 10 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            for py in 0..18 {
                for px in 0..10 {
                    let on = x % 4 != 0 && px < 8 && x >> (8 * (py / 3).min(7) + px) & 1 == 1;
                    let [b, g, r] = if on { fg } else { bg };
                    let at = ((cy * 18 + py) * W + cx * 10 + px) * 4;
                    p[at..at + 4].copy_from_slice(&[b, g, r, 255]);
                }
            }
        }
    }
    p
}

/// Frame \`i\` of the sequence: picture A or B by segment, and a 64x64 block that differs on every frame.
fn frame(i: usize, (a, b): (&[u8], &[u8]), out: &mut [u8]) {
    out.copy_from_slice(if (i / SEGMENT).is_multiple_of(2) { a } else { b });
    let mut x = 0x2545_F491u32 ^ (i as u32).wrapping_mul(0x9E37_79B9);
    for py in 0..64 {
        for px in 0..64 {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            let at = ((900 + py) * W + 1600 + px) * 4;
            out[at..at + 4].copy_from_slice(&[(x >> 24) as u8, (x >> 16) as u8, (x >> 8) as u8, 255]);
        }
    }
}

fn luma(bgra: &[u8]) -> Vec<u8> {
    bgra.as_chunks::<4>()
        .0
        .iter()
        .map(|p| (16 + (16 * u32::from(p[0]) + 157 * u32::from(p[1]) + 47 * u32::from(p[2])) / 256) as u8)
        .collect()
}

fn psnr(a: &[u8], b: &[u8]) -> f64 {
    let mse = a.iter().zip(b).map(|(a, b)| (i32::from(*a) - i32::from(*b)).pow(2) as f64).sum::<f64>() / a.len() as f64;
    10.0 * (255.0 * 255.0 / mse.max(1e-9)).log10()
}

fn number(v: &VARIANT) -> String {
    u32::try_from(v)
        .map(|n| n.to_string())
        .or_else(|_| u64::try_from(v).map(|n| n.to_string()))
        .unwrap_or_else(|_| "?".into())
}

fn put(codec: &ICodecAPI, key: &GUID, value: u32) -> std::result::Result<(), String> {
    unsafe { codec.SetValue(key, &VARIANT::from(value)) }.map_err(|e| e.to_string())
}

/// What the encoder says about the properties, read raw because the wrapper turns S_FALSE into Ok.
fn support(codec: &ICodecAPI) -> String {
    let keys = [
        ("LTRBufferControl", CODECAPI_AVEncVideoLTRBufferControl),
        ("MarkLTRFrame", CODECAPI_AVEncVideoMarkLTRFrame),
        ("UseLTRFrame", CODECAPI_AVEncVideoUseLTRFrame),
        ("MaxNumRefFrame", CODECAPI_AVEncVideoMaxNumRefFrame),
    ];
    let mut text = Vec::new();
    for (name, key) in keys {
        let supported = unsafe {
            (windows::core::Interface::vtable(codec).IsSupported)(windows::core::Interface::as_raw(codec), &key)
        };
        let (mut lo, mut hi, mut step) = (VARIANT::default(), VARIANT::default(), VARIANT::default());
        let range = match unsafe { codec.GetParameterRange(&key, &mut lo, &mut hi, &mut step) } {
            Ok(()) => format!("{}..{} step {}", number(&lo), number(&hi), number(&step)),
            Err(e) => format!("no range ({:#x})", e.code().0),
        };
        let value = unsafe { codec.GetValue(&key) }
            .map(|v| number(&v))
            .unwrap_or_else(|e| format!("no value ({:#x})", e.code().0));
        text.push(format!("{name}: IsSupported {:#x}, range {range}, value {value}", supported.0));
    }
    text.join("\n    ")
}

struct Report {
    sizes: Vec<usize>,
    keys: usize,
    decoded: usize,
    errors: String,
    psnr: Vec<f64>,
}

/// Writes the stream, decodes it with ffmpeg and compares the luma of every frame with what went in.
fn decode(
    name: &str,
    codec: VideoCodec,
    stream: &[u8],
    sizes: Vec<usize>,
    keys: usize,
) -> std::result::Result<Report, String> {
    std::fs::write(name, stream).map_err(|e| e.to_string())?;
    let log = format!("{name}.log");
    let format = if codec == VideoCodec::Av1 { "obu" } else { "h264" };
    // The crop drops the rows the AMD AV1 encoder adds below 1080 lines.
    let crop = format!("crop={W}:{H}:0:0");
    let mut child = Command::new("ffmpeg")
        .args(["-v", "error", "-f", format, "-i", name, "-vf", &crop, "-f", "rawvideo", "-pix_fmt", "yuv420p", "-"])
        .stdout(Stdio::piped())
        .stderr(File::create(&log).map_err(|e| e.to_string())?)
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut out = child.stdout.take().expect("piped");
    let (a, b) = (base(false), base(true));
    let mut picture = vec![0u8; W * H * 4];
    let mut raw = vec![0u8; W * H * 3 / 2];
    let mut psnrs = Vec::new();
    while out.read_exact(&mut raw).is_ok() {
        frame(psnrs.len(), (&a, &b), &mut picture);
        psnrs.push(psnr(&luma(&picture), &raw[..W * H]));
    }
    let _ = child.wait();
    let errors = std::fs::read_to_string(&log).unwrap_or_default();
    Ok(Report {
        sizes,
        keys,
        decoded: psnrs.len(),
        errors: errors.lines().take(3).collect::<Vec<_>>().join(" | "),
        psnr: psnrs,
    })
}

fn print(label: &str, r: &Report) {
    let returns: Vec<usize> = (2..SEGMENTS).map(|s| r.sizes[s * SEGMENT]).collect();
    let mean = r.psnr.iter().sum::<f64>() / r.psnr.len().max(1) as f64;
    println!(
        "{label}: total {} bytes, {} key, return frames {returns:?} (sum {}), decoded {}/{N}, PSNR mean {mean:.2} dB, ffmpeg: {}",
        r.sizes.iter().sum::<usize>(),
        r.keys,
        returns.iter().sum::<usize>(),
        r.decoded,
        if r.errors.is_empty() { "no errors" } else { &r.errors },
    );
}

struct Variant {
    name: &'static str,
    /// LTR frames the application controls; 0 leaves LTR off.
    slots: u32,
    /// Ask for the kept picture on the first frame of every return.
    reuse: bool,
    /// Allow every slot on a return, not only the one that holds the picture.
    any: bool,
}

/// The encoder asked directly: A and B are marked once each, 5 frames into their first segment.
fn run(vendor: u32, v: &Variant, dir: &str) -> std::result::Result<Report, String> {
    let refused = std::cell::Cell::new(false);
    let setup = |c: &ICodecAPI| {
        if v.slots > 0
            && let Err(e) = put(c, &CODECAPI_AVEncVideoLTRBufferControl, v.slots | 1 << 16)
        {
            println!("    LTRBufferControl refused: {e}");
            refused.set(true);
        }
    };
    let pending = Pending::default();
    let mut hw = hardware_with(vendor, pending.clone(), VideoCodec::H264, &setup);
    if refused.get() {
        return Err("LTRBufferControl refused".into());
    }
    hw.encoder.ltr = None;
    let codec = hw.encoder.codec().clone();
    let key_at = std::env::var("OPR_LTR_KEY").ok().and_then(|k| k.parse::<usize>().ok());
    let (mut sizes, mut keys, mut stream) = (Vec::new(), 0, Vec::new());
    let mut sink = |p: VideoPacket| {
        sizes.push(p.data.len());
        keys += usize::from(p.key);
        stream.extend_from_slice(&p.data);
        Ok(())
    };
    let (a, b) = (base(false), base(true));
    let mut picture = vec![0u8; W * H * 4];
    for i in 0..N {
        frame(i, (&a, &b), &mut picture);
        *pending.borrow_mut() = Some(picture.clone());
        hw.update().map_err(|e| e.to_string())?;
        let target = hw.encoder.acquire(&mut sink).map_err(|e| e.to_string())?;
        hw.composer.render(&hw.screen, hw.fresh, &[], target).map_err(|e| e.to_string())?;
        hw.fresh = false;
        let (segment, at) = (i / SEGMENT, i % SEGMENT);
        if v.slots > 0 && segment < 2 && at == 5 {
            put(&codec, &CODECAPI_AVEncVideoMarkLTRFrame, segment as u32)?;
        }
        if v.reuse && segment >= 2 && at == 0 {
            let slots = if v.any { (1 << v.slots) - 1 } else { 1 << (segment % 2) };
            put(&codec, &CODECAPI_AVEncVideoUseLTRFrame, slots | 1 << 16)?;
        }
        let hint = FrameHint { key: i == 0 || key_at == Some(i), qp: QP, camera: 0 };
        hw.encoder.submit(i as i64 * 1_000_000_000 / 30, hint, &mut sink).map_err(|e| e.to_string())?;
    }
    hw.finish(&mut sink).map_err(|e| e.to_string())?;
    drop(sink);
    decode(&format!("{dir}/{vendor:x}_{}.h264", v.name.replace(' ', "_")), VideoCodec::H264, &stream, sizes, keys)
}

/// The same scene through the real scheduler and the product's own reference logic.
fn end_to_end(vendor: u32, codec: VideoCodec, long_term: bool, dir: &str) -> std::result::Result<Report, String> {
    let pending = Pending::default();
    let mut hw = hardware(vendor, pending.clone(), codec);
    if !long_term {
        hw.encoder.ltr = None;
    } else if hw.encoder.ltr.is_none() {
        return Err("this encoder reports no long-term reference support".into());
    }
    let mut scheduler = Scheduler::new(Quality::Automatic, SIZE, FPS);
    let spent = std::cell::Cell::new(0);
    let (mut sizes, mut keys, mut stream) = (Vec::new(), 0, Vec::new());
    let mut sink = |p: VideoPacket| {
        spent.set(spent.get() + p.data.len());
        sizes.push(p.data.len());
        keys += usize::from(p.key);
        stream.extend_from_slice(&p.data);
        Ok(())
    };
    let (a, b) = (base(false), base(true));
    let mut picture = vec![0u8; W * H * 4];
    for i in 0..N {
        frame(i, (&a, &b), &mut picture);
        *pending.borrow_mut() = Some(picture.clone());
        let change = hw.update().map_err(|e| e.to_string())?;
        let pts = i as i64 * 1_000_000_000 / i64::from(FPS);
        if let Some(hint) = scheduler.tick(pts, change, false) {
            hw.encode(&[], pts, hint, &mut sink).map_err(|e| e.to_string())?;
            scheduler.spent(spent.take());
        }
    }
    hw.finish(&mut sink).map_err(|e| e.to_string())?;
    drop(sink);
    if let Some(ltr) = hw.encoder.ltr.as_mut() {
        // The picture is the last one uploaded; a warm-up call creates the staging texture.
        ltr.reader.look(&hw.gpu, &hw.screen).map_err(|e| e.to_string())?;
        let start = std::time::Instant::now();
        for _ in 0..100 {
            ltr.reader.look(&hw.gpu, &hw.screen).map_err(|e| e.to_string())?;
        }
        println!("    thumbnail: {:.3} ms per look", start.elapsed().as_secs_f64() * 10.0);
    } else if long_term {
        println!("    long-term references were switched off by an encoder error");
    }
    let kind = if long_term { "ltr" } else { "plain" };
    let name = format!("{dir}/{vendor:x}_e2e_{kind}.{}", if codec == VideoCodec::Av1 { "obu" } else { "h264" });
    decode(&name, codec, &stream, sizes, keys)
}

fn gpus() -> Vec<(&'static str, u32)> {
    [("AMD", 0x1002), ("NVIDIA", 0x10DE)]
        .into_iter()
        .filter(|(gpu, vendor)| {
            let wanted = std::env::var("OPR_LTR_GPU").map_or(true, |only| only == *gpu);
            if wanted && adapter(*vendor).is_none() {
                println!("{gpu}: no adapter");
            }
            wanted && adapter(*vendor).is_some()
        })
        .collect()
}

#[test]
#[ignore = "physical hardware; OPR_LTR_DIR is the output directory"]
fn ltr_probe() {
    init_com();
    let dir = std::env::var("OPR_LTR_DIR").expect("OPR_LTR_DIR is not set");
    let variants = [
        Variant { name: "baseline", slots: 0, reuse: false, any: false },
        Variant { name: "ltr2 mark only", slots: 2, reuse: false, any: false },
        Variant { name: "ltr2 reuse", slots: 2, reuse: true, any: false },
        Variant { name: "ltr2 reuse any", slots: 2, reuse: true, any: true },
    ];
    for (gpu, vendor) in gpus() {
        let hw = hardware(vendor, Pending::default(), VideoCodec::H264);
        println!("{gpu} ({}):\n    {}", hw.encoder.name, support(hw.encoder.codec()));
        drop(hw);
        for v in &variants {
            match run(vendor, v, &dir) {
                Err(e) => println!("{gpu} {}: {e}", v.name),
                Ok(r) => print(&format!("{gpu} {}", v.name), &r),
            }
        }
    }
}

#[test]
#[ignore = "physical hardware; OPR_LTR_DIR is the output directory"]
fn ltr_end_to_end() {
    init_com();
    let dir = std::env::var("OPR_LTR_DIR").expect("OPR_LTR_DIR is not set");
    let codec =
        if std::env::var("OPR_LTR_CODEC").is_ok_and(|c| c == "av1") { VideoCodec::Av1 } else { VideoCodec::H264 };
    for (gpu, vendor) in gpus() {
        for long_term in [false, true] {
            match end_to_end(vendor, codec, long_term, &dir) {
                Err(e) => println!("{gpu} long-term {long_term}: {e}"),
                Ok(r) => {
                    print(&format!("{gpu} {}", if long_term { "with long-term references" } else { "without" }), &r);
                    assert_eq!(r.decoded, N, "{gpu}: every frame decodes");
                    assert!(r.errors.is_empty(), "{gpu}: {}", r.errors);
                }
            }
        }
    }
}
