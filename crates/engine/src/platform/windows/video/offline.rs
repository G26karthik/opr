//! The scheduling policy against the real encoders without a screen: raw BGRA pictures from stdin, 30 per
//! second, go through the real `Scheduler` on a virtual clock and the real encoder, and the stream
//! and its times are written out. Driven by crates/bench/scripts/offline.py, which also measures.
//!
//! OPR_OFFLINE_OUT is the path prefix of the output files (.h264, .pts, .csv), OPR_OFFLINE_ENCODER is
//! `amd`, `nvidia` or `soft`, OPR_OFFLINE_QUALITY is `compact`, `automatic`, `high` or `maximum`.
//! OPR_OFFLINE_CODEC=av1 (hardware only) writes an AV1 stream with OBU framing into the .h264 file.

use super::*;
use crate::{
    frame::{FrameView, PixelFormat},
    platform::Quality,
    schedule::Scheduler,
    soft::SoftwarePath,
    video::{CpuCapture, VideoCodec, VideoPacket},
};
use std::{
    cell::{Cell, RefCell},
    io::Read,
    rc::Rc,
    sync::LazyLock,
    time::{Duration, Instant},
};
use windows::Win32::{
    Graphics::{
        Direct3D11::*,
        Dxgi::{Common::DXGI_FORMAT_B8G8R8A8_UNORM, CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1},
    },
    Media::MediaFoundation::ICodecAPI,
};

mod ltr;
mod roi;

/// Tells hybrid-graphics drivers that this process wants the fast GPU (exported with /EXPORT).
#[unsafe(no_mangle)]
pub static NvOptimusEnablement: u32 = 1;

/// The picture size and the rate: 1080p30 unless OPR_OFFLINE_SIZE (WxH) and OPR_OFFLINE_FPS say otherwise.
static SIZE: LazyLock<(u32, u32)> = LazyLock::new(|| {
    std::env::var("OPR_OFFLINE_SIZE")
        .ok()
        .and_then(|v| v.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))))
        .unwrap_or((1920, 1080))
});
static FPS: LazyLock<u32> =
    LazyLock::new(|| std::env::var("OPR_OFFLINE_FPS").ok().and_then(|v| v.parse().ok()).unwrap_or(30));

/// The picture the harness has handed over and `update` has not taken yet.
type Pending = Rc<RefCell<Option<Vec<u8>>>>;

struct Feed(Pending);

impl CpuCapture for Feed {
    fn latest(&mut self, lend: &mut dyn FnMut(FrameView)) -> Result<bool> {
        let Some(data) = self.0.borrow_mut().take() else { return Ok(false) };
        lend(FrameView {
            format: PixelFormat::Bgra,
            color: Default::default(),
            w: SIZE.0,
            h: SIZE.1,
            stride: SIZE.0 as usize * 4,
            data: &data,
            dirty: &[],
        });
        Ok(true)
    }

    fn name(&self) -> String {
        "offline".into()
    }
}

/// `Pipeline` without the capture: the screen texture is filled from `pending`.
struct Hardware {
    encoder: Encoder,
    composer: Composer,
    screen: capture::Screen,
    gpu: Gpu,
    pending: Pending,
    fresh: bool,
    /// The picture before the last one, to measure what changed, and the change not yet encoded.
    previous: Vec<u8>,
    change: Option<Change>,
    /// The camera rectangle of a presenter clip (OPR_OFFLINE_CAMERA=x,y,w,h), drawn into the pictures already.
    camera: Option<Rect>,
}

fn camera_from_env() -> Option<Rect> {
    let v = std::env::var("OPR_OFFLINE_CAMERA").ok()?;
    let n: Vec<u32> = v.split(',').map(|n| n.parse().expect("x,y,w,h")).collect();
    Some(Rect { x: n[0] as i32, y: n[1] as i32, w: n[2], h: n[3] })
}

/// Whether two pictures of `SIZE` differ inside and outside `r`.
fn differs(a: &[u8], b: &[u8], r: Rect) -> (bool, bool) {
    let (mut inside, mut outside) = (false, false);
    let row = SIZE.0 as usize * 4;
    for (y, (a, b)) in a.chunks_exact(row).zip(b.chunks_exact(row)).enumerate() {
        if (r.y as usize..r.y as usize + r.h as usize).contains(&y) {
            let (from, to) = (r.x as usize * 4, (r.x as usize + r.w as usize) * 4);
            inside |= a[from..to] != b[from..to];
            outside |= a[..from] != b[..from] || a[to..] != b[to..];
        } else {
            outside |= a != b;
        }
    }
    (inside, outside)
}

/// Share of the 32x32 tiles that differ between two pictures of `SIZE`.
fn changed(a: &[u8], b: &[u8]) -> f32 {
    const TILE: usize = 32;
    let (w, h) = (SIZE.0 as usize, SIZE.1 as usize);
    let (mut diff, mut all) = (0, 0);
    for ty in (0..h).step_by(TILE) {
        for tx in (0..w).step_by(TILE) {
            all += 1;
            let (x1, y1) = ((tx + TILE).min(w), (ty + TILE).min(h));
            diff += usize::from(
                (ty..y1).any(|y| a[(y * w + tx) * 4..(y * w + x1) * 4] != b[(y * w + tx) * 4..(y * w + x1) * 4]),
            );
        }
    }
    diff as f32 / all as f32
}

impl VideoPath for Hardware {
    fn update(&mut self) -> Result<Option<Change>> {
        let Some(data) = self.pending.borrow_mut().take() else { return Ok(None) };
        unsafe { self.gpu.ctx.UpdateSubresource(&self.screen.tex, 0, None, data.as_ptr().cast(), SIZE.0 * 4, 0) };
        self.fresh = true;
        let area = if self.previous.is_empty() { 1.0 } else { changed(&self.previous, &data) };
        self.previous = data;
        self.change = crate::video::merge(self.change, (area > 0.0).then_some(Change { area }));
        // shortcut: the scheduler is told the whole picture changed, as before; the measured area only feeds the
        // long-term references, so existing offline results stay comparable. Upgrade when the scheduler matters here.
        Ok(Some(Change::WHOLE))
    }

    fn encode(&mut self, layers: &[Layer], pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        let target = self.encoder.acquire(&mut *sink)?;
        self.composer.render(&self.screen, self.fresh, layers, target)?;
        self.fresh = false;
        self.encoder.camera(self.camera);
        self.encoder.retain(&self.gpu, &self.screen, self.change.take(), hint.key);
        self.encoder.submit(pts, hint, sink)
    }

    fn finish(&mut self, sink: PacketSink) -> Result<()> {
        self.encoder.finish(sink)
    }

    fn size(&self) -> (u32, u32) {
        *SIZE
    }

    fn name(&self) -> String {
        format!("{}, {}", self.gpu.name, self.encoder.name)
    }
}

fn adapter(vendor: u32) -> Option<IDXGIAdapter1> {
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.unwrap();
    (0..)
        .map_while(|i| unsafe { factory.EnumAdapters1(i) }.ok())
        .find(|a| unsafe { a.GetDesc1() }.unwrap().VendorId == vendor)
}

fn hardware(vendor: u32, pending: Pending, codec: VideoCodec) -> Hardware {
    hardware_with(vendor, pending, codec, &|_| {})
}

fn hardware_with(vendor: u32, pending: Pending, codec: VideoCodec, setup: &dyn Fn(&ICodecAPI)) -> Hardware {
    // OPR_OFFLINE_CHEAPER=1 opens the encoder without its effort setting, to measure what the setting costs.
    let cheaper = std::env::var("OPR_OFFLINE_CHEAPER").is_ok_and(|v| v == "1");
    let adapter = adapter(vendor).expect("there is an adapter of this vendor");
    let gpu = Gpu::on(&adapter).unwrap();
    let mut encoder = Encoder::open_with(Some(&gpu), codec, *SIZE, *FPS, cheaper, setup).unwrap();
    encoder.test().unwrap();
    let composer = Composer::new(&gpu, *SIZE).unwrap();
    let bind = D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET;
    let tex = compose::texture(&gpu.dev, *SIZE, DXGI_FORMAT_B8G8R8A8_UNORM, bind, None).unwrap();
    let mut srv = None;
    unsafe { gpu.dev.CreateShaderResourceView(&tex, None, Some(&mut srv)) }.unwrap();
    let screen = capture::Screen::whole(tex, srv, *SIZE);
    Hardware {
        encoder,
        composer,
        screen,
        gpu,
        pending,
        fresh: true,
        previous: Vec::new(),
        change: None,
        camera: camera_from_env(),
    }
}

#[test]
#[ignore = "driven by crates/bench/scripts/offline.py"]
fn offline() {
    init_com();
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"));
    let out = var("OPR_OFFLINE_OUT");
    let quality = match var("OPR_OFFLINE_QUALITY").as_str() {
        "compact" => Quality::Compact,
        "automatic" => Quality::Automatic,
        "high" => Quality::High,
        "maximum" => Quality::Maximum,
        other => panic!("quality {other}"),
    };
    let codec =
        if std::env::var("OPR_OFFLINE_CODEC").is_ok_and(|c| c == "av1") { VideoCodec::Av1 } else { VideoCodec::H264 };
    let pending = Pending::default();
    let mut path: Box<dyn VideoPath> = match var("OPR_OFFLINE_ENCODER").as_str() {
        "amd" => Box::new(hardware(0x1002, pending.clone(), codec)),
        "nvidia" => Box::new(hardware(0x10DE, pending.clone(), codec)),
        "soft" => {
            let encoder = cpu::SoftMft::open(*SIZE, *FPS).unwrap();
            Box::new(SoftwarePath::new(Feed(pending.clone()), encoder, SIZE.0, SIZE.1))
        }
        other => panic!("encoder {other}"),
    };
    let mut scheduler = Scheduler::new(quality, *SIZE, *FPS);
    let spent = Cell::new(0);
    let mut packets: Vec<VideoPacket> = Vec::new();
    let mut hints = Vec::new();
    let mut sink = |p: VideoPacket| {
        spent.set(spent.get() + p.data.len());
        packets.push(p);
        Ok(())
    };
    let (mut now_picture, mut last_picture) =
        (vec![0u8; (SIZE.0 * SIZE.1 * 4) as usize], vec![0u8; (SIZE.0 * SIZE.1 * 4) as usize]);
    let mut spent_encoding = Duration::ZERO;
    let mut stdin = std::io::stdin().lock();
    let rect = camera_from_env();
    for tick in 0.. {
        if stdin.read_exact(&mut now_picture).is_err() {
            break;
        }
        let changed = tick == 0 || now_picture != last_picture;
        if changed {
            *pending.borrow_mut() = Some(now_picture.clone());
            std::mem::swap(&mut now_picture, &mut last_picture);
        }
        let mut change = path.update().unwrap();
        // With a camera, what changed inside its rectangle is the camera's and the rest the screen's.
        let mut camera = false;
        if let Some(rect) = rect.filter(|_| changed && tick > 0) {
            let (inside, outside) = differs(&now_picture, &last_picture, rect);
            (camera, change) = (inside, change.filter(|_| outside));
        }
        let pts = tick * 1_000_000_000 / i64::from(*FPS);
        if let Some(hint) = scheduler.tick(pts, change, camera) {
            let start = Instant::now();
            path.encode(&[], pts, hint, &mut sink).unwrap();
            spent_encoding += start.elapsed();
            scheduler.spent(spent.take());
            hints.push(hint);
        }
    }
    let start = Instant::now();
    path.finish(&mut sink).unwrap();
    spent_encoding += start.elapsed();
    let name = path.name();
    drop(sink);
    assert_eq!(packets.len(), hints.len(), "one packet per frame");
    let stream: Vec<u8> = packets.iter().flat_map(|p| p.data.iter().copied()).collect();
    std::fs::write(format!("{out}.h264"), stream).unwrap();
    let times: Vec<String> = packets.iter().map(|p| p.pts.to_string()).collect();
    std::fs::write(format!("{out}.pts"), times.join("\n")).unwrap();
    let rows: Vec<String> = packets
        .iter()
        .zip(&hints)
        .map(|(p, h)| format!("{},{},{},{}", p.pts, p.data.len(), u8::from(p.key), h.qp))
        .collect();
    std::fs::write(format!("{out}.csv"), format!("pts,bytes,key,qp\n{}\n", rows.join("\n"))).unwrap();
    // Wall time of encode and finish per frame: what the encoder (and the drawing before it) needs when it is fed flat out.
    let ms = spent_encoding.as_secs_f64() * 1000.0 / packets.len() as f64;
    println!(
        "{name}: {} frames, {} bytes, {ms:.2} ms per frame",
        packets.len(),
        packets.iter().map(|p| p.data.len()).sum::<usize>()
    );
}

/// One noisy picture at QP 16 and at QP 40 through the real path of each encoder of this machine: when the
/// encoder says it follows the quantiser, the finer one must come out clearly larger.
#[test]
fn the_quantiser_changes_the_size() {
    init_com();
    for which in ["amd", "av1", "soft"] {
        let pending = Pending::default();
        let mut path: Box<dyn VideoPath> = match which {
            "soft" => {
                let encoder = cpu::SoftMft::open(*SIZE, *FPS).unwrap();
                Box::new(SoftwarePath::new(Feed(pending.clone()), encoder, SIZE.0, SIZE.1))
            }
            _ if adapter(0x1002).is_none() => {
                println!("no AMD adapter: not tested");
                continue;
            }
            "av1" if !adapter(0x1002).and_then(|a| Gpu::on(&a).ok()).is_some_and(|gpu| encode::has_av1(&gpu)) => {
                println!("no AV1 encoder: not tested");
                continue;
            }
            "av1" => Box::new(hardware(0x1002, pending.clone(), VideoCodec::Av1)),
            _ => Box::new(hardware(0x1002, pending.clone(), VideoCodec::H264)),
        };
        let mut x = 0x9E37_79B9u32;
        *pending.borrow_mut() = Some(
            (0..SIZE.0 * SIZE.1 * 4)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 17;
                    x ^= x << 5;
                    (x >> 24) as u8
                })
                .collect(),
        );
        path.update().unwrap();
        let mut sizes = Vec::new();
        let mut sink = |p: VideoPacket| {
            sizes.push(p.data.len());
            Ok(())
        };
        for (i, qp) in [16u8, 40].into_iter().enumerate() {
            path.encode(&[], i as i64 * 33_333_333, FrameHint { key: true, qp, camera: 0 }, &mut sink).unwrap();
        }
        path.finish(&mut sink).unwrap();
        let name = path.name();
        println!("{name}: QP 16 gives {} bytes, QP 40 gives {}", sizes[0], sizes[1]);
        if !name.contains(encode::QUALITY_SCALE) {
            assert!(sizes[0] > sizes[1] * 3 / 2, "{name} reports the quantiser and ignores it: {sizes:?}");
        }
    }
}
