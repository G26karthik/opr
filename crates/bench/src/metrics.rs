//! Text-readability metrics: edge-block restricted PSNR / SSIM / gradient-magnitude similarity.
//!
//! Edge block: 8x8 luma block of the REFERENCE whose max Sobel L1 gradient |gx|+|gy| >= EDGE_T
//! (4*32: a step of >= 32 luma levels). Text, icons, window borders and lines qualify; photos and
//! gradients mostly do not. Metrics are then computed only inside those blocks.
pub const EDGE_T: i32 = 128;
const GMS_C: f32 = 170.0;
const C1: f32 = 6.5025;
const C2: f32 = 58.5225;

#[derive(Clone, Copy, Debug, Default)]
pub struct FrameMetrics {
    pub psnr_y: f64,
    pub psnr_edge: f64,
    pub ssim_edge: f64,
    pub gms_edge: f64,
    pub psnr_uv_edge: f64,
    pub edge_frac: f64,
}

fn psnr(sse: f64, n: f64) -> f64 {
    if sse <= 0.0 {
        100.0
    } else {
        (10.0 * (255.0 * 255.0 * n / sse).log10()).min(100.0)
    }
}

#[inline(always)]
fn sobel(p: &[u8], w: usize, x: usize, y: usize) -> (i32, i32) {
    let g = |dx: usize, dy: usize| p[(y + dy - 1) * w + x + dx - 1] as i32;
    let gx = (g(2, 0) + 2 * g(2, 1) + g(2, 2)) - (g(0, 0) + 2 * g(0, 1) + g(0, 2));
    let gy = (g(0, 2) + 2 * g(1, 2) + g(2, 2)) - (g(0, 0) + 2 * g(1, 0) + g(2, 0));
    (gx, gy)
}

/// r, d: full frames in NV12 or I420 layout; chroma compared as interleaved (nv12) when nv12==true.
pub fn frame_metrics(r: &[u8], d: &[u8], w: usize, h: usize, nv12: bool) -> FrameMetrics {
    let (ry, rc) = r.split_at(w * h);
    let (dy, dc) = d.split_at(w * h);
    let sse_all: u64 = ry.iter().zip(dy).map(|(&a, &b)| ((a as i32 - b as i32).pow(2)) as u64).sum();
    let (mut sse_e, mut n_e) = (0u64, 0u64);
    let (mut ssim_sum, mut ssim_n) = (0f64, 0u64);
    let (mut gms_sum, mut gms_n) = (0f64, 0u64);
    let (mut sse_c, mut n_c) = (0u64, 0u64);
    let (bw, bh) = (w / 8, h / 8);
    for by in 0..bh {
        for bx in 0..bw {
            let (x0, y0) = (bx * 8, by * 8);
            let mut mx = 0;
            for y in y0.max(1)..(y0 + 8).min(h - 1) {
                for x in x0.max(1)..(x0 + 8).min(w - 1) {
                    let (gx, gy) = sobel(ry, w, x, y);
                    mx = mx.max(gx.abs() + gy.abs());
                }
            }
            if mx < EDGE_T {
                continue;
            }
            let (mut sa, mut sb, mut saa, mut sbb, mut sab) = (0f32, 0f32, 0f32, 0f32, 0f32);
            for y in y0..y0 + 8 {
                for x in x0..x0 + 8 {
                    let (a, b) = (ry[y * w + x] as i32, dy[y * w + x] as i32);
                    sse_e += ((a - b) * (a - b)) as u64;
                    let (a, b) = (a as f32, b as f32);
                    sa += a;
                    sb += b;
                    saa += a * a;
                    sbb += b * b;
                    sab += a * b;
                    if x >= 1 && y >= 1 && x < w - 1 && y < h - 1 {
                        let (gx, gy) = sobel(ry, w, x, y);
                        let (hx, hy) = sobel(dy, w, x, y);
                        let g1 = ((gx * gx + gy * gy) as f32).sqrt() * 0.25;
                        let g2 = ((hx * hx + hy * hy) as f32).sqrt() * 0.25;
                        gms_sum += ((2.0 * g1 * g2 + GMS_C) / (g1 * g1 + g2 * g2 + GMS_C)) as f64;
                        gms_n += 1;
                    }
                }
            }
            n_e += 64;
            let n = 64.0;
            let (ma, mb) = (sa / n, sb / n);
            let (va, vb, cov) = (saa / n - ma * ma, sbb / n - mb * mb, sab / n - ma * mb);
            ssim_sum += (((2.0 * ma * mb + C1) * (2.0 * cov + C2)) / ((ma * ma + mb * mb + C1) * (va + vb + C2))) as f64;
            ssim_n += 1;
            // chroma 4x4 samples per plane
            for y in y0 / 2..y0 / 2 + 4 {
                for x in x0 / 2..x0 / 2 + 4 {
                    let (iu, iv) = if nv12 { (y * w + 2 * x, y * w + 2 * x + 1) } else { (y * (w / 2) + x, (h / 2) * (w / 2) + y * (w / 2) + x) };
                    for i in [iu, iv] {
                        let e = rc[i] as i32 - dc[i] as i32;
                        sse_c += (e * e) as u64;
                        n_c += 1;
                    }
                }
            }
        }
    }
    let nan = f64::NAN;
    FrameMetrics {
        psnr_y: psnr(sse_all as f64, (w * h) as f64),
        psnr_edge: if n_e > 0 { psnr(sse_e as f64, n_e as f64) } else { nan },
        ssim_edge: if ssim_n > 0 { ssim_sum / ssim_n as f64 } else { nan },
        gms_edge: if gms_n > 0 { gms_sum / gms_n as f64 } else { nan },
        psnr_uv_edge: if n_c > 0 { psnr(sse_c as f64, n_c as f64) } else { nan },
        edge_frac: n_e as f64 / (w * h) as f64,
    }
}
