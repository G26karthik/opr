//! Alpha blending of premultiplied BGRA sprites into NV12.

use super::Area;
use crate::{color::weigh, frame::Layer};

/// Blends `layer` into the planes of a `dw` x `dh` picture (rows `stride` bytes apart) and returns the even-aligned area it touched, if any is visible. Chroma
/// samples read the column left of their block (see `color::bgra_to_nv12`), so the area reaches one
/// block past a sprite that ends on an odd column.
pub fn blend(
    (dy, ystride): (&mut [u8], usize),
    (duv, uvstride): (&mut [u8], usize),
    (dw, dh): (u32, u32),
    layer: &Layer,
) -> Option<Area> {
    let img = &layer.image;
    let (dw, dh) = (dw as i64, dh as i64);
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
    let area = Area { x: (vx.start & !1) as usize..(((vx.end + 2) & !1).min(dw)) as usize, y: even(&vy) };
    let n = area.x.len();
    // Rows of n + 1 pixels: the first is the column left of the area, which only chroma reads.
    let mut rows = vec![0u8; 2 * (n + 1) * 4];
    let (r0, r1) = rows.split_at_mut((n + 1) * 4);
    let copy = (vx.end - vx.start) as usize * 4;
    for top in area.y.clone().step_by(2) {
        for (k, row) in [&mut *r0, &mut *r1].into_iter().enumerate() {
            row.fill(0);
            let y = (top + k) as i64;
            if vy.contains(&y) {
                let from = ((y - layer.y as i64) * img.w as i64 + vx.start - layer.x as i64) as usize * 4;
                row[(vx.start as usize - area.x.start + 1) * 4..][..copy].copy_from_slice(&img.data[from..][..copy]);
            }
            // Left of the screen the first column repeats.
            if area.x.start == 0 {
                row.copy_within(4..8, 0);
            }
        }
        luma_row(&mut dy[top * ystride + area.x.start..][..n], &r0[4..]);
        luma_row(&mut dy[(top + 1) * ystride + area.x.start..][..n], &r1[4..]);
        chroma_row(&mut duv[top / 2 * uvstride + area.x.start..][..n], r0, r1);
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

/// `r0` and `r1` hold one pixel more than `dst`, on its left: sample k weighs columns 2k-1, 2k and 2k+1 as 1, 2, 1.
fn chroma_row(dst: &mut [u8], r0: &[u8], r1: &[u8]) {
    for (k, d) in dst.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        let sum = |c: usize| {
            let row = |s: &[u8]| s[k * 8 + c] as i32 + 2 * s[k * 8 + 4 + c] as i32 + s[k * 8 + 8 + c] as i32;
            row(r0) + row(r1)
        };
        let bgr = [sum(0), sum(1), sum(2)];
        let alpha = (sum(3) + 4) >> 3;
        for (c, v) in d.iter_mut().enumerate() {
            let l = (weigh(c + 1, bgr) + (1 << 18)) >> 19;
            *v = (128 + l + keep(*v as i32 - 128, alpha)).clamp(0, 255) as u8;
        }
    }
}
