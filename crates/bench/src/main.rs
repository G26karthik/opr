mod h264;
#[cfg(windows)]
mod live;

use opr_bench::convert::{bgra_to_yuv, bgra_to_yuv_mt, frame_size, Pix, Range};
use opr_bench::scenes::{Kind, Scene};
use opr_bench::{chroma, metrics};
use std::io::{Read, Write};
use std::time::Instant;

fn usage() -> ! {
    eprintln!(
        "opr-bench: synthetic screen-content generator and metrics

  opr-bench gen <scene> <w> <h> <fps> <seconds> [--pix nv12|bgra|i420] [--range limited|full] [--seed N] [--threads N] [--marker]
        raw frames to stdout (pipe into ffmpeg -f rawvideo -pix_fmt <pix> -s WxH -r FPS -i -); --marker draws the frame
        number as the live player does
  opr-bench speed <scene> <w> <h> [--frames N]
        render + NV12 convert cost per frame (real-time check)
  opr-bench metric <scene> <w> <h> <fps> <seconds> [--seed N] [--range limited|full] [--per-frame file.csv] [--marker] [--pts file]
        reads decoded NV12 frames on stdin, compares with the regenerated reference, prints one JSON line;
        with --pts (one time in ns per decoded frame) a frame stays on screen until the next one, as a viewer sees it
  opr-bench plan <scene> <w> <h> <fps> <seconds> --qp-motion A --qp-refine B [--hold-ms 200] [--min-area 0.0..1.0] [--qp-first Q] [--zones] [--out file]
        per-frame QP plan for the static-refinement experiment: qpfile lines, or an x264 --zones string (+ stats on stderr)
  opr-bench dirty <scene> <w> <h> <fps> <seconds>
        per-second fraction of frames with changes and dirty area (dirty-rect statistics)
  opr-bench chroma <scene> <w> <h> [--frames 0,100,200]
        RGB error of limited/full range and 4:2:0 chroma subsampling (no codec)
  opr-bench play <scene> --seconds N --fps 30|60 [--display \\\\.\\DISPLAYn] [--log file.csv]
        shows the scene in real time in a borderless topmost window over a whole display, with a frame marker (Windows)
  opr-bench analyze <scene> <w> <h> <fps> [--threads N]
        reads decoded NV12 frames on stdin; per frame: marker found, quality against the reference picture (CSV on stdout)
  opr-bench oh264 <scene> <w> <h> <fps> <seconds> [options]
        encode with the openh264 crate (see src/h264.rs)
scenes: {}",
        Kind::ALL.map(|k| k.name()).join(" ")
    );
    std::process::exit(2)
}

struct Args {
    pos: Vec<String>,
    flags: std::collections::HashMap<String, String>,
}
impl Args {
    fn parse(v: &[String]) -> Args {
        let mut pos = vec![];
        let mut flags = std::collections::HashMap::new();
        let mut i = 0;
        while i < v.len() {
            if let Some(k) = v[i].strip_prefix("--") {
                if i + 1 < v.len() && !v[i + 1].starts_with("--") {
                    flags.insert(k.to_string(), v[i + 1].clone());
                    i += 2;
                } else {
                    flags.insert(k.to_string(), "1".into());
                    i += 1;
                }
            } else {
                pos.push(v[i].clone());
                i += 1;
            }
        }
        Args { pos, flags }
    }
    fn p<T: std::str::FromStr>(&self, i: usize) -> T {
        self.pos.get(i).and_then(|s| s.parse().ok()).unwrap_or_else(|| usage())
    }
    fn f<T: std::str::FromStr>(&self, k: &str, d: T) -> T {
        self.flags.get(k).and_then(|s| s.parse().ok()).unwrap_or(d)
    }
    fn range(&self) -> Range {
        match self.flags.get("range").map(|s| s.as_str()) {
            Some("full") => Range::Full,
            _ => Range::Limited,
        }
    }
    fn scene(&self) -> Scene {
        let kind = Kind::parse(&self.pos[0]).unwrap_or_else(|| usage());
        Scene::new(kind, self.p(1), self.p(2), self.f("seed", 1u64))
    }
}

/// Which frames differ from their predecessor, and the number the live player draws into each: the latest of those up to it.
fn timeline(scene: &Scene, fps: f64, n: u64) -> (Vec<bool>, Vec<u16>) {
    let changed: Vec<bool> = (0..n).map(|f| !scene.dirty(f, fps).is_empty()).collect();
    let mut version = 0;
    let numbers = changed
        .iter()
        .enumerate()
        .map(|(f, &c)| {
            if c {
                version = f as u16;
            }
            version
        })
        .collect();
    (changed, numbers)
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.is_empty() {
        usage();
    }
    let a = Args::parse(&argv[1..]);
    match argv[0].as_str() {
        "gen" => cmd_gen(&a),
        "speed" => cmd_speed(&a),
        "metric" => cmd_metric(&a),
        "plan" => cmd_plan(&a),
        "dirty" => cmd_dirty(&a),
        "chroma" => cmd_chroma(&a),
        "play" => cmd_play(&a),
        "analyze" => cmd_analyze(&a),
        "oh264" => h264::run(&a.pos, &a.flags),
        "affinity" => h264::affinity(&argv[1..]),
        _ => usage(),
    }
}

fn cmd_gen(a: &Args) {
    let scene = a.scene();
    let (w, h) = (scene.w as usize, scene.h as usize);
    let (fps, secs): (f64, f64) = (a.p(3), a.p(4));
    let pix = match a.flags.get("pix").map(|s| s.as_str()).unwrap_or("nv12") {
        "bgra" => Pix::Bgra,
        "i420" => Pix::I420,
        _ => Pix::Nv12,
    };
    let range = a.range();
    let n = (fps * secs).round() as u64;
    let mut bgra = vec![0u8; w * h * 4];
    let mut out = vec![0u8; frame_size(pix, w, h)];
    let numbers = a.flags.contains_key("marker").then(|| timeline(&scene, fps, n).1);
    let stdout = std::io::stdout();
    let mut so = std::io::BufWriter::with_capacity(1 << 22, stdout.lock());
    for f in 0..n {
        scene.render(f, fps, &mut bgra, w * 4);
        if let Some(numbers) = &numbers {
            opr_bench::marker::draw(&mut bgra, w * 4, numbers[f as usize]);
        }
        let buf: &[u8] = if pix == Pix::Bgra {
            &bgra
        } else {
            bgra_to_yuv_mt(&bgra, w * 4, w, h, range, pix == Pix::I420, &mut out, a.f("threads", 2usize));
            &out
        };
        if so.write_all(buf).is_err() {
            return; // downstream closed
        }
    }
    let _ = so.flush();
}

fn cmd_speed(a: &Args) {
    let scene = a.scene();
    let (w, h) = (scene.w as usize, scene.h as usize);
    let n: u64 = a.f("frames", 300);
    let mut bgra = vec![0u8; w * h * 4];
    let mut yuv = vec![0u8; w * h * 3 / 2];
    let (mut tr, mut tc) = (vec![], vec![]);
    for f in 0..n {
        let t0 = Instant::now();
        scene.render(f * 2, 60.0, &mut bgra, w * 4);
        let t1 = Instant::now();
        bgra_to_yuv(&bgra, w * 4, w, h, Range::Limited, false, &mut yuv);
        tr.push((t1 - t0).as_secs_f64() * 1e3);
        tc.push(t1.elapsed().as_secs_f64() * 1e3);
    }
    let st = |v: &mut Vec<f64>| {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        (v[v.len() / 2], v[v.len() * 99 / 100], v[v.len() - 1])
    };
    let (r, c) = (st(&mut tr), st(&mut tc));
    println!("{} {}x{}: render ms median {:.2} p99 {:.2} max {:.2} | nv12 convert ms median {:.2} p99 {:.2} max {:.2}", scene.kind.name(), w, h, r.0, r.1, r.2, c.0, c.1, c.2);
}

fn percentile_low(v: &[f64], frac: f64) -> f64 {
    // mean of the worst frac of values (CVaR style)
    let mut s: Vec<f64> = v.iter().copied().filter(|x| x.is_finite()).collect();
    if s.is_empty() {
        return f64::NAN;
    }
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let k = ((s.len() as f64 * frac).ceil() as usize).max(1);
    s[..k].iter().sum::<f64>() / k as f64
}
fn mean(v: &[f64]) -> f64 {
    let s: Vec<f64> = v.iter().copied().filter(|x| x.is_finite()).collect();
    if s.is_empty() { f64::NAN } else { s.iter().sum::<f64>() / s.len() as f64 }
}

fn cmd_metric(a: &Args) {
    let scene = a.scene();
    let (w, h) = (scene.w as usize, scene.h as usize);
    let (fps, secs): (f64, f64) = (a.p(3), a.p(4));
    let range = a.range();
    let n = (fps * secs).round() as u64;
    let fsz = frame_size(Pix::Nv12, w, h);
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(2, 8);
    let (changed, numbers) = timeline(&scene, fps, n);
    let numbers = a.flags.contains_key("marker").then_some(numbers);
    // Time of every decoded frame in ns. Without it frame k is the picture of tick k.
    let pts: Option<Vec<i64>> = a.flags.get("pts").map(|p| {
        std::fs::read_to_string(p).unwrap().lines().map(|l| l.trim().parse().expect("a time in ns")).collect()
    });
    let shown = |k: u64| match &pts {
        None => Some(k as usize),
        Some(p) => p.partition_point(|&t| t <= (k as f64 * 1e9 / fps) as i64).checked_sub(1),
    };
    let mut stdin = std::io::stdin().lock();
    let (mut loaded, mut current) = (0usize, None);
    let mut all: Vec<metrics::FrameMetrics> = vec![];
    let mut decoded = vec![]; // decoded frame shown at each tick
    let mut f = 0u64;
    'outer: while f < n {
        let mut batch: Vec<std::sync::Arc<Vec<u8>>> = vec![];
        let mut eof = false;
        while batch.len() < threads && f + (batch.len() as u64) < n {
            let Some(want) = shown(f + batch.len() as u64) else {
                eof = true;
                break;
            };
            while loaded <= want {
                let mut buf = vec![0u8; fsz];
                if stdin.read_exact(&mut buf).is_err() {
                    eof = true;
                    break;
                }
                current = Some(std::sync::Arc::new(buf));
                loaded += 1;
            }
            if loaded <= want {
                break;
            }
            batch.push(current.clone().unwrap());
            decoded.push(want);
        }
        if batch.is_empty() {
            break 'outer;
        }
        let base = f;
        let res: Vec<metrics::FrameMetrics> = std::thread::scope(|s| {
            let hs: Vec<_> = batch
                .iter()
                .enumerate()
                .map(|(i, dec)| {
                    let (scene, numbers) = (&scene, &numbers);
                    s.spawn(move || {
                        let mut bgra = vec![0u8; w * h * 4];
                        let mut yuv = vec![0u8; fsz];
                        scene.render(base + i as u64, fps, &mut bgra, w * 4);
                        if let Some(numbers) = numbers {
                            opr_bench::marker::draw(&mut bgra, w * 4, numbers[(base as usize) + i]);
                        }
                        bgra_to_yuv(&bgra, w * 4, w, h, range, false, &mut yuv);
                        metrics::frame_metrics(&yuv, dec, w, h)
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        f += res.len() as u64;
        all.extend(res);
        if eof {
            break;
        }
    }
    if let Some(p) = a.flags.get("per-frame") {
        // since_ms: time since the picture last changed, shown: index of the decoded frame on screen.
        let mut s = String::from("frame,psnr_y,psnr_edge,ssim_edge,gms_edge,psnr_uv_edge,since_ms,shown\n");
        let mut last = 0;
        for (i, m) in all.iter().enumerate() {
            if changed[i] {
                last = i;
            }
            let since = ((i - last) as f64 * 1000.0 / fps).round();
            s += &format!("{i},{:.3},{:.3},{:.5},{:.5},{:.3},{since},{}\n", m.psnr_y, m.psnr_edge, m.ssim_edge, m.gms_edge, m.psnr_uv_edge, decoded[i]);
        }
        std::fs::write(p, s).unwrap();
    }
    let col = |g: fn(&metrics::FrameMetrics) -> f64| all.iter().map(g).collect::<Vec<_>>();
    let (py, pe, se, ge, pc) = (col(|m| m.psnr_y), col(|m| m.psnr_edge), col(|m| m.ssim_edge), col(|m| m.gms_edge), col(|m| m.psnr_uv_edge));
    println!(
        "{{\"frames\":{},\"expected\":{},\"psnr_y\":{:.3},\"psnr_edge\":{:.3},\"ssim_edge\":{:.5},\"gms_edge\":{:.5},\"psnr_uv_edge\":{:.3},\"psnr_edge_w5\":{:.3},\"ssim_edge_w5\":{:.5},\"gms_edge_w5\":{:.5},\"edge_frac\":{:.4}}}",
        all.len(),
        n,
        mean(&py),
        mean(&pe),
        mean(&se),
        mean(&ge),
        mean(&pc),
        percentile_low(&pe, 0.05),
        percentile_low(&se, 0.05),
        percentile_low(&ge, 0.05),
        mean(&col(|m| m.edge_frac))
    );
}

fn cmd_dirty(a: &Args) {
    let scene = a.scene();
    let (fps, secs): (f64, f64) = (a.p(3), a.p(4));
    let n = (fps * secs).round() as u64;
    let total = (scene.w * scene.h) as f64;
    let (mut changed, mut area) = (0u64, 0f64);
    for f in 1..n {
        let d = scene.dirty(f, fps);
        if !d.is_empty() {
            changed += 1;
            area += d.iter().map(|r| r.w as f64 * r.h as f64).sum::<f64>().min(total) / total;
        }
    }
    println!("{} frames_with_change={:.3} mean_dirty_area_when_changed={:.3}", scene.kind.name(), changed as f64 / (n - 1) as f64, area / changed.max(1) as f64);
}

fn cmd_plan(a: &Args) {
    let scene = a.scene();
    let (fps, secs): (f64, f64) = (a.p(3), a.p(4));
    let n = (fps * secs).round() as u64;
    let (qm, qr): (i32, i32) = (a.f("qp-motion", 30), a.f("qp-refine", 22));
    let qf: i32 = a.f("qp-first", qr);
    let hold = ((a.f("hold-ms", 200.0f64) / 1000.0 * fps).round() as u64).max(1);
    // frames whose dirty area is below this fraction of the screen count as 'static' (local edits keep the base QP)
    let min_area: f64 = a.f("min-area", 0.0);
    let total = (scene.w * scene.h) as f64;
    let mut out = String::new();
    let mut qps: Vec<i32> = vec![];
    let (mut static_run, mut refined) = (0u64, true);
    let (mut n_motion, mut n_refine) = (0, 0);
    for f in 0..n {
        let area = if f == 0 { 1.0 } else { scene.dirty(f, fps).iter().map(|r| r.w as f64 * r.h as f64).sum::<f64>().min(total) / total };
        let changed = f == 0 || (area > 0.0 && area >= min_area);
        let (ty, qp);
        if f == 0 {
            ty = 'K';
            qp = qf;
            refined = true;
        } else if changed {
            static_run = 0;
            refined = false;
            ty = '-';
            qp = qm;
            n_motion += 1;
        } else {
            static_run += 1;
            if !refined && static_run >= hold {
                refined = true;
                ty = '-';
                qp = qr;
                n_refine += 1;
            } else {
                ty = '-';
                qp = if refined { qr } else { qm };
            }
        }
        out += &format!("{f} {ty} {qp}\n");
        qps.push(qp);
    }
    if a.flags.contains_key("zones") {
        // x264 --zones string (works through ffmpeg -x264-params zones=...; qpfile is CLI-only)
        let mut z = vec![];
        let mut s = 0;
        for i in 1..=qps.len() {
            if i == qps.len() || qps[i] != qps[s] {
                z.push(format!("{s},{},q={}", i - 1, qps[s]));
                s = i;
            }
        }
        out = z.join("/");
    }
    eprintln!("frames {n}: changed {n_motion}, refinements {n_refine}");
    match a.flags.get("out") {
        Some(p) => std::fs::write(p, out).unwrap(),
        None => print!("{out}"),
    }
}

fn cmd_chroma(a: &Args) {
    let scene = a.scene();
    let frames: Vec<u64> = a.flags.get("frames").map(|s| s.split(',').filter_map(|x| x.parse().ok()).collect()).unwrap_or(vec![60, 200]);
    let rows = chroma::run(&scene, a.f("fps", 30.0), &frames);
    for r in rows {
        println!(
            "{},{},psnr_all={:.2},psnr_edge={:.2},mae_edge={:.3},bad_edge={:.4},psnr_coloredge={:.2},mae_coloredge={:.3},bad_coloredge={:.4}",
            scene.kind.name(), r.variant, r.all.psnr(), r.edge.psnr(), r.edge.mae(), r.edge.bad_frac(), r.color_edge.psnr(), r.color_edge.mae(), r.color_edge.bad_frac()
        );
    }
}

#[cfg(windows)]
fn cmd_play(a: &Args) {
    let options = live::Options {
        kind: Kind::parse(a.pos.first().map_or("", |s| s)).unwrap_or_else(|| usage()),
        seconds: a.f("seconds", 10.0),
        fps: a.f("fps", 30),
        display: a.flags.get("display").cloned(),
        log: a.flags.get("log").cloned(),
    };
    if let Err(e) = live::play(options) {
        eprintln!("play: {e}");
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn cmd_play(_: &Args) {
    eprintln!("play: only on Windows");
    std::process::exit(1);
}

fn cmd_analyze(a: &Args) {
    let scene = a.scene();
    let out = std::io::stdout().lock();
    let result = opr_bench::analyze::run(&scene, a.p(3), a.f("threads", 2usize), std::io::stdin().lock(), std::io::BufWriter::new(out));
    if let Err(e) = result {
        eprintln!("analyze: {e}");
        std::process::exit(1);
    }
}
