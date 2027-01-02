import test from 'node:test';
import assert from 'node:assert/strict';
import { Mp4Writer, aacEntry, lengthOf, readMp4, samplesOf, videoEntry, decoderConfig } from '../src/lib/mp4.js';
import { StreamClock, Timeline, clockOffset } from '../src/lib/timeline.js';
import { LAYOUT, crop, glide, place } from '../src/lib/compose.js';
import { Mixer, Resampler, Silence, limit } from '../src/lib/audio.js';
import { between, kept, silence, total, waits } from '../src/lib/spans.js';
import { LOOKS, Scheduler } from '../src/lib/scheduler.js';
import { parameterSets } from '../src/lib/encoder.js';
import { BASE, READABLE, Rate, coarser, detail, fitting, keep, plan, quietPackets } from '../src/lib/fit.js';

const avcC = Uint8Array.of(1, 100, 0, 40, 255, 225, 0, 3, 103, 100, 0, 1, 0, 2, 104, 1);
const config = { description: avcC, colorSpace: { primaries: 'bt709', transfer: 'bt709', matrix: 'bt709', fullRange: false } };

class Disk {
  data = new Uint8Array(0);
  write = (b, at) => { if (at + b.length > this.data.length) { const d = new Uint8Array(at + b.length); d.set(this.data); this.data = d; } this.data.set(b, at); };
  get blob() { return new Blob([this.data]); }
}

function record(disk, seconds) {
  const entries = [videoEntry(config, 640, 360)];
  const w = new Mp4Writer(disk.write, [{ video: true, scale: 90000, w: 640, h: 360, entries }, { scale: 48000, frame: 1024, skip: 1024, entries: [aacEntry(Uint8Array.of(17, 144), 2, 48000)] }]);
  let a = 0;
  for (let i = 0; i < seconds * 10; i++) {
    if (i === 25) entries.push(videoEntry(config, 640, 360)); // another encoder takes over
    w.add(0, { data: new Uint8Array(50 + i).fill(i), ts: i * 9000, key: i % 20 === 0 || i === 25, entry: i < 25 ? 0 : 1 });
    for (; a * 1024 / 48000 < (i + 1) / 10; a++) w.add(1, { data: new Uint8Array(9).fill(a), ts: a * 1024, key: true });
    if (i % 10 === 9) w.fragment();
  }
  return w;
}

test('a finished file reads back exactly', async () => {
  const disk = new Disk(), w = record(disk, 4);
  w.finish(4.05);
  const m = await readMp4(disk.blob), [v, a] = m.tracks;
  assert.ok(m.finished);
  assert.deepEqual([v.w, v.h, v.entries.length, a.frame, a.skip], [640, 360, 2, 1024, 1024]);
  const pictures = [...samplesOf(v)];
  assert.equal(pictures.length, 40);
  assert.deepEqual(pictures.filter(s => s.key).map(s => s.ts / 9000), [0, 20, 25]);
  assert.deepEqual([pictures[24].entry, pictures[25].entry], [0, 1]);
  for (const [i, s] of pictures.entries()) assert.deepEqual([...disk.data.subarray(s.at, s.at + s.size)], Array(50 + i).fill(i));
  assert.equal(lengthOf(v), 4.05);
  assert.equal([...samplesOf(a)].length, Math.ceil(4 * 48000 / 1024));
  assert.equal(decoderConfig(v.entries[0], 640, 360).codec, 'avc1.640028');
});

test('a file cut off anywhere keeps every complete fragment, and finishing it gives a normal file', async () => {
  const disk = new Disk(), w = record(disk, 3), whole = disk.data.slice();
  for (let cut = whole.length; cut > 0; cut -= 97) {
    const part = new Disk();
    part.data = whole.slice(0, cut);
    const m = await readMp4(part.blob);
    if (!m) continue;
    const n = [...samplesOf(m.tracks[0])].length;
    assert.ok([9, 19, 20, 29].includes(n), 'pictures: ' + n); // the newest one waits for its successor
    const r = Mp4Writer.resume(part.write, m);
    const size = r.finish(m.seconds);
    part.data = part.data.slice(0, size);
    const again = await readMp4(part.blob);
    assert.ok(again.finished);
    assert.deepEqual([...samplesOf(again.tracks[0])], [...samplesOf(m.tracks[0])]);
  }
  assert.ok(w.pos > 0);
});

test('what is written while recording holds the newest picture, whose length is put right by the next one', async () => {
  const disk = new Disk(), entries = [videoEntry(config, 640, 360)], w = new Mp4Writer(disk.write, [{ video: true, scale: 90000, w: 640, h: 360, entries }]);
  const add = (ms, key = false) => w.add(0, { data: new Uint8Array(30), ts: ms * 90, key, entry: 0 }), read = async () => { const m = await readMp4(disk.blob); return [m.seconds, ...[...samplesOf(m.tracks[0])].map(s => [s.ts / 90, s.dur / 90])]; };
  add(0, true); add(100);
  w.fragment(0.9);
  assert.deepEqual(await read(), [0.9, [0, 100], [100, 800]]);
  add(700); // taken before the saving, encoded after it
  w.fragment(1.8);
  assert.deepEqual(await read(), [1.8, [0, 100], [100, 600], [700, 1100]]);
  w.fragment(2.7); // nothing new
  add(2500);
  w.fragment(3);
  const cut = new Disk();
  cut.data = disk.data.slice();
  const expected = [[0, 100], [100, 600], [700, 1800], [2500, 500]], m = await readMp4(cut.blob), r = Mp4Writer.resume(cut.write, m);
  cut.data = cut.data.slice(0, r.finish(m.seconds));
  assert.deepEqual([...samplesOf((await readMp4(cut.blob)).tracks[0])].map(s => [s.ts / 90, s.dur / 90]), expected);
  // A recording that ends by itself says the same, and its last picture lasts until the end.
  w.finish(3.4);
  assert.deepEqual(await read(), [3.4, ...expected.slice(0, 3), [2500, 900]]);
});

test('parameter sets are taken out of the avcC with 32-bit lengths', () => {
  assert.deepEqual([...parameterSets(avcC)], [0, 0, 0, 3, 103, 100, 0, 0, 0, 0, 2, 104, 1]);
});

test('pauses take no media time', () => {
  const t = new Timeline();
  assert.equal(t.at(5), null);
  t.start(100);
  t.stop(300);
  assert.equal(t.length(900), 200);
  assert.equal(t.at(400), null);
  t.start(1000);
  assert.deepEqual([t.at(50), t.at(150), t.at(1000), t.at(1100), t.length(1100)], [null, 50, 200, 300, 300]);
});

test('the first sound packets may carry a foreign clock', () => {
  // Recorded in Chrome 159: [stamp, arrival] in us; the first packet has the clock of the page.
  const rows = [[62861000, 8093000], [8041000, 8103000], [8051000, 8112000], [8061000, 8122000], [8071000, 8133000], [8081000, 8142000]];
  assert.equal(clockOffset(rows), 61000);
  const c = new StreamClock(61000, 8142000);
  assert.equal(c.place(8091000, 8160000), 8152000);
  assert.equal(c.place(99000000, 8170000), 8170000);
  assert.equal(c.place(8111000, 8171000), 8171000);
});

test('a foreign clock that is only a little ahead does not shift the sound', () => {
  // The page is 70 ms older than the worker, and stamps the first packet: that looks like a delay 70 ms shorter than possible.
  const rows = [[1070000, 1021000], ...Array.from({ length: 90 }, (_, i) => [1010000 + i * 1e4, 1031000 + i * 1e4 + i % 3 * 1000])];
  const offset = clockOffset(rows), c = new StreamClock(offset, rows.at(-1)[1]);
  assert.equal(offset, 21000);
  assert.equal(c.place(...rows[0]), rows[0][1]);
  assert.equal(c.place(2000000, 2023000), 2021000);
});

test('sound that Chrome lost at the start does not bring the rest too early', () => {
  // Seen in one take of six: the stamps count samples, so after a gap of 28 ms every later packet seems 28 ms late. The first ones are the exception.
  const rows = Array.from({ length: 100 }, (_, i) => [i * 1e4, 5e6 + i * 1e4 + (i < 8 ? 0 : 28000) + i % 4 * 300]);
  assert.equal(clockOffset(rows), 5028000);
  // The packets that were held back meanwhile are placed after the decision, and do not undo it.
  const c = new StreamClock(clockOffset(rows), rows.at(-1)[1]);
  for (const r of rows) c.place(...r);
  assert.equal(c.place(1e6, 6028600), 6028000);
});

test('sound that Chrome loses later is made up for within seconds', () => {
  const c = new StreamClock(0, 0);
  let at, i = 0;
  for (; i < 200; i++) at = c.place(i * 1e4, i * 1e4 + i % 3 * 500);
  assert.equal(at, 199e4);
  for (; i < 900; i++) at = c.place(i * 1e4, i * 1e4 + 25000 + i % 3 * 500);
  assert.equal(at, 899e4 + 25000);
  // A computer that is late with everything but one packet in a hundred is late, not another clock.
  for (; i < 2000; i++) at = c.place(i * 1e4, i * 1e4 + 25000 + (i % 100 ? 90000 : 0));
  assert.equal(at, 1999e4 + 25000);
});

test('packets that waited while the computer was held up are late, not from another clock', () => {
  const c = new StreamClock(20000, 0);
  for (let i = 0; i < 100; i++) assert.equal(c.place(i * 1e4, i * 1e4 + 20000), i * 1e4 + 20000);
  // The worker stands still for 1.5 s; then the queue comes out at once.
  for (let i = 100; i < 250; i++) assert.equal(c.place(i * 1e4, 2.5e6 + i * 100), i * 1e4 + 20000);
  for (let i = 251; i < 300; i++) assert.equal(c.place(i * 1e4, i * 1e4 + 20000), i * 1e4 + 20000);
});

test('a computer that is held up in the first second does not bring the sound too late', () => {
  const rows = Array.from({ length: 100 }, (_, i) => [i * 1e4, Math.max(i * 1e4, i >= 45 && i < 95 ? 95e4 + i * 100 : 0) + 20000]);
  assert.ok(clockOffset(rows) <= 21000, String(clockOffset(rows)));
});

test('a stream that changes its clock is followed', () => {
  const c = new StreamClock(0, 0);
  let at;
  for (let i = 0; i < 40; i++) at = c.place(5e8 + i * 1e4, 1e6 + i * 1e4 + (i % 3) * 1000);
  assert.ok(Math.abs(at - (1e6 + 39 * 1e4)) <= 1000);
});

test('the camera stays inside the picture in every shape and mode', () => {
  for (const shape of ['circle', 'square', 'wide']) for (const size of [0.1, 0.5, 0.9]) for (const x of [0, 0.5, 1]) {
    const b = place({ ...LAYOUT, shape, size, x, y: x }, 1920, 1080);
    assert.ok(b.x >= 0 && b.y >= 0 && b.x + b.w <= 1920 && b.y + b.h <= 1080 && Math.abs(b.w / b.h - (shape === 'wide' ? 16 / 9 : 1)) < 0.01, JSON.stringify(b));
  }
  assert.equal(place({ ...LAYOUT, mode: 'hidden' }, 1920, 1080), null);
  assert.deepEqual(place({ ...LAYOUT, mode: 'full' }, 1920, 1080), { x: 0, y: 0, w: 1920, h: 1080, radius: 0 });
  const [a, b] = [place(LAYOUT, 1920, 1080), place({ ...LAYOUT, mode: 'full' }, 1920, 1080)];
  assert.deepEqual([glide(a, b, 0), glide(a, b, 1)], [a, b]);
  // The whole width of a 16:9 camera can be reached by a round picture, and nothing outside of it.
  assert.deepEqual(crop({ panX: -1 }, 1280, 720, 200, 200), [0, 0, 0.5625, 1]);
  assert.deepEqual(crop({ panX: 1, zoom: 2 }, 1280, 720, 200, 200), [0.71875, 0.25, 0.28125, 0.5]);
});

const tone = (us, n, rate = 48000) => Float32Array.from({ length: n }, (_, i) => 0.5 * Math.sin(2 * Math.PI * 100 * (us / 1e6 + i / rate)));

test('a device clock that runs fast or slow stays aligned', () => {
  for (const ppm of [300, -300]) {
    const m = new Mixer(), rate = 48000 * (1 + ppm * 1e-6), out = [];
    for (let k = 0; k < 6000; k++) {
      const us = k * 480 / rate * 1e6;
      m.push('mic', us + (k * 7919 % 9 - 4) * 500, tone(us, 480, rate));
      if (k > 100) out.push(m.pull(480)[0]);
    }
    // The last second against the tone at its true place: 1 ms of error would be 0.31.
    let worst = 0;
    out.slice(-100).forEach((p, j) => { const ideal = tone((out.length - 100 + j) * 1e4, 480); p.forEach((x, i) => { worst = Math.max(worst, Math.abs(x - ideal[i])); }); });
    assert.ok(worst < 0.31, ppm + ' ppm: ' + worst);
  }
});

test('holes become silence, sources add up, a switched microphone fades', () => {
  const m = new Mixer(), half = new Float32Array(480).fill(0.25), at = n => n / 48000 * 1e6;
  m.push('tab', 0, half);
  m.push('tab', at(48480), half);
  m.push('mic', at(48480), half);
  const [l] = m.pull(48960);
  assert.equal(l[479], 0.25);
  assert.ok(l.subarray(480, 48480).every(x => x === 0));
  assert.equal(l[48500], 0.5);
  m.push('mic', at(48960), half);
  m.source('mic').muted = true;
  const [q] = m.pull(480);
  assert.ok(q[0] > 0.24 && q[120] < 0.13 && q[479] === 0);
  assert.ok(limit(5) < 1 && limit(-5) > -1 && limit(0.5) === 0.5);
});

test('what follows a hole stands at its own time', () => {
  // Seen on a hosted Mac: 0.4 s of sound were missing, and the tone after them came 276 ms too early, in pieces.
  const m = new Mixer(), quiet = new Float32Array(480), loud = new Float32Array(480).fill(0.25);
  for (let k = 0; k < 50; k++) m.push('tab', k * 1e4, quiet);
  for (let k = 90; k < 120; k++) m.push('tab', k * 1e4, k < 100 ? quiet : loud);
  const [l] = m.pull(57600), first = l.findIndex(x => x > 0.1);
  assert.ok(Math.abs(first - 48000) <= 480, 'the tone of 1.000 s is at ' + first / 48000);
  assert.ok(l.subarray(first).every(x => x === 0.25), 'and in one piece');
  assert.ok(Math.abs(m.source('tab').hole - 400) < 1);
});

test('other sample rates are brought to 48 kHz without distortion', () => {
  for (const rate of [44100, 16000, 32000, 96000]) {
    const r = new Resampler(rate, 1), out = [], f = 1000;
    let k = 0;
    for (let b = 0; b < 100; b++) out.push(...r.run([Float32Array.from({ length: rate / 100 }, () => 0.5 * Math.sin(2 * Math.PI * f * k++ / rate))])[0]);
    assert.ok(Math.abs(out.length - 48000) <= 2, rate + ': ' + out.length);
    // Energy outside the tone, by fitting it.
    let a = 0, b = 0, e = 0;
    const part = out.slice(2400, 2400 + 43200), w = 2 * Math.PI * f / 48000;
    part.forEach((x, i) => { a += x * Math.sin(w * i); b += x * Math.cos(w * i); });
    a *= 2 / part.length; b *= 2 / part.length;
    part.forEach((x, i) => { e += (x - a * Math.sin(w * i) - b * Math.cos(w * i)) ** 2; });
    const db = 10 * Math.log10(e / part.length / 0.125);
    assert.ok(db < -60 && Math.abs(Math.hypot(a, b) - 0.5) < 0.01, rate + ': ' + db.toFixed(1) + ' dB, ' + Math.hypot(a, b));
  }
});

test('only packets that hold nothing but silence are replaced', () => {
  const s = new Silence(1024), loud = new Float32Array(1024).fill(0.1), quiet = new Float32Array(1024).fill(2 / 32768);
  const sizes = [];
  for (let i = 0; i < 30; i++) {
    s.block(i >= 10 && i < 12 ? loud : quiet);
    if (i >= 2) sizes.push(s.packet(new Uint8Array(200)).length);
  }
  const kept = sizes.flatMap((n, i) => n === 200 ? [i] : []);
  // Packet n covers blocks n-2 to n+1 with a delay of one block: 9 to 13 touch the loud ones.
  assert.ok(kept.includes(10) && kept.includes(12) && kept.at(-1) < 28 && sizes[4] === 6, kept.join());
});

test('heavy change costs quality, rest brings it back, still pictures cost next to nothing', () => {
  const s = new Scheduler(LOOKS.auto, 1920, 1080, 30);
  let qps = [];
  for (let i = 0; i < 90; i++) {
    const h = s.tick(i * 33333, true, false);
    qps.push(h.qp);
    s.spent(120000, h.key);
  }
  assert.equal(qps[0], LOOKS.auto.qp);
  assert.ok(Math.max(...qps) > 30, String(qps));
  let refined = 0, encoded = 0;
  for (let t = 3e6; t < 13e6; t += 1e5) {
    const h = s.tick(t, false, false);
    if (!h) continue;
    encoded++;
    if (h.qp === LOOKS.auto.qp) refined++;
    s.spent(3000, h.key);
  }
  assert.ok(refined && encoded <= 13, encoded + ' pictures at rest');
});

test('pictures come at most at the frame rate, also when screen and camera both deliver', () => {
  const s = new Scheduler(LOOKS.auto, 1920, 1080, 30);
  let n = 0;
  for (let us = 0; us < 10e6; us += 5000) {
    if (s.rest(us)) continue;
    if (s.tick(us, true, true)) { n++; s.spent(1000); }
  }
  assert.ok(n >= 295 && n <= 302, String(n));
});

test('a copy ends at its budget, whatever the picture does', () => {
  for (const [halves, needed] of [[12, 30], [6, 34], [18, 28], [12, 40]]) {
    const shares = Array.from({ length: 3000 }, (_, i) => i % 300 === 0 ? 100000 : i % 900 < 300 ? 9000 : 900), total = shares.reduce((a, b) => a + b);
    const budget = total * 2 ** ((BASE - needed) / halves);
    let factor, spent;
    for (let pass = 0; pass < 2; pass++) {
      const rate = new Rate(budget, shares, factor);
      spent = 0;
      for (const s of shares) {
        rate.qp(0.03, false);
        const bytes = s * 2 ** ((BASE - rate.exact) / halves);
        spent += bytes;
        rate.packet(bytes, s, rate.exact);
      }
      factor = rate.all[0] / rate.all[1];
    }
    assert.ok(spent <= budget * 1.03 && spent > budget * 0.93, halves + ' ' + needed + ': ' + (spent / budget).toFixed(3));
  }
});

test('what cannot be readable is refused with a length that would be', () => {
  const probe = { videoBytes: 30e6, soundBytes: 3e6, pictures: 12000, packets: 28000, seconds: 600 };
  assert.deepEqual(plan(probe, 40e6), { copy: true });
  assert.ok(plan(probe, 20e6).videoBytes < 17e6);
  assert.equal(plan(probe, 3e6), null);
  assert.ok(fitting(probe, 10e6) > 200 && fitting(probe, 10e6) < 600);
  assert.deepEqual(coarser({ scale: 1 }, 45, false), { scale: 1, fps: 15 }, 'text is never made smaller');
  assert.equal(coarser({ scale: 1, fps: 15 }, 45, false), null);
  assert.equal(coarser({ scale: 1 }, 45, true).scale, 2 / 3);
  assert.equal(coarser({ scale: 0.5 }, 45, true), null);
  assert.ok(READABLE < 38);
});

test('text and video are told apart', () => {
  const picture = f => Uint8ClampedArray.from({ length: 64 * 64 * 4 }, (_, i) => f((i >> 2) % 64, (i >> 2) >> 6));
  assert.ok(detail(picture((x, y) => x + y), 64, 64) < 1);
  assert.ok(detail(picture((x, y) => (x * 7 + y * 3) % 5 ? 255 : 20), 64, 64) > 10);
});

test('the share server keeps to its rules', async () => {
  const { share } = await import('./share.mjs'), s = await share(), id = 'a'.repeat(22), auth = { authorization: 'Bearer test' };
  const call = (path, method = 'GET', body, headers = auth) => fetch(s.url + path, { method, headers, body });
  const data = new Uint8Array(4096 + 3 * 1000).map((_, i) => i * 7), head = data.slice(0, 4096);
  head.set([0, 0, 0, 28, 102, 116, 121, 112]);
  data.set(head);
  assert.equal((await call('/api/check')).status, 200);
  assert.equal((await call('/api/check', 'GET', undefined, { authorization: 'Bearer no' })).status, 401);
  assert.equal((await call('/api/' + id + '/1', 'PUT', data.slice(4096, 5096), {})).status, 401);
  assert.equal((await call('/api/' + id + '/0', 'PUT', new Uint8Array(100))).status, 415);
  assert.equal((await call('/api/short/0', 'PUT', head)).status, 400);
  for (let i = 0; i < 3; i++) assert.equal((await call('/api/' + id + '/' + (i + 1), 'PUT', data.slice(4096 + i * 1000, 5096 + i * 1000))).status, 200);
  await call('/api/' + id + '/0', 'PUT', head);
  assert.match(await (await fetch(s.url + '/v/' + id)).text(), /still arriving/);
  const { url } = await (await call('/api/' + id + '/done', 'POST', JSON.stringify({ size: data.length, block: 1000, title: '<b>"x"' }))).json();
  const page = await (await fetch(url)).text();
  assert.ok(!page.includes('<b>') && page.includes('&#60;b&#62;'));
  const get = async range => { const r = await fetch(url + '/video.mp4', { headers: range ? { range } : {} }); return [r.status, new Uint8Array(await r.arrayBuffer())]; };
  assert.deepEqual(await get(), [200, data]);
  assert.deepEqual(await get('bytes=4000-5200'), [206, data.slice(4000, 5201)]);
  assert.deepEqual(await get('bytes=-500'), [206, data.slice(-500)]);
  assert.equal((await get('bytes=99999-'))[0], 416);
  assert.equal((await (await call('/api/' + id + '/x', 'DELETE')).json()).deleted, 5);
  assert.equal((await fetch(url + '/video.mp4')).status, 404);
  s.close();
});

test('pauses are found, quiet speech is not one', () => {
  const levels = [...Array(20).fill(0.1), ...Array(10).fill(0.0005), ...Array(20).fill(0.1), ...Array(3).fill(0.0005), ...Array(20).fill(0.02)], q = quietPackets(levels);
  assert.deepEqual(q.flatMap((x, i) => x ? [i] : []), [21, 22, 23, 24, 25, 26, 27, 28]);
  assert.ok(!quietPackets(Array(100).fill(0.003)).includes(true), 'a quiet recording is not all pause');
});

test('fewer pictures: scrolling and the last one before a rest stay', () => {
  const p = (size, dur) => ({ size, dur, key: false }), list = [p(9000, 3000), ...Array(20).fill(0).map(() => p(1000, 3000)), ...Array(5).fill(0).map(() => p(8000, 3000)), p(1000, 3000), p(1000, 90000)];
  let ts = 0;
  for (const x of list) { x.ts = ts; ts += x.dur; }
  const k = keep(list, 90000, 15);
  assert.ok(k.slice(21, 26).every(Boolean) && k.at(-1));
  assert.ok(k.slice(1, 21).filter(Boolean).length <= 11);
});

test('a recording economises before it outgrows its size, and never below what is readable', () => {
  const s = new Scheduler(LOOKS.auto, 1920, 1080, 30), at = share => { s.used = share; return [s.saving, Math.round(1e6 / (s.cameraStep || 33333))]; };
  assert.deepEqual([0, 0.4, 0.5, 0.7, 1, 1.5, 3].map(at), [[0, 30], [0, 30], [1, 20], [4, 15], [8, 15], [8, 15], [0, 30]]);
  assert.ok(LOOKS.auto.qp + 8 <= 30);
  s.used = 0.8;
  let n = 0;
  for (let us = 0; us < 10e6; us += 33333) if (!s.rest(us) && s.tick(us, false, true)) { n++; s.spent(2000); }
  assert.ok(n >= 140 && n <= 160, n + ' camera pictures in ten seconds');
});

test('a take that changed its encoder and was then cut off can still be finished', async () => {
  const disk = new Disk(), entries = [videoEntry(config, 640, 360)], w = new Mp4Writer(disk.write, [{ video: true, scale: 90000, w: 640, h: 360, entries }]);
  for (let i = 0; i < 40; i++) { if (i === 20) entries.push(videoEntry(config, 640, 360)); w.add(0, { data: new Uint8Array(30), ts: i * 9000, key: i % 20 === 0, entry: i < 20 ? 0 : 1 }); if (i % 10 === 9) w.fragment(); }
  const m = await readMp4(disk.blob), t = m.tracks[0];
  assert.equal(t.entries.length, 1, 'the header of an unfinished file only knows the first encoder');
  assert.ok([...samplesOf(t)].every(s => s.entry < t.entries.length));
});

test('a crash between the index and the last header does not cost the recording', async () => {
  const disk = new Disk(), w = record(disk, 3), write = w.write;
  w.write = (b, at) => { if (at === w.body) throw new Error('killed'); return write(b, at); };
  assert.throws(() => w.finish(3));
  const m = await readMp4(disk.blob);
  assert.ok(m && !m.finished);
  assert.equal([...samplesOf(m.tracks[0])].length, 30);
});

test('pictures that were put too late go to their own time when the recording ends', async () => {
  const disk = new Disk(), w = new Mp4Writer(disk.write, [{ video: true, scale: 90000, w: 640, h: 360, entries: [videoEntry(config, 640, 360)] }]), s = (ts, own) => ({ data: Uint8Array.of(1), ts, own, key: ts === 90, entry: 0 });
  // The clock is known to be 1000 behind only at the end. The picture without a time of its own stays, and nobody gets before it.
  for (const x of [s(90, -3000), s(30000, 2000), s(60000), s(63000, 50000), s(90000, 89000)]) w.add(0, x);
  w.fragment(1);
  w.add(0, s(120000, 119000));
  w.finish(2, 1000);
  const { tracks: [t] } = await readMp4(disk.blob), all = [...samplesOf(t)];
  assert.deepEqual(all.map(x => x.ts + 90), [90, 3000, 60000, 60001, 90000, 120000]);
  assert.equal(all.at(-1).ts + all.at(-1).dur + 90, 180000);
});

test('what did not reach the disk is not in the index', async () => {
  const disk = new Disk(), w = record(disk, 2), write = w.write;
  w.write = () => 0;
  for (let i = 20; i < 30; i++) w.add(0, { data: new Uint8Array(500), ts: i * 9000, key: false, entry: 1 });
  assert.throws(() => w.fragment());
  w.write = write;
  w.finish(2.2);
  const m = await readMp4(disk.blob);
  for (const s of samplesOf(m.tracks[0])) assert.ok(s.at + s.size <= m.end);
  assert.equal([...samplesOf(m.tracks[0])].filter(s => s.size === 500).length, 1, 'only the picture that was still waiting');
});

test('an empty or broken note about one recording does not hide the others', async () => {
  const { listTakes } = await import('../src/lib/library.js'), disk = new Disk(), w = record(disk, 2);
  w.finish(2);
  const cut = new Disk();
  record(cut, 2);
  const files = new Map([['20261226-101114-cccc.mp4', cut.blob], ['20261226-101112-aaaa.mp4', disk.blob], ['20261226-101112-aaaa.json', new Blob([''])], ['20261226-101113-bbbb.mp4', disk.blob], ['20261226-101113-bbbb.json', new Blob(['{"id":"20261226-101113-bbbb","title":"Kept","created":2,"seconds":2,"bytes":9}'])], ['x-old.mp4', disk.blob]]);
  const handle = name => ({ getFile: async () => Object.assign(files.get(name), { lastModified: 1 }), createWritable: async () => { const parts = []; return { write: async p => { parts.push(p.data ?? p); }, abort: async () => {}, close: async () => { files.set(name, new Blob(parts)); }, truncate: async () => {} }; } });
  Object.defineProperty(globalThis, 'navigator', { configurable: true, value: { locks: { request: (_, f) => f() }, storage: { getDirectory: async () => ({ keys: () => [...files.keys()].values(), getFileHandle: async name => handle(name), removeEntry: async name => { files.delete(name); } }) } } });
  const takes = await listTakes();
  assert.deepEqual(takes.map(t => t.title).sort(), ['Kept', 'Recording 2026-12-26 10.11', 'Recording 2026-12-26 10.11'], 'the one that was cut off is repaired');
});

test('what is left when parts are cut out', () => {
  assert.deepEqual(kept(0, 10), [[0, 10]]);
  assert.deepEqual(kept(1, 9, [[5, 6], [0, 2], [5.5, 7]]), [[2, 5], [7, 9]]);
  assert.deepEqual(kept(0, 10, [[8, 12]]), [[0, 8]]);
  assert.deepEqual(kept(0, 10, [[0, 10]]), []);
  assert.equal(total([[2, 5], [7, 9]]), 5);
  assert.deepEqual(between([[2, 5], [7, 9]], 2, 4), [[4, 5], [7, 8]]);
  assert.deepEqual(between([[2, 5], [7, 9]], 3, Infinity), [[7, 9]]);
});

test('a pause is quiet and still for some seconds', () => {
  assert.deepEqual(waits([[0, 10]], [[2, 8]]), [[2.7, 7.5]]);
  assert.deepEqual(waits([[0, 3], [6, 20]], [[1, 12]]), [[6.7, 11.5]]); // 2 s of quiet are not enough
  assert.deepEqual(waits(null, [[0, 2.9], [4, 8]]), [[4.7, 7.5]]); // no sound at all: the picture alone
  assert.deepEqual(waits([], [[0, 10]]), []);
});

test('a hissing microphone still has pauses, and soft speech is not one', () => {
  const heard = (speech, hiss) => [...Array(60).fill(speech), ...Array(30).fill(hiss), ...Array(10).fill(speech / 5)];
  // A quiet room: 30 dB under the speech, as before.
  assert.ok(silence(heard(0.17, 0.0005)) > 0.0005 && silence(heard(0.17, 0.0005)) < 0.007);
  // Hiss above that mark is still silence; a fifth of the speech is not.
  for (const [speech, hiss] of [[0.17, 0.008], [0.034, 0.003]]) {
    const most = silence(heard(speech, hiss));
    assert.ok(most > hiss && most < speech / 5, String([speech, hiss, most]));
  }
});
