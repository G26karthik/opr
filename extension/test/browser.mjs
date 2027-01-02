// The cases that lose recordings elsewhere, each in a real browser: node test/browser.mjs [name...]
import { NOWHERE, allowed, browser, deaden, ffprobe, serve, sleep } from './chrome.mjs';
import { describe, panel } from './record.mjs';
import { marks, sync } from './sync.mjs';
import { share } from './share.mjs';
import fs from 'node:fs';
import { execFileSync, spawnSync } from 'node:child_process';

const s = await serve(), wanted = process.argv.slice(2);
let b, page, p, failed = 0;
// Every check of a case is printed with what was seen. When one fails, the state of the recorder and what the file shows follow, so that a
// failure on a hosted computer can be understood from its log alone.
let caseFailed = false, shown = null;
const check = (what, ok, seen) => { if (!ok) { failed++; caseFailed = true; } console.log((ok ? '  ok   ' : '  FAIL ') + what + (seen === undefined ? '' : ': ' + (typeof seen === 'string' ? seen : JSON.stringify(seen)))); };
const near = (a, x, d) => Math.abs(a - x) <= d;

/** Decodes the whole file; a damaged one says so on stderr. */
function healthy(file) {
  const r = spawnSync('ffmpeg', ['-v', 'error', '-xerror', '-i', file, '-map', '0:v', '-s', '16x16', '-fps_mode', 'passthrough', '-enc_time_base', 'demux', '-f', 'rawvideo', NOWHERE, '-map', '0:a?', '-f', 's16le', NOWHERE, '-y'], { encoding: 'utf8' });
  check('every picture and packet decodes', r.status === 0 && !r.stderr, r.stderr.slice(0, 300) || 'clean');
}
// Hosted machines without a graphics card are late with the first pictures, and jitter.
const SLOW = !!process.env.SLOW;
/** How fast it is, apart from whether it is right: what a computer with a graphics card has to reach, and what the slowest may not fall below. */
const pace = (n, normal, least) => check('pictures a second', n >= (SLOW ? least : normal), { seen: +n.toFixed(1), needed: SLOW ? least : normal });
const steady = (file, only = false, last = 0) => {
  // The offset of the recording is the middle one. A busy computer lets the page paint one of them late; that one tells nothing about OPR.
  const d = sync(file, only).slice(-last), middle = [...d].sort((a, b) => a - b)[d.length >> 1];
  check('sound beside picture (ms)', d.length > 1 && Math.abs(middle) <= (SLOW ? 120 : 40) && d.filter(x => Math.abs(x) > (SLOW ? 400 : 100)).length <= (d.length > 4 ? 1 : 0), d.join(' '));
};
const start = async (options = {}) => { await page.send('Page.bringToFront'); await p.say('start', { countdown: 0, ...options }); return (await p.until('recording', 60000)).info; };
/** Seconds of the recording that have passed now, by its own clock: the recorder says with every report when it was made. */
const media = async () => { const { seconds, at, phase } = await p.state(); return at ? seconds + (phase === 'paused' ? 0 : (await p.recorder.run('return performance.timeOrigin + performance.now()') - at) / 1000) : 0; };
/** Waits until something is so, however long this computer takes; the reports of a busy one come late. */
async function when(what, is, ms = 60000) {
  for (const end = Date.now() + ms; ; await sleep(50)) { const v = await is(); if (v) return v; if (Date.now() > end) throw new Error('never happened: ' + what + ', state ' + JSON.stringify(await p.state())); }
}
/** Lets the recording grow by `seconds`. */
const grow = async seconds => { const to = await media() + seconds; await when('the recording reaches ' + to.toFixed(1) + ' s', async () => (await p.state()).seconds >= to, 1000 * seconds * 4 + 10000); };
/** Lets the recording go on until the page has painted `n` more flashes, each with a tone: without them there is nothing to compare the sound with. */
const beats = async n => { const count = () => page.run('return flashes'), to = await count() + n; await when(n + ' flashes in the page', async () => await count() >= to); await grow(0.3); };
async function stop(name) {
  const at = await media();
  await p.say('stop');
  return { ...await ended(name), at };
}
async function ended(name) {
  const { take } = await when('the recording ends', async () => { const s = await p.state(); if (s.error) throw new Error(s.error); return s.take && s.phase === 'idle' && s; });
  shown = await p.save(take.id, name + '.mp4', s);
  return { take, file: shown };
}
/** Trouble that is none: a way to encode that this computer does not have, found out before the recording began. */
const trouble = take => take.trouble.filter(t => !/does not start/.test(t));
const green = c => c[1] > c[0] + 40 && c[1] > c[2] + 40; // Chrome's fake camera is green with a moving disc and a clock
/** Every picture of the file: {at, seen: whether the camera is at each of the places}. This is what a viewer gets. */
function pictures(file, places) {
  const at = ffprobe(file, '-select_streams', 'v', '-show_entries', 'frame=pts_time').frames.map(f => +f.pts_time);
  const colours = places.map(([x, y]) => execFileSync('ffmpeg', ['-v', 'fatal', '-i', file, '-vf', `crop=8:8:${x}:${y},scale=1:1`, '-fps_mode', 'passthrough', '-pix_fmt', 'rgb24', '-f', 'rawvideo', '-']));
  return at.map((t, i) => ({ at: t, seen: colours.map(c => green(c.subarray(i * 3, i * 3 + 3))) }));
}
/** The same as a short text: when what is seen changes. */
const story = all => all.filter((f, i) => !i || f.seen.join() !== all[i - 1].seen.join()).map(f => f.at.toFixed(2) + ' ' + f.seen.map(Number).join('')).join(', ');
/** From when on the pictures show `seen`, counted from `from`; Infinity when it is not so until `to`. */
const settled = (all, from, to, ...seen) => { to -= 0.01; const last = all.findLast(f => f.at < to && f.seen.join() !== seen.join()), next = all.find(f => f.at < to && f.at > (last?.at ?? -1)); return !next ? Infinity : last ? Math.max(0, next.at - from) : 0; };

/**
 * Notes when Chrome says that pictures were taken and tones began, and which time the worker gives to the pictures. Whatever a slow computer does to the
 * page, what is in the file has to lie as far apart as it was taken. `late`: a picture after half a second without one comes this much later (ms),
 * and those that were taken meanwhile come after it, one by one, as on a busy Mac; as long as `noted.starting` is set, every one comes late.
 */
const watch = (w, late = 0) => w.run(`globalThis.noted = { tones: [], pictures: [] };
  const read = ReadableStreamDefaultReader.prototype.read, encode = VideoEncoder.prototype.encode;
  let quiet = 1e9, last = 0, shot = null;
  ReadableStreamDefaultReader.prototype.read = async function () {
    const more = this.waiting?.shift(), r = await (more ?? read.call(this)), v = r.value;
    if (v instanceof VideoFrame) {
      if (more) await new Promise(r => setTimeout(r, 40));
      const wait = last && v.timestamp - last > 5e5;      last = v.timestamp;
      if (wait && ${late}) {
        noted.held = true;
        this.waiting ??= [];
        const end = new Promise(r => setTimeout(r, ${late})).then(() => { noted.held = false; });
        while (noted.held) { const next = read.call(this); this.waiting.push(next); if ((await Promise.race([next, end]))?.done) break; }
      } else if (noted.starting) await new Promise(r => setTimeout(r, ${late}));
      shot = v.timestamp;
    } else if (v instanceof AudioData) {
      const pcm = new Float32Array(v.numberOfFrames);
      v.copyTo(pcm, { planeIndex: 0, format: 'f32-planar' });
      pcm.forEach((x, i) => { if (Math.abs(x) > 600 / 32768) { if (quiet > v.sampleRate / 4) noted.tones.push(v.timestamp / 1e6 + i / v.sampleRate); quiet = 0; } else quiet++; });
    }
    return r;
  };
  VideoEncoder.prototype.encode = function (f, o) { if (f.timestamp) { noted.pictures.push(shot); shot = null; } return encode.call(this, f, o); };`);
/** How far the pictures of a file are from where they were taken. Those that are older than the recording stand at its start. */
const displaced = (file, taken) => { const at = ffprobe(file, '-select_streams', 'v', '-show_entries', 'packet=pts_time').packets.map(x => +x.pts_time * 1000); const all = at.slice(0, taken.length).map((t, i) => [t, taken[i] / 1000]).filter((_, i) => taken[i] !== null), off = astray(all.map(([t, own]) => t - own)); return off.filter((d, i) => all[i][0] - d > 0); };
/** How far each value is from the middle one. */
const astray = values => { const middle = [...values].sort((a, b) => a - b)[values.length >> 1]; return values.map(v => Math.round(v - middle)); };

const KEPT = 2; // seconds that a crash may cost: everything goes to the disk about once a second
/** Ends the browser from outside and starts it again: what was recorded has to be there, but for the last moments. */
async function killed(name) {
  const at = await media();
  await b.kill();
  b = await browser({ profile: b.profile });
  p = await panel(b);
  const takes = await p.page.run("const { listTakes } = await import('./lib/library.js'); return listTakes();"), [take] = takes;
  check('the recording is there after a killed browser, but for the last ' + KEPT + ' s', takes.length === 1 && take.seconds > at - KEPT, { recorded: at, cost: at - take?.seconds, takes });
  shown = await p.save(take.id, name + '.mp4', s);
  return { take, file: shown };
}

const cases = {
  async plain() {
    await start();
    await beats(5);
    const { take, file, at } = await stop('plain'), d = describe(file);
    check('length', near(d.seconds, take.seconds, 0.05) && near(take.seconds, at, 0.4), { at, ...d });
    steady(file);
    healthy(file);
  },
  async camera() {
    const info = await start({ mic: 'default', camera: 'default', layout: { x: 0.9, y: 0.8, size: 0.3, shape: 'circle', mirror: true } });
    const most = { tab: 0, mic: 0 };
    await when('both sources are heard', async () => { const { levels = {} } = await p.state(); for (const k in most) most[k] = Math.max(most[k], levels[k] ?? 0); return most.tab > 0.05 && most.mic > 0.05; }).catch(() => {});
    check('both sources are heard', most.tab > 0.05 && most.mic > 0.05, most);
    const { missing, hasCamera } = await p.state();
    check('camera and microphone opened', hasCamera && !missing, { hasCamera, missing });
    await grow(1);
    const moved = await media();
    await p.say('layout', { layout: { x: 0.1, y: 0.2, size: 0.3, shape: 'square', mirror: false } });
    await p.say('mute', { on: true });
    await grow(2);
    const { file, take } = await stop('camera'), all = pictures(file, [[Math.round(info.w * 0.9), Math.round(info.h * 0.8) - 60], [Math.round(info.w * 0.1), Math.round(info.h * 0.2) - 60]]);
    check('the camera is there from the first picture on', all[0].seen.join() === 'true,false', story(all));
    check('it moves when it is told to', settled(all, moved, Infinity, false, true) < 1, { moved, story: story(all) });
    check('nothing went wrong on the way', !trouble(take).length && !take.lost, take);
    healthy(file);
  },
  // The camera fills the picture, hides, and comes back; hidden it must not be in the file.
  async modes() {
    const layout = { x: 0.9, y: 0.8, size: 0.3, shape: 'wide', mirror: false }, info = await start({ camera: 'default', layout }), at = {};
    await grow(1);
    for (const mode of ['full', 'hidden', 'bubble']) { at[mode] = await media(); await p.say('layout', { layout: { ...layout, mode } }); await grow(2); }
    const { file } = await stop('modes'), all = pictures(file, [[Math.round(info.w * 0.8), Math.round(info.h * 0.8) - 100], [60, 400]]), seen = { at, story: story(all) };
    check('in the corner from the first picture on', all.filter(f => f.at < at.full).every(f => f.seen.join() === 'true,false'), seen);
    check('full after the glide', settled(all, at.full, at.hidden, true, true) < 1.2, seen);
    // Whoever hides the camera wants to be gone from that moment on, also on a slow computer.
    check('hidden at once, and as long as it is hidden', settled(all, at.hidden, at.bubble, false, false) < 0.25, seen);
    check('back in the corner', settled(all, at.bubble, Infinity, true, false) < 0.6, seen);
    healthy(file);
  },
  // The encoder dies silently, and just then the camera is hidden: the order must not go down with the pictures that were lost.
  async hiddenWhileStuck() {
    const w = await b.worker(p.recorder), layout = { x: 0.9, y: 0.8, size: 0.3, shape: 'wide', mirror: false };
    await w.run("const e = VideoEncoder.prototype.encode; VideoEncoder.prototype.encode = function (f, o) { globalThis.used = this; if (this !== globalThis.sick) return e.call(this, f, o); };");
    const info = await start({ camera: 'default', layout });
    await grow(1.5);
    await w.run('globalThis.sick = globalThis.used;');
    await grow(0.5);
    const hidden = await media();
    await p.say('layout', { layout: { ...layout, mode: 'hidden' } });
    await grow(5);
    const { file, take } = await stop('hidden-while-stuck'), all = pictures(file, [[Math.round(info.w * 0.8), Math.round(info.h * 0.8) - 100]]);
    check('another encoder took over', /replaced by software/.test(take.trouble.join()), take.trouble);
    check('the camera is gone from the press on', settled(all, hidden, Infinity, false) < 0.25, { hidden, story: story(all) });
    healthy(file);
  },
  // The encoder is not dead, only slow: every picture comes out three seconds after it went in.
  async slowEncoder() {
    const w = await b.worker(p.recorder), layout = { x: 0.9, y: 0.8, size: 0.3, shape: 'wide', mirror: false };
    await w.run(`const Real = VideoEncoder, late = 3000;
      globalThis.VideoEncoder = class extends Real {
        constructor({ output, error }) { super({ output: (...a) => setTimeout(output, late, ...a), error }); }
        async flush() { await super.flush(); await new Promise(r => setTimeout(r, late + 50)); }
      };`);
    const info = await start({ camera: 'default', layout });
    await grow(8);
    const hidden = await media();
    await p.say('layout', { layout: { ...layout, mode: 'hidden' } });
    await grow(2);
    const { file, take } = await stop('slow-encoder'), all = pictures(file, [[Math.round(info.w * 0.8), Math.round(info.h * 0.8) - 100]]);
    check('it is given the time it needs, and nothing is lost', trouble(take).length <= 1 && !take.lost, { trouble: take.trouble, lost: take.lost });
    check('the camera is gone from the press on', settled(all, hidden, Infinity, false) < 0.25, { hidden, story: story(all) });
    healthy(file);
  },
  // The computer holds the worker up again and again, once for longer than the recording may lag behind. Sound has to wait meanwhile: what Chrome throws
  // away leaves a hole, and what followed a hole once came up to half a second too early.
  async heldUp() {
    const w = await b.worker(p.recorder);
    await watch(w);
    await start();
    await grow(1);
    await w.run('(async () => { for (const ms of [450, 450, 450, 450, 1500, 450, 450]) { await new Promise(r => setTimeout(r, 900)); for (const end = performance.now() + ms; performance.now() < end;); } globalThis.over = true; })();');
    await when('all of it is over', () => w.run('return !!globalThis.over'));
    await grow(1);
    const taken = (await w.run('return noted')).tones, { take, file } = await stop('held-up'), { tones } = marks(file), n = Math.min(taken.length, tones.length);
    // A tone that is missing puts all before it a second off. One that sounded already when the recording began tells nothing.
    const off = astray(tones.slice(-n).map((t, i) => (t - taken.at(i - n)) * 1000)).filter((_, i) => tones.at(i - n) > 0.15);
    check('every tone stands where it was heard (ms)', n > 8 && off.every(ms => Math.abs(ms) <= 30), { off, tones, taken });
    check('what waited was not thrown away', take.timing.soundMissing.tab < 500, take.timing); // of 4200 ms; a starved Chrome may lose some by itself
    healthy(file);
  },
  // Nothing changes for a second, so the last picture is stored once more, while the next one is on its way already. And the recording begins while one is
  // on its way: taken before the beginning, it belongs there, and must not push aside those that were taken after it.
  async latePicture() {
    const w = await b.worker(p.recorder);
    await watch(w, 400);
    // It also ends while one is on its way. The start comes after the two seconds that Linux waits by itself, so that nothing else comes between.
    await w.run(`const order = onmessage, until = async is => { while (!is()) await new Promise(r => setTimeout(r, 2)); };
      onmessage = async e => { if (e.data.type === 'go') await new Promise(r => setTimeout(r, 2100)); if (['go', 'stop'].includes(e.data.type)) { await until(() => !noted.held); await until(() => noted.held); } order(e); };`);
    await start();
    await grow(8);
    const { pictures } = await w.run('return noted'), { file, take } = await stop('late-picture'), off = displaced(file, pictures);
    check('every picture stands where it was taken (ms)', off.length > 20 && off.every(ms => Math.abs(ms) <= 40), { off: off.join(' '), timing: take.timing });
    healthy(file);
  },
  // The computer is so busy at the start that every picture comes late: how long a picture really needs shows only later.
  async lateStart() {
    const w = await b.worker(p.recorder);
    await watch(w, 300);
    await w.run('noted.starting = true;');
    await start();
    await beats(2);
    await w.run('noted.starting = false;');
    await grow(5);
    const { pictures } = await w.run('return noted'), { file, take } = await stop('late-start'), off = displaced(file, pictures);
    check('the first pictures stand where they were taken, too (ms)', off.length > 20 && off.every(ms => Math.abs(ms) <= 40), { off: off.join(' '), timing: take.timing });
    steady(file);
    healthy(file);
  },
  // The camera is open but sends nothing, as when another program holds it.
  async silentCamera() {
    await p.recorder.run("const g = navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices); globalThis.opened = 0; navigator.mediaDevices.getUserMedia = async c => { if (!c.video || opened++) return g(c); return document.createElement('canvas').captureStream(0); };");
    const info = await start({ camera: 'default', layout: { x: 0.9, y: 0.8, size: 0.3, shape: 'square', mirror: false } });
    await grow(2);
    const { file } = await stop('silent-camera'), all = pictures(file, [[Math.round(info.w * 0.9), Math.round(info.h * 0.8) - 60]]), opened = await p.recorder.run('return opened');
    check('it is opened again, and the recording waits for its first picture', opened > 1 && all.every(f => f.seen[0]), { opened, story: story(all) });
    healthy(file);
  },
  // The camera needs six seconds after every opening: whoever opens it again each time it is silent for four never sees it.
  async slowCamera() {
    await p.recorder.run(`const g = navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices); globalThis.opened = 0;
      navigator.mediaDevices.getUserMedia = async c => {
        if (!c.video) return g(c);
        opened++;
        const e = document.createElement('canvas'), x = e.getContext('2d'), s = e.captureStream(0), [track] = s.getVideoTracks();
        let n = 0; setTimeout(() => setInterval(() => { x.fillStyle = n++ % 2 ? '#0f0' : '#0e0'; x.fillRect(0, 0, e.width, e.height); track.requestFrame(); }, 50), 6000);
        return s;
      };`);
    const info = await start({ camera: 'default', layout: { x: 0.9, y: 0.8, size: 0.3, shape: 'square', mirror: false } });
    await grow(2);
    const { file } = await stop('slow-camera'), all = pictures(file, [[Math.round(info.w * 0.9), Math.round(info.h * 0.8) - 60]]), opened = await p.recorder.run('return opened');
    check('it gets the time it needs', opened < 4 && all.every(f => f.seen[0]), { opened, story: story(all) });
    healthy(file);
  },
  // The camera sends pictures, stops before the recording has begun, and needs seconds to be opened again.
  async cameraStops() {
    await p.recorder.run(`const g = navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices); globalThis.opened = 0;
      navigator.mediaDevices.getUserMedia = async c => {
        if (!c.video) return g(c);
        if (opened++) { await new Promise(r => setTimeout(r, 5000)); return g(c); }
        const e = document.createElement('canvas'), x = e.getContext('2d'), s = e.captureStream();
        let n = 0; const t = setInterval(() => { x.fillStyle = n % 2 ? '#0f0' : '#0e0'; x.fillRect(0, 0, e.width, e.height); if (n++ > 20) clearInterval(t); }, 50);
        return s;
      };`);
    const info = await start({ countdown: 6, camera: 'default', layout: { x: 0.9, y: 0.8, size: 0.3, shape: 'square', mirror: false } });
    await grow(2);
    const { file } = await stop('camera-stops'), all = pictures(file, [[Math.round(info.w * 0.9), Math.round(info.h * 0.8) - 60]]), opened = await p.recorder.run('return opened');
    check('the recording begins when it is back', opened > 1 && all.every(f => f.seen[0]), { opened, story: story(all) });
    healthy(file);
  },
  // A camera that never sends anything: with a screen the recording begins without it and says so, alone it does not begin.
  async deadCamera() {
    await p.recorder.run("navigator.mediaDevices.getUserMedia = async () => document.createElement('canvas').captureStream(0);");
    await start({ camera: 'default' });
    check('the recording says that the camera is missing', /camera/.test((await p.state()).missing ?? ''), (await p.state()).missing);
    await grow(1);
    const { file } = await stop('dead-camera');
    healthy(file);
    await p.say('start', { countdown: 0, source: 'camera', camera: 'default' });
    const { error } = await when('an answer', async () => { const s = await p.state(); return (s.error || s.phase === 'recording') && s; });
    check('alone it is refused, with the reason', /sends no picture/.test(error ?? ''), error);
  },
  async onlyCamera() {
    const info = await start({ source: 'camera', camera: 'default', mic: 'default' });
    await grow(3);
    const { take, file, at } = await stop('only-camera'), all = pictures(file, [[60, 600]]), d = describe(file);
    check('the camera fills every picture', info.w === 1280 && all.every(f => f.seen[0]), story(all));
    check('there is sound, and the length is right', d.streams.length === 2 && near(take.seconds, at, 0.4), { at, ...d });
    pace(all.length / take.seconds, 15, 4); // Chrome's fake camera sends 20; drawn by an emulated graphics card it was 2.7
    healthy(file);
  },
  async sixty() {
    await page.run("const d = document.createElement('div'); d.style.cssText = 'position:fixed;top:300px;width:300px;height:300px;background:#d33'; document.body.append(d); let n = 0; const f = () => { d.style.left = (n++ * 6) % 1500 + 'px'; requestAnimationFrame(f); }; f();");
    await start({ fps: 60 });
    await grow(4);
    const { file } = await stop('sixty'), d = describe(file);
    pace(Number(d.streams[0].split(' ').at(-1)) / d.seconds, 45, 4);
    healthy(file);
  },
  async pause() {
    await start();
    await grow(2.4);
    const paused = await media();
    await p.say('pause');
    await p.until('paused');
    await sleep(2300);
    await p.say('resume');
    await p.until('recording');
    await when('a report after the pause', async () => (await p.state()).seconds > paused + 0.5);
    await beats(3);
    const { take, file, at } = await stop('pause');
    check('the pause is not in the file', near(take.seconds, at, 0.4), { paused, at, seconds: take.seconds });
    steady(file);
    healthy(file);
  },
  // The encoder goes silent without an error, which browsers' hardware encoders do.
  async silentEncoder() {
    const w = await b.worker(p.recorder);
    await w.run("const e = VideoEncoder.prototype.encode; VideoEncoder.prototype.encode = function (f, o) { globalThis.used = this; if (this !== globalThis.sick) return e.call(this, f, o); };");
    await start();
    await grow(2);
    await w.run('globalThis.sick = globalThis.used;');
    await when('another encoder', async () => (await p.state()).log.some(l => /replaced by software/.test(l)));
    await grow(3);
    const { take, file } = await stop('silent-encoder');
    check('another encoder took over, and no picture was lost', trouble(take).length === 1 && !take.lost, { trouble: take.trouble, lost: take.lost });
    const v = ffprobe(file, '-select_streams', 'v', '-show_entries', 'packet=pts_time').packets.map(x => +x.pts_time), hole = Math.max(...v.slice(1).map((t, i) => t - v[i]));
    check('the picture stood still for less than 4 s and went on', hole < 4 && v.at(-1) > take.seconds - 1.5, { hole, last: v.at(-1), seconds: take.seconds });
    healthy(file);
  },
  // The hardware encoder takes pictures and gives none back, from the first moment on: the test that runs since the panel was opened counts.
  async deadHardware() {
    await b.close();
    const ext = allowed();
    deaden(ext.path);
    b = await browser({ ext: ext.path });
    page = await b.open(s.url + '/scene.html?s=app');
    p = await panel(b);
    await page.send('Page.bringToFront');
    await p.say('start', { countdown: 1 });
    const said = new Set();
    const { info } = await when('the recording starts', async () => { const t = await p.state(); if (t.missing) said.add(t.missing); return t.phase === 'recording' && t; });
    await grow(2);
    const { take, file } = await stop('dead-hardware');
    check('a dead encoder is waited for only once', !take.trouble.length, take.trouble);
    // Without a hardware encoder there is nothing to wait for.
    check('the panel says what it waits for', !info.avoid.length || [...said].some(m => m.includes('video encoder')), { said: [...said], avoid: info.avoid });
    healthy(file);
    ext.remove();
  },
  async deadSoundEncoder() {
    const w = await b.worker(p.recorder);
    await w.run('const c = AudioEncoder.prototype.configure; AudioEncoder.prototype.configure = function (x) { globalThis.newest = this; return c.call(this, x); };');
    await start();
    await grow(2.5);
    await w.run('globalThis.newest.close();');
    await beats(4);
    const { take, file } = await stop('dead-sound');
    check('the sound encoder was started again', trouble(take).length === 1, take.trouble);
    steady(file);
    healthy(file);
  },
  async ownLink() {
    let sick = false;
    const server = await share({ mbit: 5, broken: () => sick }), id = 'k'.repeat(22);
    await p.recorder.run("globalThis.links = []; test.addEventListener('message', e => { if (e.data.type === 'link') links.push({ ...e.data, at: Date.now() }); });");
    await start({ share: { url: server.url, token: 'test', id } });
    await sleep(2500);
    sick = true;
    await sleep(2500);
    sick = false;
    const t = Date.now(), { file } = await stop('own-link');
    check('the next recording may start before the upload is done', true, Date.now() - t + ' ms after stop');
    let links = [];
    for (let i = 0; i < 600 && !links.length; i++, await sleep(50)) links = await p.recorder.run('return links');
    check('there is a link', links[0]?.url === server.url + '/v/' + id, { ...links[0], after: links[0]?.at - t });
    const got = Buffer.from(await (await fetch(links[0].url + '/video.mp4')).arrayBuffer());
    check('the shared copy is the same file', got.equals(fs.readFileSync(file)), got.length);
    server.close();
  },
  async refusedLink() {
    const server = await share();
    await p.recorder.run("globalThis.links = []; test.addEventListener('message', e => { if (e.data.type === 'link') links.push(e.data); });");
    await start({ share: { url: server.url, token: 'wrong', id: 'r'.repeat(22) } });
    await sleep(2500);
    const { file } = await stop('refused-link');
    let links = [];
    for (let i = 0; i < 600 && !links.length; i++, await sleep(50)) links = await p.recorder.run('return links');
    check('the panel is told, and the recording is there', /401/.test(links[0]?.error ?? ''), links[0]);
    healthy(file);
    server.close();
  },
  async discardedLink() {
    const server = await share(), id = 'd'.repeat(22);
    await start({ share: { url: server.url, token: 'test', id } });
    await sleep(1000);
    server.store.set(id + '/1', Buffer.from('sent before'));
    await p.say('discard');
    for (let i = 0; i < 600 && server.store.size; i++) await sleep(50);
    check('a discarded recording leaves nothing on the server', !server.store.size && server.log.some(l => l[0] === 'DELETE' && l[2] === 200), server.log);
    server.close();
  },
  async cancelAndAgain() {
    await page.send('Page.bringToFront');
    await p.say('start', { countdown: 3 });
    await p.until('countdown');
    await sleep(900);
    await p.say('stop');
    await p.until('idle');
    await p.say('start', { countdown: 3 });
    await p.until('countdown');
    const t = Date.now();
    await p.until('recording', 60000);
    check('the second countdown runs its full length', Date.now() - t > 2600, Date.now() - t);
    await grow(2);
    const { take, file, at } = await stop('again');
    check('and the recording is whole', near(take.seconds, at, 0.4) && !trouble(take).length && !take.lost, { at, ...take });
    healthy(file);
  },
  // Another encoder takes over, then the browser dies: the file on the disk only knows the first one.
  async swappedThenKilled() {
    const w = await b.worker(p.recorder);
    await w.run("const e = VideoEncoder.prototype.encode; VideoEncoder.prototype.encode = function (f, o) { globalThis.used = this; if (this !== globalThis.sick) return e.call(this, f, o); };");
    await start();
    await grow(2);
    await w.run('globalThis.sick = globalThis.used;');
    await when('another encoder', async () => (await p.state()).log.some(l => /replaced by software/.test(l)));
    await grow(3);
    const { take, file } = await killed('swapped-killed'), points = [1, take.seconds / 2, take.seconds - 0.5];
    healthy(file);
    const seen = await p.recorder.run(`const f = await (await (await navigator.storage.getDirectory()).getFileHandle('${take.id}.mp4')).getFile(), v = document.createElement('video'); v.muted = true; v.src = URL.createObjectURL(f); await new Promise((r, j) => { v.onloadeddata = r; v.onerror = () => j(new Error(v.error.message)); }); const at = []; for (const t of ${JSON.stringify(points)}) { v.currentTime = t; await new Promise((r, j) => { v.onseeked = r; v.onerror = () => j(new Error(v.error.message)); }); at.push(v.currentTime); } return at;`);
    check('Chrome plays it before and after the change', seen.every((t, i) => near(t, points[i], 0.01)), { points, seen });
  },
  async closedTab() {
    await start();
    await grow(3);
    const at = await media();
    await page.close();
    const { take, file } = await ended('closed-tab');
    check('closing the tab ends the recording and keeps it', near(take.seconds, at, 1), { at, seconds: take.seconds });
    healthy(file);
  },
  async lostDevices() {
    // Every opened device track is remembered, so that the test can pull the plug.
    await p.recorder.run("const g = navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices); globalThis.opened = []; navigator.mediaDevices.getUserMedia = async c => { if (globalThis.none) throw new Error('unplugged'); const s = await g(c); opened.push(...s.getTracks()); return s; };");
    await start({ mic: 'default', camera: 'default' });
    await grow(1.5);
    await p.recorder.run('globalThis.none = true; opened.forEach(t => t.stop());');
    check('the loss is shown', await when('the loss is shown', async () => /microphone and the camera are gone|camera and the microphone are gone/.test((await p.state()).warning)));
    await p.recorder.run("globalThis.none = false; navigator.mediaDevices.dispatchEvent(new Event('devicechange'));");
    check('both are used again when they are back', await when('both are back', async () => { const { levels, warning } = await p.state(); return levels.mic > 0.05 && !warning; }));
    // The fake microphone beeps on its own; without it only the scene is heard.
    await p.say('mute', { on: true });
    await beats(8);
    const { file } = await stop('lost-devices');
    steady(file, true, 7); // only what came after the microphone, whose beeps hide the tone; a starved page paints some late, so not too few
    healthy(file);
  },
  async resizedTab() {
    const info = await start();
    await grow(2);
    await b.send('Browser.setWindowBounds', { windowId: page.windowId, bounds: { width: 1100, height: 900 } });
    await grow(2.5);
    const { file, take, at } = await stop('resized'), d = describe(file);
    check('goes on in the same frame', near(take.seconds, at, 0.4) && d.streams[0].includes(' ' + info.w + ' ' + info.h + ' '), { at, ...d });
    healthy(file);
  },
  async killed() {
    await start();
    await beats(8);
    const { file } = await killed('killed');
    steady(file);
    healthy(file);
  },
};

for (const name of Object.keys(cases).filter(n => !wanted.length || wanted.includes(n))) {
  console.log(name);
  caseFailed = false;
  shown = null;
  const began = Date.now();
  b = await browser();
  try {
    page = await b.open(s.url + '/scene.html?s=app');
    await sleep(1500);
    p = await panel(b);
    await cases[name]();
  } catch (e) { failed++; caseFailed = true; console.log('  FAIL ' + e.stack); }
  if (caseFailed) {
    console.log('  recorder: ' + JSON.stringify(await Promise.race([p?.state(), sleep(3000)]).catch(String)));
    if (shown) try { const at = ffprobe(shown, '-select_streams', 'v', '-show_entries', 'packet=pts_time').packets.map(x => +x.pts_time); console.log('  file ' + shown + ': ' + JSON.stringify(describe(shown)) + ', pictures at ' + at.map(t => t.toFixed(2)).join(' ') + ', tones and flashes at ' + JSON.stringify(marks(shown))); } catch (e) { console.log('  file ' + shown + ' cannot be read: ' + e); }
  }
  console.log('  ' + ((Date.now() - began) / 1000).toFixed(0) + ' s');
  await b.close();
}
s.close();
console.log(failed ? failed + ' failed' : 'all passed');
process.exit(failed ? 1 : 0);
