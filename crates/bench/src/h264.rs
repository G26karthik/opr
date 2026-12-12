//! Encode through the openh264 crate (Cisco OpenH264, BSD, built from source). Output: raw Annex-B .h264.
use opr_bench::convert::{bgra_to_yuv, Range};
use opr_bench::scenes::{Kind, Scene};
use openh264::encoder::{BitRate, Complexity, Encoder, EncoderConfig, FrameRate, FrameType, IntraFramePeriod, QpRange, RateControlMode, UsageType, VuiConfig};
use openh264::formats::YUVSlices;
use openh264::{OpenH264API, Timestamp};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::time::Instant;
use openh264_sys2::{SEncParamExt, ENCODER_OPTION_SVC_ENCODE_PARAM_EXT};

#[cfg(windows)]
mod sys {
    #[repr(C)]
    #[derive(Default)]
    pub struct Ft {
        lo: u32,
        hi: u32,
    }
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn GetProcessTimes(h: isize, c: *mut Ft, e: *mut Ft, k: *mut Ft, u: *mut Ft) -> i32;
        fn SetProcessAffinityMask(h: isize, mask: usize) -> i32;
    }
    /// user+kernel CPU seconds of this process
    pub fn cpu_secs() -> f64 {
        let (mut c, mut e, mut k, mut u) = (Ft::default(), Ft::default(), Ft::default(), Ft::default());
        unsafe { GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u) };
        let t = |f: &Ft| ((f.hi as u64) << 32 | f.lo as u64) as f64 * 1e-7;
        t(&k) + t(&u)
    }
    pub fn set_affinity(mask: usize) -> bool {
        unsafe { SetProcessAffinityMask(GetCurrentProcess(), mask) != 0 }
    }
}
#[cfg(not(windows))]
mod sys {
    pub fn cpu_secs() -> f64 {
        0.0
    }
    pub fn set_affinity(_m: usize) -> bool {
        false
    }
}
pub use sys::set_affinity;

fn nv12_to_i420(nv: &[u8], w: usize, h: usize, out: &mut [u8]) {
    out[..w * h].copy_from_slice(&nv[..w * h]);
    let (u, v) = out[w * h..].split_at_mut(w * h / 4);
    for i in 0..w * h / 4 {
        u[i] = nv[w * h + 2 * i];
        v[i] = nv[w * h + 2 * i + 1];
    }
}

pub fn run(pos: &[String], flags: &HashMap<String, String>) {
    let kind = Kind::parse(&pos[0]).expect("scene");
    let (w, h): (usize, usize) = (pos[1].parse().unwrap(), pos[2].parse().unwrap());
    let (fps, secs): (f64, f64) = (pos[3].parse().unwrap(), pos[4].parse().unwrap());
    let n = (fps * secs).round() as usize;
    let g = |k: &str, d: &str| flags.get(k).cloned().unwrap_or(d.to_string());
    let full = g("range", "limited") == "full";
    // frame source: NV12 reference file (preferred, keeps generation out of the CPU numbers) or live render
    let mut src: Box<dyn FnMut(usize, &mut [u8])> = if let Some(p) = flags.get("ref") {
        let mut f = std::io::BufReader::with_capacity(1 << 22, std::fs::File::open(p).expect("ref file"));
        let mut nv = vec![0u8; w * h * 3 / 2];
        Box::new(move |_, out| {
            f.read_exact(&mut nv).expect("ref too short");
            nv12_to_i420(&nv, w, h, out);
        })
    } else {
        let scene = Scene::new(kind, w as i32, h as i32, g("seed", "1").parse().unwrap());
        let mut bgra = vec![0u8; w * h * 4];
        Box::new(move |i, out| {
            scene.render(i as u64, fps, &mut bgra, w * 4);
            bgra_to_yuv(&bgra, w * 4, w, h, if full { Range::Full } else { Range::Limited }, true, out);
        })
    };
    let usage = match g("usage", "screen").as_str() {
        "camera" => UsageType::CameraVideoRealTime,
        "screen-nonrt" => UsageType::ScreenContentNonRealTime,
        "camera-nonrt" => UsageType::CameraVideoNonRealTime,
        _ => UsageType::ScreenContentRealTime,
    };
    let rc = match g("rc", "quality").as_str() {
        "bitrate" => RateControlMode::Bitrate,
        "off" => RateControlMode::Off,
        "buffer" => RateControlMode::Bufferbased,
        _ => RateControlMode::Quality,
    };
    let (mut qmin, mut qmax): (u8, u8) = (g("qp-min", "0").parse().unwrap(), g("qp-max", "51").parse().unwrap());
    if let Some(p) = flags.get("plan") {
        let q: u8 = std::fs::read_to_string(p).expect("plan").lines().next().unwrap().split_whitespace().nth(2).unwrap().parse().unwrap();
        qmin = q;
        qmax = q;
    }
    let kbps: u32 = g("kbps", "5000").parse().unwrap();
    let gop: u32 = g("gop", "0").parse().unwrap();
    let toggle = |k: &str, d: bool| flags.get(k).map(|v| v != "0").unwrap_or(d);
    let mut cfg = EncoderConfig::new()
        .usage_type(usage)
        .rate_control_mode(rc)
        .bitrate(BitRate::from_bps(kbps * 1000))
        .max_frame_rate(FrameRate::from_hz(fps as f32))
        .qp(QpRange::new(qmin, qmax))
        .skip_frames(toggle("skip", false))
        .adaptive_quantization(toggle("aq", true))
        .background_detection(toggle("bg", true))
        .scene_change_detect(toggle("scd", true))
        .long_term_reference(toggle("ltr", false))
        .intra_frame_period(IntraFramePeriod::from_num_frames(gop))
        .num_threads(g("threads", "1").parse().unwrap())
        .complexity(match g("complexity", "medium").as_str() {
            "low" => Complexity::Low,
            "high" => Complexity::High,
            _ => Complexity::Medium,
        });
    cfg = cfg.vui(if full { VuiConfig::bt709_full() } else { VuiConfig::bt709() });
    // optional per-frame QP plan ("frame type qp" lines from "opr-bench plan"): QP range is re-pinned before each frame via
    // ENCODER_OPTION_SVC_ENCODE_PARAM_EXT (OpenH264 does not reset/IDR for QP-range changes)
    let plan: Option<Vec<u8>> = flags.get("plan").map(|p| std::fs::read_to_string(p).expect("plan").lines().map(|l| l.split_whitespace().nth(2).unwrap().parse().unwrap()).collect());
    let mut cur_qp: Option<u8> = None;
    let mut enc = Encoder::with_api_config(OpenH264API::from_source(), cfg).expect("encoder");
    let mut out = std::io::BufWriter::new(std::fs::File::create(g("out", "out.h264")).expect("out"));
    let mut yuv = vec![0u8; w * h * 3 / 2];
    // prep cost (read + convert) measured separately so it can be subtracted from CPU time
    let (mut bytes, mut keyframes, mut skipped) = (0usize, 0usize, 0usize);
    let (mut enc_wall, mut prep_wall) = (0f64, 0f64);
    let cpu0 = sys::cpu_secs();
    let t_all = Instant::now();
    let mut prep_cpu_marks = 0f64;
    for i in 0..n {
        let c0 = sys::cpu_secs();
        let t0 = Instant::now();
        src(i, &mut yuv);
        prep_wall += t0.elapsed().as_secs_f64();
        prep_cpu_marks += sys::cpu_secs() - c0;
        let (y, rest) = yuv.split_at(w * h);
        let (u, v) = rest.split_at(w * h / 4);
        let frame = YUVSlices::new((y, u, v), (w, h), (w, w / 2, w / 2));
        if let Some(pl) = &plan {
            let q = pl[i];
            if i == 0 {
                // the encoder is created lazily on the first frame: encode it once, pin the QP, then redo frame 0 as the real IDR
                let _ = enc.encode_at(&frame, Timestamp::ZERO).expect("warm-up");
                set_qp(&mut enc, q);
                enc.force_intra_frame();
            } else if cur_qp != Some(q) {
                set_qp(&mut enc, q);
            }
            cur_qp = Some(q);
        }
        let t1 = Instant::now();
        let bs = enc.encode_at(&frame, Timestamp::from_millis((i as f64 * 1000.0 / fps) as u64)).expect("encode");
        enc_wall += t1.elapsed().as_secs_f64();
        match bs.frame_type() {
            FrameType::IDR | FrameType::I => keyframes += 1,
            FrameType::Skip => skipped += 1,
            _ => {}
        }
        let before = bytes;
        let mut tmp = vec![];
        bs.write_vec(&mut tmp);
        bytes += tmp.len();
        let _ = before;
        out.write_all(&tmp).unwrap();
    }
    out.flush().unwrap();
    let cpu = sys::cpu_secs() - cpu0;
    println!(
        "{{\"frames\":{n},\"bytes\":{bytes},\"keyframes\":{keyframes},\"skipped\":{skipped},\"enc_wall_s\":{enc_wall:.3},\"enc_fps\":{:.2},\"cpu_s_total\":{cpu:.3},\"cpu_s_prep\":{prep_cpu_marks:.3},\"cpu_s_enc\":{:.3},\"wall_s_total\":{:.3},\"prep_wall_s\":{prep_wall:.3}}}",
        n as f64 / enc_wall,
        (cpu - prep_cpu_marks).max(0.0),
        t_all.elapsed().as_secs_f64()
    );
}

/// Re-pin the QP of a running encoder (min = max = q, and the RC-off layer QP) without resetting it.
#[allow(unused_assignments)] // p is read through the raw pointer
fn set_qp(enc: &mut Encoder, q: u8) {
    unsafe {
        let raw = enc.raw_api();
        let mut p = SEncParamExt::default();
        let ptr = &mut p as *mut _ as *mut std::ffi::c_void;
        assert_eq!(raw.get_option(ENCODER_OPTION_SVC_ENCODE_PARAM_EXT, ptr), 0);
        p.iMinQp = q as i32;
        p.iMaxQp = q as i32;
        p.sSpatialLayers[0].iDLayerQp = q as i32;
        assert_eq!(raw.set_option(ENCODER_OPTION_SVC_ENCODE_PARAM_EXT, ptr), 0);
    }
}

/// opr-bench affinity <hexmask> <cmd> [args..]: run cmd with the given CPU affinity mask (children inherit it).
pub fn affinity(args: &[String]) -> ! {
    let mask = usize::from_str_radix(args[0].trim_start_matches("0x"), 16).expect("hex mask");
    if !set_affinity(mask) {
        eprintln!("SetProcessAffinityMask failed");
        std::process::exit(3);
    }
    let st = std::process::Command::new(&args[1]).args(&args[2..]).status().expect("spawn");
    std::process::exit(st.code().unwrap_or(1));
}
