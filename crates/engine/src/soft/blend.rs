//! Alpha blending of premultiplied BGRA sprites into NV12.

use super::Area;
use crate::{
    color::weigh,
    frame::{Layer, Nv12},
};

/// Blends `layer` into `dst` and returns the even-aligned area it touched, if any is visible.
pub fn blend(dst: &mut Nv12, layer: &Layer) -> Option<Area> {
    let img = &layer.image;
    let (dw, dh) = (dst.w as i64, dst.h as i64);
    if img.data.len() < img.w as usize * img.h as usize * 4 {
        return None;
    }
    let clip = |at: i32, len: u32, max: i64| (at as i64).max(0)..(at as i64 + len as i64).min(max);
    let (vx, vy) = (clip(layer.x, img.w, dw), clip(layer.y, img.h, dh));
    if vx.is_empty() || vy.is_empty() {
        return None;
    }
    // Chroma blocks at odd edges also cover pixels outside the sprite; those blend as transparent.
    let even = |r: &std::ops::Range<i64>| (r.start & !1) as usize..((r.end + 1) & !1) as usize;
    let area = Area { x: even(&vx), y: even(&vy) };
    let n = area.x.len();
    let stride = dst.w as usize;
    let luma = stride * dst.h as usize;
    let (dy, duv) = dst.data.split_at_mut(luma);
    let mut rows = vec![0u8; 2 * n * 4];
    let (r0, r1) = rows.split_at_mut(n * 4);
    let copy = (vx.end - vx.start) as usize * 4;
    for top in area.y.clone().step_by(2) {
        for (k, row) in [&mut *r0, &mut *r1].into_iter().enumerate() {
            row.fill(0);
            let y = (top + k) as i64;
            if vy.contains(&y) {
                let from = ((y - layer.y as i64) * img.w as i64 + vx.start - layer.x as i64) as usize * 4;
                row[(vx.start as usize - area.x.start) * 4..][..copy].copy_from_slice(&img.data[from..][..copy]);
            }
        }
        luma_row(&mut dy[top * stride + area.x.start..][..n], r0);
        luma_row(&mut dy[(top + 1) * stride + area.x.start..][..n], r1);
        chroma_row(&mut duv[top / 2 * stride + area.x.start..][..n], r0, r1);
    }
    Some(area)
}

/// `dst * (255 - alpha) / 255` for a value with its black level subtracted.
#[inline(always)]
fn keep(v: i32, alpha: i32) -> i32 {
    (v * (255 - alpha) * 257 + 32768) >> 16
}

fn luma_row(dst: &mut [u8], src: &[u8]) {
    for (d, p) in dst.iter_mut().zip(src.as_chunks::<4>().0) {
        let l = (weigh(0, [p[0] as i32, p[1] as i32, p[2] as i32]) + 32768) >> 16;
        *d = (16 + l + keep(*d as i32 - 16, p[3] as i32)).clamp(0, 255) as u8;
    }
}

fn chroma_row(dst: &mut [u8], r0: &[u8], r1: &[u8]) {
    for (d, (a, b)) in
        dst.as_chunks_mut::<2>().0.iter_mut().zip(r0.as_chunks::<8>().0.iter().zip(r1.as_chunks::<8>().0))
    {
        let sum = |c: usize| a[c] as i32 + a[c + 4] as i32 + b[c] as i32 + b[c + 4] as i32;
        let bgr = [sum(0), sum(1), sum(2)];
        let alpha = (sum(3) + 2) >> 2;
        for (k, v) in d.iter_mut().enumerate() {
            let l = (weigh(k + 1, bgr) + (1 << 17)) >> 18;
            *v = (128 + l + keep(*v as i32 - 128, alpha)).clamp(0, 255) as u8;
        }
    }
}
