//! Timing of the CPU compositor and the camera renderer: `cargo run --release --example compose_bench`.

use opr_engine::{
    camera::{CameraLayout, CameraRenderer},
    frame::{FrameView, Image, Layer, PixelFormat},
    soft::Canvas,
};
use std::{sync::Arc, time::Instant};

fn time(name: &str, mut f: impl FnMut()) {
    let mut ms: Vec<f64> = (0..41)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    ms.sort_by(f64::total_cmp);
    println!("{name:<40} median {:6.2} ms  min {:6.2}  max {:6.2}", ms[20], ms[0], ms[40]);
}

fn bgra(w: usize, h: usize) -> Vec<u8> {
    (0..w * h * 4).map(|i| (i * 7 + i / 5003) as u8).collect()
}

fn main() {
    for ((sw, sh), (ow, oh)) in [
        ((1920, 1080), (1920, 1080)),
        ((3840, 2160), (3840, 2160)),
        ((2560, 1440), (1920, 1080)),
        ((3840, 2160), (1920, 1080)),
    ] {
        let data = bgra(sw, sh);
        let mut canvas = Canvas::new(ow, oh);
        let frame = FrameView {
            format: PixelFormat::Bgra,
            w: sw as u32,
            h: sh as u32,
            stride: sw * 4,
            data: &data,
            dirty: &[],
        };
        time(&format!("convert {sw}x{sh} -> {ow}x{oh}"), || canvas.set_screen(&frame));
    }
    let mut canvas = Canvas::new(1920, 1080);
    let screen = bgra(1920, 1080);
    canvas.set_screen(&FrameView {
        format: PixelFormat::Bgra,
        w: 1920,
        h: 1080,
        stride: 1920 * 4,
        data: &screen,
        dirty: &[],
    });
    let image = Arc::new(Image { w: 300, h: 300, data: vec![128; 300 * 300 * 4] });
    let mut x = 0;
    time("compose 300x300 sprite, moving, 1080p", || {
        x = (x + 7) % 1500;
        canvas.compose(&[Layer { image: image.clone(), x, y: 400 }]);
    });

    let (w, h) = (1280, 720);
    let nv12: Vec<u8> = (0..w * h * 3 / 2).map(|i| (i * 13) as u8).collect();
    let cam = FrameView { format: PixelFormat::Nv12, w: w as u32, h: h as u32, stride: w, data: &nv12, dirty: &[] };
    let mut renderer = CameraRenderer::new((1920, 1080));
    renderer.set_layout(&CameraLayout::default()).unwrap();
    time("camera 720p NV12 -> circle (~300 px)", || {
        renderer.render(&cam).unwrap();
    });
}
