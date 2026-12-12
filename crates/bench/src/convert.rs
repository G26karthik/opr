//! BGRA -> NV12 / I420 (BT.709), limited or full range, 2x2 box chroma.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Range {
    Limited,
    Full,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pix {
    Bgra,
    Nv12,
    I420,
}

pub fn frame_size(pix: Pix, w: usize, h: usize) -> usize {
    match pix {
        Pix::Bgra => w * h * 4,
        _ => w * h * 3 / 2,
    }
}

// Q16 coefficients.
struct Coef {
    yr: i32,
    yg: i32,
    yb: i32,
    ur: i32,
    ug: i32,
    ub: i32,
    vr: i32,
    vg: i32,
    vb: i32,
    y_off: i32,
}
fn coef(range: Range) -> Coef {
    let (kr, kb) = (0.2126f64, 0.0722f64);
    let kg = 1.0 - kr - kb;
    let (ys, cs, y_off) = match range {
        Range::Limited => (219.0 / 255.0, 224.0 / 255.0, 16),
        Range::Full => (1.0, 1.0, 0),
    };
    let q = |v: f64| (v * 65536.0).round() as i32;
    Coef {
        yr: q(kr * ys),
        yg: q(kg * ys),
        yb: q(kb * ys),
        ur: q(-0.5 * kr / (1.0 - kb) * cs),
        ug: q(-0.5 * kg / (1.0 - kb) * cs),
        ub: q(0.5 * cs),
        vr: q(0.5 * cs),
        vg: q(-0.5 * kg / (1.0 - kr) * cs),
        vb: q(-0.5 * kb / (1.0 - kr) * cs),
        y_off,
    }
}

/// out: Y plane (w*h) followed by chroma (NV12 interleaved UV, or I420 U then V).
pub fn bgra_to_yuv(bgra: &[u8], stride: usize, w: usize, h: usize, range: Range, i420: bool, out: &mut [u8]) {
    bgra_to_yuv_mt(bgra, stride, w, h, range, i420, out, 1)
}

/// Same with up to `threads` worker threads (scoped, spawned per call).
#[allow(clippy::too_many_arguments)]
pub fn bgra_to_yuv_mt(bgra: &[u8], stride: usize, w: usize, h: usize, range: Range, i420: bool, out: &mut [u8], threads: usize) {
    let c = coef(range);
    let (yp, uv) = out.split_at_mut(w * h);
    let threads = threads.max(1);
    // split by pairs of rows
    let pairs = h / 2;
    let per = pairs.div_ceil(threads);
    let mut chroma_tmp = vec![0u8; w * h / 2];
    {
        let yp_chunks: Vec<&mut [u8]> = yp.chunks_mut(per * 2 * w).collect();
        let c_chunks: Vec<&mut [u8]> = chroma_tmp.chunks_mut(per * w).collect();
        std::thread::scope(|s| {
            for (ci, (ych, cch)) in yp_chunks.into_iter().zip(c_chunks).enumerate() {
                let c = &c;
                s.spawn(move || {
                    let r0 = ci * per * 2;
                    let rows = ych.len() / w;
                    for ry in (0..rows).step_by(2) {
                        let y = r0 + ry;
                        let s0 = &bgra[y * stride..y * stride + w * 4];
                        let s1 = &bgra[(y + 1) * stride..(y + 1) * stride + w * 4];
                        let (ya, yb) = ych[ry * w..(ry + 2) * w].split_at_mut(w);
                        let crow = &mut cch[(ry / 2) * w..(ry / 2 + 1) * w];
                        for x in (0..w).step_by(2) {
                            let mut sr = 0;
                            let mut sg = 0;
                            let mut sb = 0;
                            for (row, yo) in [(s0, &mut *ya), (s1, &mut *yb)] {
                                for dx in 0..2 {
                                    let p = &row[(x + dx) * 4..(x + dx) * 4 + 4];
                                    let (b, g, r) = (p[0] as i32, p[1] as i32, p[2] as i32);
                                    sr += r;
                                    sg += g;
                                    sb += b;
                                    yo[x + dx] = (((c.yr * r + c.yg * g + c.yb * b + 32768) >> 16) + c.y_off).clamp(0, 255) as u8;
                                }
                            }
                            let (r, g, b) = ((sr + 2) >> 2, (sg + 2) >> 2, (sb + 2) >> 2);
                            crow[x] = (((c.ur * r + c.ug * g + c.ub * b + 32768) >> 16) + 128).clamp(0, 255) as u8;
                            crow[x + 1] = (((c.vr * r + c.vg * g + c.vb * b + 32768) >> 16) + 128).clamp(0, 255) as u8;
                        }
                    }
                });
            }
        });
    }
    if i420 {
        let (qw, qh) = (w / 2, h / 2);
        let (u, v) = uv.split_at_mut(qw * qh);
        for y in 0..qh {
            for x in 0..qw {
                u[y * qw + x] = chroma_tmp[y * w + 2 * x];
                v[y * qw + x] = chroma_tmp[y * w + 2 * x + 1];
            }
        }
    } else {
        uv.copy_from_slice(&chroma_tmp);
    }
}
