// Compares a recording of a scene with the scene itself, drawn again. Works for every format the browser plays.
import { mark, scenes } from './scenes.js';
const W = 1920, H = 1080;
export const canvas = () => { const c = new OffscreenCanvas(W, H); return c.getContext('2d', { willReadFrequently: true, alpha: false }); };
export const luma = x => { const d = x.getImageData(0, 0, W, H).data, y = new Float32Array(W * H); for (let i = 0; i < y.length; i++) y[i] = 0.2126 * d[i * 4] + 0.7152 * d[i * 4 + 1] + 0.0722 * d[i * 4 + 2]; return y; };

/** Structural similarity of windows with edges in them, which on a screen is text: 1 is identical. */
export function text(a, b) {
  let sum = 0, n = 0;
  for (let y = 88; y + 8 < H - 24; y += 8) for (let x = 8; x + 8 < W; x += 8) {
    let ma = 0, mb = 0, aa = 0, bb = 0, ab = 0;
    for (let j = 0; j < 8; j++) for (let i = 0; i < 8; i++) { const p = a[(y + j) * W + x + i], q = b[(y + j) * W + x + i]; ma += p; mb += q; aa += p * p; bb += q * q; ab += p * q; }
    ma /= 64; mb /= 64;
    const va = aa / 64 - ma * ma, vb = bb / 64 - mb * mb;
    if (va < 200) continue;
    sum += (2 * ma * mb + 6.5) * (2 * (ab / 64 - ma * mb) + 58.5) / ((ma * ma + mb * mb + 6.5) * (va + vb + 58.5));
    n++;
  }
  return n ? sum / n : 1;
}
export function psnr(a, b) { let e = 0, n = 0; for (let i = 88 * W; i < (H - 24) * W; i++) { e += (a[i] - b[i]) ** 2; n++; } return 10 * Math.log10(255 ** 2 / Math.max(e / n, 1e-3)); }

export async function quality(url, scene, count = 48, from = 1) {
  const v = document.createElement('video');
  v.muted = true; v.preload = 'auto'; v.src = URL.createObjectURL(await (await fetch(url, { cache: 'no-store' })).blob());
  await new Promise((r, j) => { v.onloadeddata = r; v.onerror = () => j(new Error('does not play: ' + v.error?.message)); });
  if (!isFinite(v.duration)) { v.currentTime = 1e9; await new Promise(r => { v.ondurationchange = r; v.onseeked = r; }); }
  const shown = canvas(), ref = canvas(), rows = [], length = v.duration;
  let turns = null;
  for (let k = 0; k < count; k++) {
    const at = from + (length - from - 0.3) * k / count;
    v.currentTime = at;
    await new Promise(r => { v.onseeked = r; });
    shown.imageSmoothingQuality = 'high';
    shown.drawImage(v, 0, 0, W, H);
    const bits = shown.getImageData(0, H - 16, 192, 16).data;
    let n = 0;
    for (let b = 0; b < 12; b++) if (bits[(8 * 192 + b * 16 + 8) * 4 + 1] > 128) n |= 1 << b;
    // The mark has twelve bits, so it starts again after 136 s; the first picture shows how often it has.
    const low = n, b = luma(shown), draw = k => { scenes[scene].draw(ref, low + k * 4096); mark(ref, low); return luma(ref); };
    turns ??= [0, 1, 2, 3].map(k => [psnr(draw(k), b), k]).sort((x, y) => y[0] - x[0])[0][1];
    if (rows.length && n < rows.at(-1).n % 4096) turns++;
    n += turns * 4096;
    const a = draw(turns), moving = scenes[scene].changed(n) && (scenes[scene].changed(n - 1) || scenes[scene].changed(n + 1));
    rows.push({ at, n, moving, text: text(a, b), psnr: psnr(a, b) });
  }
  const mean = (l, f) => l.length ? +(l.reduce((s, r) => s + r[f], 0) / l.length).toFixed(4) : null, still = rows.filter(r => !r.moving), move = rows.filter(r => r.moving);
  return { height: v.videoHeight, width: v.videoWidth, height: v.videoHeight, seconds: +length.toFixed(2), stillText: mean(still, 'text'), movingText: mean(move, 'text'), stillPsnr: mean(still, 'psnr'), movingPsnr: mean(move, 'psnr'), worstText: +Math.min(...rows.map(r => r.text)).toFixed(4), samples: [still.length, move.length], seen: rows.map(r => r.n) };
}
