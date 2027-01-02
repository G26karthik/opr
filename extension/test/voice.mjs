// How well a voice survives: the same speech recorded through each recorder's settings and compared with the original.
// "clear" is a short-time envelope correlation in 15 bands (the idea behind STOI: 1 is untouched, below 0.9 speech gets hard to follow);
// "bands" is the mean difference of the levels in those bands in dB.   node test/voice.mjs
import { browser, out, serve, sleep } from './chrome.mjs';
import { panel } from './record.mjs';
import { execFileSync } from 'node:child_process';
import path from 'node:path';

const decode = f => { const b = execFileSync('ffmpeg', ['-v', 'error', '-i', f, '-map', '0:a', '-ac', '1', '-ar', '16000', '-f', 'f32le', '-'], { maxBuffer: 1 << 28, stdio: ['ignore', 'pipe', 'ignore'] }); return new Float32Array(b.buffer.slice(b.byteOffset, b.byteOffset + (b.length & ~3))); };
const N = 512, HOP = 128, window = Float64Array.from({ length: N }, (_, i) => 0.5 - 0.5 * Math.cos(2 * Math.PI * i / N));
const edges = Array.from({ length: 16 }, (_, i) => Math.round(150 * 2 ** (i / 3) * 2 ** (-1 / 6) / 16000 * N));
function bands(x, from, count) {
  const rows = [];
  for (let t = 0; t < count; t++) {
    const re = new Float64Array(N), im = new Float64Array(N);
    for (let i = 0; i < N; i++) re[i] = (x[from + t * HOP + i] ?? 0) * window[i];
    for (let i = 1, j = 0; i < N; i++) { let bit = N >> 1; for (; j & bit; bit >>= 1) j ^= bit; j ^= bit; if (i < j) [re[i], re[j]] = [re[j], re[i]]; }
    for (let len = 2; len <= N; len <<= 1) for (let i = 0; i < N; i += len) for (let k = 0; k < len / 2; k++) { const w = -2 * Math.PI * k / len, c = Math.cos(w), d = Math.sin(w), p = i + k, q = p + len / 2, r = re[q] * c - im[q] * d, m = re[q] * d + im[q] * c; re[q] = re[p] - r; im[q] = im[p] - m; re[p] += r; im[p] += m; }
    rows.push(edges.slice(0, -1).map((e, b) => { let s = 0; for (let k = e; k < Math.max(e + 1, edges[b + 1]); k++) s += re[k] ** 2 + im[k] ** 2; return Math.sqrt(s); }));
  }
  return rows;
}
export function clarity(file, original) {
  const x = decode(original), y = decode(file), from = 16000 * 3, long = 16000 * 12;
  // Where in the loop the recording is: the best match of the envelopes, then of the samples.
  const env = s => { const e = new Float64Array(Math.floor(s.length / 160)); for (let i = 0; i < e.length; i++) for (let k = 0; k < 160; k++) e[i] += Math.abs(s[i * 160 + k]); return e; };
  const ring = new Float32Array(x.length * 3).map((_, i) => x[i % x.length]), ex = env(ring), ey = env(y.subarray(from, from + long));
  let best = 0, top = -1;
  for (let lag = 0; lag < x.length / 160; lag++) { let s = 0, n = 0; for (let i = 0; i < ey.length; i++) { s += ex[lag + i] * ey[i]; n += ex[lag + i] ** 2; } if (s / Math.sqrt(n + 1e-9) > top) { top = s / Math.sqrt(n + 1e-9); best = lag; } }
  let shift = 0, peak = -1;
  for (let d = -400; d <= 400; d++) { let s = 0; for (let i = 0; i < 48000; i++) s += (ring[best * 160 + x.length + d + i] ?? 0) * y[from + i]; if (s > peak) { peak = s; shift = d; } }
  const count = Math.floor((long - N) / HOP), A = bands(ring, best * 160 + shift + x.length, count), B = bands(y, from, count), SEG = 48;
  let clear = 0, n = 0, off = 0, m = 0;
  const loud = Math.max(...A.flat());
  for (let t = 0; t + SEG <= count; t += 12) for (let b = 0; b < 15; b++) {
    const p = A.slice(t, t + SEG).map(r => r[b]), q = B.slice(t, t + SEG).map(r => r[b]), mp = p.reduce((a, v) => a + v) / SEG, mq = q.reduce((a, v) => a + v) / SEG;
    if (mp < loud / 1000) continue;
    let pq = 0, pp = 0, qq = 0;
    for (let i = 0; i < SEG; i++) { pq += (p[i] - mp) * (q[i] - mq); pp += (p[i] - mp) ** 2; qq += (q[i] - mq) ** 2; }
    clear += pq / Math.sqrt(pp * qq + 1e-12); n++;
    off += Math.abs(20 * Math.log10((mq + 1e-6) / (mp + 1e-6))); m++;
  }
  return { clear: +(clear / n).toFixed(4), bands: +(off / m).toFixed(2) };
}
if (process.argv[1].endsWith('voice.mjs')) {
  const wav = path.join(out, 'speech.wav'), s = await serve(), b = await browser();
  try {
    await b.open(s.url + '/voice.html', 900, 600);
    await sleep(1500);
    const p = await panel(b);
    await p.say('start', { countdown: 1 });
    await p.until('recording');
    await sleep(18000);
    await p.say('stop');
    await p.until('saving').catch(() => {});
    const { take } = await p.until('idle');
    console.log('OPR', JSON.stringify(clarity(await p.save(take.id, 'voice-opr.mp4', s), wav)));
    for (const [name, o] of Object.entries({ cap: { mimeType: 'video/webm;codecs=vp9,opus' }, screenity: { mimeType: 'video/mp4;codecs=avc1.640028,mp4a.40.2', videoBitsPerSecond: 12e6, audioBitsPerSecond: 128e3 } })) {
      const f = 'voice-' + name + (name === 'cap' ? '.webm' : '.mp4');
      await p.recorder.run(`const st = await navigator.mediaDevices.getDisplayMedia({ video: { frameRate: 30 }, audio: { echoCancellation: false, noiseSuppression: false, autoGainControl: false, channelCount: 2 } }), parts = [], r = new MediaRecorder(st, ${JSON.stringify(o)}); r.ondataavailable = e => parts.push(e.data); r.start(1000); await new Promise(r => setTimeout(r, 18000)); r.stop(); await new Promise(z => { r.onstop = z; }); st.getTracks().forEach(t => t.stop()); await fetch('${s.url}/save/${f}', { method: 'POST', body: new Blob(parts) });`);
      console.log(name, JSON.stringify(clarity(path.join(out, f), wav)));
    }
  } catch (e) { console.log('Error', e.stack); } finally { await b.close(); s.close(); process.exit(0); }
}
