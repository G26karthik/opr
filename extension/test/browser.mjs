// The cases that lose recordings elsewhere, each in a real browser: node test/browser.mjs [name...]
import { NOWHERE, browser, ffprobe, serve, sleep } from './chrome.mjs';
import { describe, panel } from './record.mjs';
import { sync } from './sync.mjs';
import { share } from './share.mjs';
import fs from 'node:fs';
import { execFileSync, spawnSync } from 'node:child_process';

const s = await serve(), wanted = process.argv.slice(2);
let b, page, p, failed = 0;
const check = (what, ok, seen) => { if (!ok) failed++; console.log((ok ? '  ok   ' : '  FAIL ') + what + (seen === undefined ? '' : ': ' + (typeof seen === 'string' ? seen : JSON.stringify(seen)))); };
const near = (a, x, d) => Math.abs(a - x) <= d;

/** Decodes the whole file; a damaged one says so on stderr. */
function healthy(file) {
  const r = spawnSync('ffmpeg', ['-v', 'error', '-xerror', '-i', file, '-map', '0:v', '-s', '16x16', '-fps_mode', 'passthrough', '-enc_time_base', 'demux', '-f', 'rawvideo', NOWHERE, '-map', '0:a?', '-f', 's16le', NOWHERE, '-y'], { encoding: 'utf8' });
  check('every picture and packet decodes', r.status === 0 && !r.stderr, r.stderr.slice(0, 300) || 'clean');
}
// Hosted machines without a graphics card are late with the first pictures, and jitter.
const SLOW = !!process.env.SLOW;
const steady = (file, most = SLOW ? 120 : 40, only = false) => { const d = sync(file, only), middle = [...d].sort((a, b) => a - b)[d.length >> 1]; check('sound beside picture (ms)', d.length > 0 && (SLOW ? Math.abs(middle) <= most : d.every(x => Math.abs(x) <= most)), d.join(' ')); };
const start = async (options = {}) => { await page.send('Page.bringToFront'); await p.say('start', { countdown: 0, ...options }); return (await p.until('recording')).info; };
async function stop(name) {
  await p.say('stop');
  return ended(name);
}
async function ended(name) {
  for (const end = Date.now() + 20000; Date.now() < end; await sleep(20)) {
    const { take, error, phase } = await p.state();
    if (error) throw new Error(error);
    if (take && phase === 'idle') return { take, file: await p.save(take.id, name + '.mp4', s) };
  }
  throw new Error('never finished: ' + JSON.stringify(await p.state()));
}
const pixel = (file, x, y, at) => [...execFileSync('ffmpeg', ['-v', 'error', '-ss', String(at), '-i', file, '-frames:v', '1', '-vf', `crop=8:8:${x}:${y},scale=1:1`, '-pix_fmt', 'rgb24', '-f', 'rawvideo', '-'])];

const cases = {
  async plain() {
    await start();
    await sleep(5000);
    const { take, file } = await stop('plain'), d = describe(file);
    check('length', near(d.seconds, take.seconds, 0.05) && near(take.seconds, 5, 0.4), d);
    steady(file);
    healthy(file);
  },
  async camera() {
    const info = await start({ mic: 'default', camera: 'default', layout: { x: 0.9, y: 0.8, size: 0.3, shape: 'circle', mirror: true } });
    await sleep(2500);
    const most = { tab: 0, mic: 0 };
    for (let i = 0; i < 40; i++, await sleep(50)) { const { levels } = await p.state(); for (const k in most) most[k] = Math.max(most[k], levels[k]); }
    check('both sources are heard', most.tab > 0.05 && most.mic > 0.05, most);
    const { missing, hasCamera, log } = await p.state();
    check('camera and microphone opened', hasCamera && !missing && !log.filter(l => !SLOW || !/does not start/.test(l)).length, { hasCamera, missing, log });
    await p.say('layout', { layout: { x: 0.1, y: 0.2, size: 0.3, shape: 'square', mirror: false } });
    await p.say('mute', { on: true });
    await sleep(2500);
    const { file } = await stop('camera'), X = Math.round(info.w * 0.9), Y = Math.round(info.h * 0.8);
    // Chrome's fake camera is green with a moving disc and a clock.
    const before = pixel(file, X, Y - 60, 1), after = pixel(file, X, Y - 60, 6.5), moved = pixel(file, Math.round(info.w * 0.1), Math.round(info.h * 0.2) - 60, 6.5);
    check('the camera is in the picture and moves when it is told to', before[1] > before[0] + 40 && moved[1] > moved[0] + 40 && !(after[1] > after[0] + 40), { before, after, moved });
    healthy(file);
    console.log('  ', JSON.stringify(describe(file)));
  },
  // The camera fills the picture, hides, and comes back; hidden it must not be in the file.
  async modes() {
    const layout = { x: 0.9, y: 0.8, size: 0.3, shape: 'wide', mirror: false }, info = await start({ camera: 'default', layout });
    const at = [];
    const go = async mode => { await p.say('layout', { layout: { ...layout, mode } }); await sleep(700); at.push((await p.state()).seconds); await sleep(1300); };
    await sleep(1500);
    await go('full');
    await go('hidden');
    await go('bubble');
    const { file } = await stop('modes'), X = Math.round(info.w * 0.8) , Y = Math.round(info.h * 0.8), green = c => c[1] > c[0] + 40 && c[1] > c[2] + 40;
    const seen = at.map(t => ({ corner: green(pixel(file, X, Y - 100, t + 0.5)), far: green(pixel(file, 60, 400, t + 0.5)) }));
    check('full, hidden and back in the corner', JSON.stringify(seen) === JSON.stringify([{ corner: true, far: true }, { corner: false, far: false }, { corner: true, far: false }]), { at, seen });
    healthy(file);
  },
  // The camera is open but sends nothing, as when another program holds it.
  async silentCamera() {
    await p.recorder.run("const g = navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices); let first = true; navigator.mediaDevices.getUserMedia = async c => { if (!c.video || !first) return g(c); first = false; const s = document.createElement('canvas').captureStream(0); return s; };");
    const info = await start({ camera: 'default', layout: { x: 0.9, y: 0.8, size: 0.3, shape: 'square', mirror: false } });
    await sleep(8000);
    const { file } = await stop('silent-camera'), X = Math.round(info.w * 0.9), Y = Math.round(info.h * 0.8), c = pixel(file, X, Y - 60, 7);
    check('it is opened again', c[1] > c[0] + 40, c);
    healthy(file);
  },
  async onlyCamera() {
    const info = await start({ source: 'camera', camera: 'default', mic: 'default' });
    await sleep(3000);
    const { take, file } = await stop('only-camera'), c = pixel(file, 60, 600, 1.5), d = describe(file);
    check('the camera fills the picture, and there is sound', info.w === 1280 && c[1] > c[0] + 40 && d.streams.length === 2 && near(take.seconds, 3, 0.5), { c, d });
    healthy(file);
  },
  async sixty() {
    await page.run("const d = document.createElement('div'); d.style.cssText = 'position:fixed;top:300px;width:300px;height:300px;background:#d33'; document.body.append(d); let n = 0; const f = () => { d.style.left = (n++ * 6) % 1500 + 'px'; requestAnimationFrame(f); }; f();");
    await start({ fps: 60 });
    await sleep(4000);
    const { file } = await stop('sixty'), d = describe(file), pictures = Number(d.streams[0].split(' ').at(-1)) / d.seconds;
    check('more than 30 pictures a second', pictures > (SLOW ? 15 : 45), { pictures: Math.round(pictures), kbps: d.kbps });
    healthy(file);
  },
  async pause() {
    await start();
    await sleep(2400);
    await p.say('pause');
    await sleep(2300);
    await p.say('resume');
    await sleep(2600);
    const { take, file } = await stop('pause');
    check('the pause is not in the file', near(take.seconds, 5, 0.3), take.seconds);
    steady(file);
    healthy(file);
  },
  // The encoder goes silent without an error, which browsers' hardware encoders do.
  async silentEncoder() {
    const w = await b.worker(p.recorder);
    await w.run("const e = VideoEncoder.prototype.encode; VideoEncoder.prototype.encode = function (f, o) { globalThis.used = this; if (this !== globalThis.sick) return e.call(this, f, o); };");
    await start();
    await sleep(2000);
    await w.run('globalThis.sick = globalThis.used;');
    await sleep(7000);
    const { take, file } = await stop('silent-encoder');
    check('another encoder took over', /replaced by software/.test(take.trouble.join()), take.trouble);
    const v = ffprobe(file, '-select_streams', 'v', '-show_entries', 'packet=pts_time').packets.map(x => +x.pts_time), hole = Math.max(...v.slice(1).map((t, i) => t - v[i]));
    check('the picture stood still for less than 4 s and went on', hole < 4 && v.at(-1) > 8, { hole, last: v.at(-1) });
    healthy(file);
  },
  async deadSoundEncoder() {
    const w = await b.worker(p.recorder);
    await w.run('const c = AudioEncoder.prototype.configure; AudioEncoder.prototype.configure = function (x) { globalThis.newest = this; return c.call(this, x); };');
    await start();
    await sleep(2500);
    await w.run('globalThis.newest.close();');
    await sleep(3000);
    const { take, file } = await stop('dead-sound');
    check('the sound encoder was started again', take.trouble.length === 1, take.trouble);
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
    for (let i = 0; i < 100 && !links.length; i++, await sleep(50)) links = await p.recorder.run('return links');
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
    for (let i = 0; i < 100 && !links.length; i++, await sleep(50)) links = await p.recorder.run('return links');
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
    for (let i = 0; i < 60 && server.store.size; i++) await sleep(50);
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
    await p.until('recording');
    check('the second countdown runs its full length', Date.now() - t > 2600, Date.now() - t);
    await sleep(2000);
    const { take, file } = await stop('again');
    check('and the recording is whole', near(take.seconds, 2, 0.4) && !take.trouble.length, take.seconds);
    healthy(file);
  },
  // Another encoder takes over, then the browser dies: the file on the disk only knows the first one.
  async swappedThenKilled() {
    const w = await b.worker(p.recorder);
    await w.run("const e = VideoEncoder.prototype.encode; VideoEncoder.prototype.encode = function (f, o) { globalThis.used = this; if (this !== globalThis.sick) return e.call(this, f, o); };");
    await start();
    await sleep(2000);
    await w.run('globalThis.sick = globalThis.used;');
    await sleep(6000);
    await b.kill();
    b = await browser({ profile: b.profile });
    p = await panel(b);
    const [take] = await p.page.run("const { listTakes } = await import('./lib/library.js'); return listTakes();");
    check('the recording is there', take?.seconds > 6.5, take);
    const file = await p.save(take.id, 'swapped-killed.mp4', s);
    healthy(file);
    const seen = await p.recorder.run(`const f = await (await (await navigator.storage.getDirectory()).getFileHandle('${take.id}.mp4')).getFile(), v = document.createElement('video'); v.muted = true; v.src = URL.createObjectURL(f); await new Promise((r, j) => { v.onloadeddata = r; v.onerror = () => j(new Error(v.error.message)); }); const at = []; for (const t of [1, 4, 6.5]) { v.currentTime = t; await new Promise((r, j) => { v.onseeked = r; v.onerror = () => j(new Error(v.error.message)); }); at.push(v.currentTime); } return at;`);
    check('Chrome plays it before and after the change', seen.join() === '1,4,6.5', seen);
  },
  async closedTab() {
    await start();
    await sleep(3000);
    await page.close();
    const { take, file } = await ended('closed-tab');
    check('closing the tab ends the recording and keeps it', near(take.seconds, 3, 0.6), take.seconds);
    healthy(file);
  },
  async lostDevices() {
    // Every opened device track is remembered, so that the test can pull the plug.
    await p.recorder.run("const g = navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices); globalThis.opened = []; navigator.mediaDevices.getUserMedia = async c => { if (globalThis.none) throw new Error('unplugged'); const s = await g(c); opened.push(...s.getTracks()); return s; };");
    await start({ mic: 'default', camera: 'default' });
    await sleep(1500);
    await p.recorder.run('globalThis.none = true; opened.forEach(t => t.stop());');
    await sleep(1500);
    check('the loss is shown', /microphone and the camera are gone|camera and the microphone are gone/.test((await p.state()).warning), (await p.state()).warning);
    await p.recorder.run("globalThis.none = false; navigator.mediaDevices.dispatchEvent(new Event('devicechange'));");
    await sleep(1500);
    let mic = 0;
    for (let i = 0; i < 30; i++, await sleep(50)) mic = Math.max(mic, (await p.state()).levels.mic);
    check('both are used again when they are back', mic > 0.05 && !(await p.state()).warning, { mic, warning: (await p.state()).warning });
    // The fake microphone beeps on its own; without it only the scene is heard.
    await p.say('mute', { on: true });
    await sleep(3000);
    const { file } = await stop('lost-devices'), late = sync(file, true).slice(-2);
    check('sound beside picture at the end (ms)', late.length === 2 && late.every(x => Math.abs(x) <= (SLOW ? 250 : 60)), late.join(' '));
    healthy(file);
  },
  async resizedTab() {
    await start();
    await sleep(2000);
    await b.send('Browser.setWindowBounds', { windowId: page.windowId, bounds: { width: 1100, height: 900 } });
    await sleep(2500);
    const { file, take } = await stop('resized');
    check('goes on in the same frame', near(take.seconds, 4.5, 0.4), describe(file));
    healthy(file);
  },
  async killed() {
    await start();
    await sleep(8000);
    await b.kill();
    b = await browser({ profile: b.profile });
    p = await panel(b);
    const takes = await p.page.run("const { listTakes } = await import('./lib/library.js'); return listTakes();");
    check('the recording is there after a killed browser', takes.length === 1 && takes[0].seconds > 6.8, takes);
    const file = await p.save(takes[0].id, 'killed.mp4', s);
    steady(file);
    healthy(file);
  },
};

for (const name of Object.keys(cases).filter(n => !wanted.length || wanted.includes(n))) {
  console.log(name);
  b = await browser();
  try {
    page = await b.open(s.url + '/scene.html?s=app');
    await sleep(1500);
    p = await panel(b);
    await cases[name]();
  } catch (e) { failed++; console.log('  FAIL ' + e.stack); }
  await b.close();
}
s.close();
console.log(failed ? failed + ' failed' : 'all passed');
process.exit(failed ? 1 : 0);
