//! Reads decoded NV12 frames of a recording, finds the marker in each, and compares the frame
//! with the reference picture the marker names. One CSV row per frame, in recorded order.
use crate::{
    convert::{Pix, Range, bgra_to_yuv, frame_size},
    marker, metrics,
    scenes::Scene,
};
use std::{
    io::{self, ErrorKind, Read, Write},
    thread,
};

/// The reference as a recorder would have seen it: scene frame `n` with its own marker.
pub fn reference(scene: &Scene, n: u16, fps: f64) -> Vec<u8> {
    let (w, h) = (scene.w as usize, scene.h as usize);
    let mut bgra = vec![0u8; w * h * 4];
    scene.render(u64::from(n), fps, &mut bgra, w * 4);
    marker::draw(&mut bgra, w * 4, n);
    let mut yuv = vec![0u8; frame_size(Pix::Nv12, w, h)];
    bgra_to_yuv(&bgra, w * 4, w, h, Range::Limited, false, &mut yuv);
    yuv
}

fn row(scene: &Scene, fps: f64, decoded: &[u8]) -> String {
    let (w, h) = (scene.w as usize, scene.h as usize);
    let Some(n) = marker::read(&decoded[..w * h], w) else { return "-1,,,,,".into() };
    let m = metrics::frame_metrics(&reference(scene, n, fps), decoded, w, h, true);
    format!("{n},{:.3},{:.3},{:.5},{:.5},{:.3}", m.psnr_y, m.psnr_edge, m.ssim_edge, m.gms_edge, m.psnr_uv_edge)
}

pub fn run(scene: &Scene, fps: f64, threads: usize, mut input: impl Read, mut out: impl Write) -> io::Result<()> {
    let size = frame_size(Pix::Nv12, scene.w as usize, scene.h as usize);
    writeln!(out, "frame,marker,psnr_y,psnr_edge,ssim_edge,gms_edge,psnr_uv_edge")?;
    let mut index = 0;
    loop {
        let mut batch = Vec::new();
        while batch.len() < threads {
            let mut frame = vec![0u8; size];
            match input.read_exact(&mut frame) {
                Ok(()) => batch.push(frame),
                Err(e) if e.kind() == ErrorKind::UnexpectedEof => break,
                Err(e) => return Err(e),
            }
        }
        if batch.is_empty() {
            return Ok(());
        }
        let rows: Vec<String> = thread::scope(|s| {
            let jobs: Vec<_> = batch.iter().map(|f| s.spawn(move || row(scene, fps, f))).collect();
            jobs.into_iter().map(|j| j.join().expect("metrics do not panic")).collect()
        });
        for r in rows {
            writeln!(out, "{index},{r}")?;
            index += 1;
        }
    }
}
