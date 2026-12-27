// A throwaway Chrome with the extension, driven over a pipe. No device is opened: pages here never ask for one except Chrome's fake camera
// and microphone, sound output is off, and the picker is answered by a switch.
import { execFileSync, spawn } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';

export const here = import.meta.dirname;
export const out = path.join(here, 'out');
/** Makes the hardware encoder of an unpacked extension take pictures and give none back, as on hosted Macs and with some graphics drivers. */
export function deaden(dir) {
  const code = path.join(dir, 'worker.js');
  fs.writeFileSync(path.join(dir, 'dead.js'), `const Real = VideoEncoder;
globalThis.VideoEncoder = class extends Real {
  static async isConfigSupported(c) { return c.hardwareAcceleration === 'prefer-hardware' ? { supported: true } : Real.isConfigSupported(c); }
  configure(c) { this.dead = c.hardwareAcceleration === 'prefer-hardware'; if (!this.dead) super.configure(c); }
  get state() { return this.dead ? 'configured' : super.state; }
  encode(f, o) { if (!this.dead) super.encode(f, o); }
  flush() { return this.dead ? new Promise(() => {}) : super.flush(); }
};`);
  if (!fs.readFileSync(code, 'utf8').startsWith("import './dead.js'")) fs.writeFileSync(code, "import './dead.js';\n" + fs.readFileSync(code, 'utf8'));
  return dir;
}
// EXT: an unpacked package, to test what users get. WEAK: like a hosted Mac, without a graphics card and with a hardware encoder that is dead.
const given = process.env.EXT || path.join(here, '../src');
export const SRC = process.env.WEAK ? weak() : given;
function weak() {
  process.env.SLOW = '1';
  process.env.FLAGS = '--disable-gpu --disable-accelerated-video-encode';
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'opr-weak-'));
  process.on('exit', () => fs.rmSync(dir, { recursive: true, force: true }));
  fs.cpSync(given, dir, { recursive: true });
  return deaden(dir);
}
export const sleep = ms => new Promise(r => setTimeout(r, ms));
/** Waits until something is so and returns it, however long this computer takes. A pause of a fixed length is right only on the computer it was tried on. */
export async function when(what, is, ms = 20000) {
  for (const end = Date.now() + ms; ; await sleep(50)) {
    const v = await is();
    if (v) return v;
    if (Date.now() > end) throw new Error('never happened within ' + ms / 1000 + ' s: ' + what);
  }
}
/** What a page looks like once OPR listens in it: for a press on the page's own button, or for a click into one of its outlined boxes. */
export const lending = page => when('OPR waits for the attach button', () => page.run("return !/native code/.test(HTMLInputElement.prototype.click)"));
export const asking = page => when('OPR outlines the text boxes', () => page.run('return document.getAnimations().filter(a => a.effect.getTiming().iterations === Infinity).length'));
const windows = process.platform === 'win32';
export const NOWHERE = windows ? 'NUL' : '/dev/null';
const EXE = process.env.BROWSER ?? { win32: 'C:/Program Files/Google/Chrome/Application/chrome.exe', darwin: '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome' }[process.platform] ?? 'google-chrome';
const end = p => { try { if (windows) execFileSync('taskkill', ['/PID', String(p.pid), '/T', '/F'], { stdio: 'ignore' }); else process.kill(-p.pid, 'SIGKILL'); } catch {} };
const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.mjs': 'text/javascript', '.mp4': 'video/mp4', '.png': 'image/png', '.ttf': 'font/ttf' };

/** Serves the test pages, or a whole folder; whatever is sent to /save/<name> lands in out/. */
export function serve(root) {
  fs.mkdirSync(out, { recursive: true });
  return new Promise(ready => {
    const server = http.createServer((q, a) => {
      const u = new URL(q.url, 'http://x');
      a.setHeader('access-control-allow-origin', '*');
      if (q.method === 'POST') { const w = fs.createWriteStream(path.join(out, path.basename(u.pathname))); q.pipe(w); w.on('finish', () => a.end('ok')); return; }
      const f = path.join(root ?? (u.pathname.startsWith('/out/') ? here : path.join(here, 'pages')), path.normalize(u.pathname));
      if (!f.startsWith(root ?? here) || !fs.existsSync(f) || fs.statSync(f).isDirectory()) { a.statusCode = 404; return a.end(); }
      a.setHeader('content-type', TYPES[path.extname(f)] ?? 'application/octet-stream');
      fs.createReadStream(f).pipe(a);
    });
    server.listen(0, '127.0.0.1', () => ready({ url: 'http://127.0.0.1:' + server.address().port, close: () => server.close() }));
  });
}

/** A copy of the extension that may see the test pages: a script cannot always press the toolbar button that allows it otherwise. */
export function allowed(hosts = ['http://127.0.0.1/*', 'http://localhost/*']) {
  const to = fs.mkdtempSync(path.join(os.tmpdir(), 'opr-ext-')), manifest = path.join(to, 'manifest.json');
  fs.cpSync(SRC, to, { recursive: true });
  fs.writeFileSync(manifest, JSON.stringify({ ...JSON.parse(fs.readFileSync(manifest)), host_permissions: hosts }));
  return { path: to, remove: () => fs.rmSync(to, { recursive: true, force: true }) };
}

export async function browser({ ext = SRC, profile = fs.mkdtempSync(path.join(os.tmpdir(), 'opr-test-')), args = [], pick = '--auto-select-tab-capture-source-by-title=opr-scene', headless = true, screen = '1920x1400' } = {}) {
  const p = spawn(EXE, [...(headless ? ['--headless=new', '--screen-info={' + screen + '}'] : []), '--user-data-dir=' + profile, '--remote-debugging-pipe', '--enable-unsafe-extension-debugging', '--no-first-run', '--no-default-browser-check',
    '--disable-sync', '--disable-audio-output', '--use-fake-device-for-media-stream', '--disable-background-networking', '--disable-component-update', '--disable-backgrounding-occluded-windows',
    '--disable-renderer-backgrounding', '--autoplay-policy=no-user-gesture-required', pick,
    // The separate capture process loses the fake camera in headless Chrome.
    '--disable-features=VideoCaptureServiceProcess,MediaFoundationD3D11VideoCapture', '--window-size=1920,1167', ...(process.env.FLAGS?.split(' ').filter(Boolean) ?? []), ...args, 'about:blank'], { detached: !windows, stdio: ['ignore', 'ignore', 'ignore', 'pipe', 'pipe'] });
  let id = 0, rest = Buffer.alloc(0);
  const waiting = new Map(), hear = new Set();
  // A test that hangs must not leave a browser behind, and says what it was waiting for.
  const alarm = setTimeout(() => {
    console.log('Error: the test hung and was stopped. Not answered by the browser: ' + ([...waiting.values()].map(([, , what, at]) => ((Date.now() - at) / 1000).toFixed(0) + ' s ' + what).join('; ') || 'nothing') + (p.exitCode === null ? '' : '; the browser ended with ' + p.exitCode));
    end(p);
    process.exit(1);
  }, 1000 * (process.env.LIMIT || 240));
  p.stdio[3].on('error', () => {});
  p.stdio[4].on('error', () => {});
  p.stdio[4].on('data', d => {
    rest = Buffer.concat([rest, d]);
    for (let i; (i = rest.indexOf(0)) >= 0; rest = rest.subarray(i + 1)) {
      const m = JSON.parse(rest.subarray(0, i)), w = waiting.get(m.id);
      if (!m.id) hear.forEach(f => f(m));
      if (!w) continue;
      waiting.delete(m.id);
      m.error ? w[1](new Error(JSON.stringify(m.error))) : w[0](m.result);
    }
  });
  const send = (method, params = {}, sessionId) => new Promise((yes, no) => { waiting.set(++id, [yes, no, method + ' ' + (params.expression ?? JSON.stringify(params)).slice(0, 300), Date.now()]); p.stdio[3].write(JSON.stringify({ id, method, params, sessionId }) + '\0'); });
  const targets = async () => (await send('Target.getTargets', { filter: [{}] })).targetInfos;
  const attach = async (targetId, sessionId) => {
    sessionId ??= (await send('Target.attachToTarget', { targetId, flatten: true })).sessionId;
    const run = async (expression, userGesture = true) => {
      const r = await send('Runtime.evaluate', { expression: '(async () => { ' + expression + ' })()', awaitPromise: true, returnByValue: true, userGesture }, sessionId);
      if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
      return r.result.value;
    };
    // A page can be found before it has a document, or while it still has the empty one that every page begins with. A worker has none.
    const { targetInfo: { type, url } } = await send('Target.getTargetInfo', { targetId });
    if (type === 'page' || type === 'background_page' || type === 'other') await when('a document in ' + url, () => run("return typeof document === 'undefined' || !!document.body && document.readyState !== 'loading' && (location.href !== 'about:blank' || " + (url === 'about:blank' || !url) + ')').catch(() => false), 40000);
    return { targetId, sessionId, run, send: (m, q) => send(m, q, sessionId), close: () => send('Target.closeTarget', { targetId }) };
  };
  const find = async (what, ms = 40000) => {
    for (const end = Date.now() + ms; ;) {
      const all = await targets(), t = all.find(what);
      if (t) return attach(t.targetId);
      if (Date.now() > end) throw new Error('no such target among ' + JSON.stringify(all.map(t => [t.type, t.url])));
      await sleep(50);
    }
  };
  const { id: extension } = await send('Extensions.loadUnpacked', { path: path.resolve(ext) });
  // The welcome page would open in the window of a test page and hide it.
  if (fs.existsSync(path.join(ext, 'welcome.html'))) await find(t => t.type === 'page' && t.url.endsWith('/welcome.html'), 5000).then(t => t.close(), () => {});
  // The fake camera and microphone, without the prompt.
  for (const name of ['camera', 'microphone']) await send('Browser.setPermission', { origin: 'chrome-extension://' + extension, permission: { name }, setting: 'granted' });
  /** A scene is opened 56 px higher than it is recorded: that much goes to Chrome's sharing bar. */
  const open = async (url, w = 1920, h = 1136) => {
    const { targetId } = await send('Target.createTarget', { url, newWindow: true }), { windowId } = await send('Browser.getWindowForTarget', { targetId });
    await send('Browser.setWindowBounds', { windowId, bounds: { width: w, height: h } });
    const t = await attach(targetId);
    // The window has to grow by its frame, and the page learns of it late.
    for (let i = 0, W = w, H = h; i < 20; i++) {
      await sleep(150);
      const [iw, ih] = await t.run('return [innerWidth, innerHeight]');
      if (iw === w && ih === h) break;
      if (i % 4 === 0) await send('Browser.setWindowBounds', { windowId, bounds: { width: W += w - iw, height: H += h - ih } });
    }
    return { ...t, windowId };
  };
  const cpu = async () => (await send('SystemInfo.getProcessInfo')).processInfo.reduce((n, p) => n + p.cpuTime, 0);
  return {
    // The worker of a page: only its page can be asked for it.
    worker: page => new Promise(r => {
      const f = m => { if (m.method === 'Target.attachedToTarget' && m.sessionId === page.sessionId && m.params.targetInfo.url.endsWith('/worker.js')) { hear.delete(f); r(attach(m.params.targetInfo.targetId, m.params.sessionId)); } };
      hear.add(f);
      page.send('Target.setAutoAttach', { autoAttach: true, waitForDebuggerOnStart: false, flatten: true });
    }),
    /** What went wrong in a page before, as the browser remembers it. */
    errors: async page => {
      const said = [], f = m => { if (m.sessionId === page.sessionId && /exceptionThrown|consoleAPICalled/.test(m.method)) said.push(m.params.exceptionDetails ? m.params.exceptionDetails.exception?.description ?? m.params.exceptionDetails.text : m.params.type + ' ' + m.params.args.map(a => a.value ?? a.description).join(' ')); };
      hear.add(f);
      await page.send('Runtime.enable');
      await sleep(500);
      hear.delete(f);
      return said;
    },
    pid: p.pid, profile, extension, send, targets, attach, find, open, cpu,
    url: name => 'chrome-extension://' + extension + '/' + name,
    kill: async () => { clearTimeout(alarm); end(p); await sleep(1500); },
    close: async ({ keep } = {}) => {
      clearTimeout(alarm);
      const gone = new Promise(r => p.on('exit', r));
      await Promise.race([send('Browser.close').catch(() => {}), sleep(3000)]);
      await Promise.race([gone, sleep(5000)]);
      if (!keep) try { fs.rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 300 }); } catch {}
    },
  };
}

export const ffprobe = (file, ...args) => JSON.parse(execFileSync('ffprobe', ['-v', 'error', '-of', 'json', ...args, file], { maxBuffer: 1 << 28 }));
