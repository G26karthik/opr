// The panel as people use it, in Chrome's real side panel, with pictures of every screen in out/: node test/panel.mjs
import { browser, here, out, serve, sleep } from './chrome.mjs';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

// The same extension, allowed to see the test pages: a script cannot press the toolbar button that allows it otherwise.
const ext = fs.mkdtempSync(path.join(os.tmpdir(), 'opr-ext-'));
fs.cpSync(path.join(here, '../src'), ext, { recursive: true });
const manifest = JSON.parse(fs.readFileSync(path.join(ext, 'manifest.json')));
fs.writeFileSync(path.join(ext, 'manifest.json'), JSON.stringify({ ...manifest, host_permissions: ['http://127.0.0.1/*', 'http://localhost/*'] }));
const s = await serve(), b = await browser({ ext, args: process.env.DARK ? ['--force-dark-mode'] : [] });
let failed = 0;
const check = (what, ok, seen) => { if (!ok) failed++; console.log((ok ? 'ok   ' : 'FAIL ') + what + (seen === undefined ? '' : ': ' + JSON.stringify(seen))); };
try {
  await b.open(s.url + '/scene.html?s=app');
  const page = await b.open(s.url + '/composers.html', 1500, 1000);
  await sleep(1500);
  await page.run("document.getElementById('drop').focus()");
  // The side panel opens from a click; here from a script that carries one.
  const helper = await b.open(b.url('panel.html'), 400, 300);
  await page.send('Page.bringToFront');
  const win = await helper.run("const [t] = await chrome.tabs.query({ url: 'http://127.0.0.1/*', title: 'Composers' }); await chrome.sidePanel.open({ windowId: t.windowId }); return t.windowId;");
  const p = await b.find(t => t.url.endsWith('panel.html?side'));
  await helper.close();
  await p.run('globalThis.problems = []; addEventListener("error", e => problems.push(e.message)); addEventListener("unhandledrejection", e => problems.push(String(e.reason?.stack ?? e.reason)));');
  await sleep(1200);
  const shot = async name => { const { data } = await p.send('Page.captureScreenshot', { format: 'png' }); fs.writeFileSync(path.join(out, 'panel-' + (process.env.DARK ? 'dark-' : '') + name + '.png'), Buffer.from(data, 'base64')); };
  const words = () => p.run('return document.body.innerText.replace(/\\s+/g, " ")'), press = text => p.run(`const b = [...document.querySelectorAll('button')].find(b => (b.innerText + ' ' + (b.getAttribute('aria-label') ?? '')).includes(${JSON.stringify(text)})); if (!b) throw new Error('no button ' + ${JSON.stringify(text)} + ' in ' + document.body.innerText); b.focus(); b.click();`);
  const until = async (text, ms = 15000) => { for (const end = Date.now() + ms; ;) { const w = await words(); if (w.includes(text)) return w; if (Date.now() > end) throw new Error('no "' + text + '" in: ' + w + ' ' + JSON.stringify(await p.run('return problems'))); await sleep(50); } };
  console.log('window', win, await p.run('return [innerWidth, innerHeight]'));
  await until('Record');
  await press('Camera');
  await sleep(1500);
  await press('Mic');
  await sleep(800);
  await shot('home');
  await p.run("document.querySelector('.record').click()");
  await until('Cancel');
  await sleep(700);
  await shot('countdown');
  await until('Stop');
  await sleep(6500);
  await shot('recording');
  await press('Stop');
  const w = await until('Put into');
  check('the result shows', w.includes('127.0.0.1'), w);
  await sleep(900);
  await shot('result');
  for (const where of ['drop', 'rich', 'subject']) {
    await page.run(`document.getElementById('${where}').focus()`);
    const n = await page.run('return got.length');
    await press('Put into');
    for (let i = 0; i < 100 && (await page.run('return got.length')) === n; i++) await sleep(50);
    const g = await page.run('return got.at(-1)');
    check('handed over by ' + where, g && g.plays.startsWith('1920 x 1080') && g.type === 'video/mp4', g);
  }
  // Cut the start with the keyboard: one second, then send.
  await p.run("const g = document.querySelector('.grip'); for (let i = 0; i < 2; i++) g.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', shiftKey: true, bubbles: true }));");
  await sleep(400);
  await shot('cut');
  const n = await page.run('return got.length');
  await press('Put into');
  for (let i = 0; i < 200 && (await page.run('return got.length')) === n; i++) await sleep(50);
  const all = await page.run('return got');
  check('the cut is sent without its start', Math.abs(parseFloat(all.at(-1).plays.split(', ')[1]) - (parseFloat(all[0].plays.split(', ')[1]) - 2)) < 0.05, all.at(-1));
  // A size that would blur text: OPR says so, and offers parts.
  await p.run("(await import('./panel.js')).options.target = 110000;");
  await press('Put into');
  await until('no longer be readable', 20000);
  await sleep(300);
  await shot('refused');
  const before = await page.run('return got.length');
  await p.run("[...document.querySelectorAll('button')].find(b => /^Send \\d+ parts/.test(b.innerText)).click()");
  await until('parts given to', 60000);
  const parts = (await page.run('return got')).slice(before);
  check('sent in parts, each within the size', parts.length > 1 && parts.every((g, i) => g.size <= 110000 && g.name.includes(`(${i + 1} of ${parts.length})`)), parts.map(g => [g.name, g.size, g.plays]));
  await p.run("(await import('./panel.js')).options.target = 'auto';");
  // Google Drive, played by a stand-in that loses a connection and takes only half of a part.
  const drive = await p.run(`const { toDrive } = await import('./lib/drive.js'), log = [], size = 9000000, got = new Uint8Array(size), real = globalThis.fetch; let have = 0, calls = 0;
    chrome.identity = { getRedirectURL: () => 'https://x.chromiumapp.org/', launchWebAuthFlow: async ({ url, interactive }) => { log.push(interactive ? 'asked' : 'silent'); if (!interactive) throw new Error('needs a person'); const u = new URL(url); return 'https://x.chromiumapp.org/#access_token=T&expires_in=3600&state=' + u.searchParams.get('state'); } };
    globalThis.fetch = async (url, o) => { url = String(url); if (o.headers.authorization && o.headers.authorization !== 'Bearer T') return new Response('', { status: 401 });
      if (url.includes('uploadType')) return new Response('{}', { headers: { location: 'https://up/1' } });
      if (url.includes('/permissions')) { log.push(o.body); return new Response('{}'); }
      const range = o.headers['content-range']; calls++; if (calls === 2) throw new TypeError('network');
      if (!range.includes('*')) { const [, a, z] = range.match(/(\\d+)-(\\d+)/).map(Number), part = new Uint8Array(await o.body.arrayBuffer()), take = calls === 4 ? Math.floor(part.length / 2 / 262144) * 262144 : part.length; if (a !== have || part.length !== z - a + 1) throw new Error('wrong place'); got.set(part.subarray(0, take), a); have += take; }
      return have === size ? new Response(JSON.stringify({ id: 'F', webViewLink: 'https://drive/F' })) : new Response('', { status: 308, headers: { range: 'bytes=0-' + (have - 1) } }); };
    try { const data = new Uint8Array(size).map((_, i) => i * 31); const link = await toDrive(new File([data], 'a.mp4'), () => {}, 'client'); return { link, same: got.every((x, i) => x === data[i]), calls, log }; } finally { globalThis.fetch = real; }`);
  check('Google Drive: a link after a lost connection', drive.link === 'https://drive/F' && drive.same && drive.log.join().includes('anyone'), drive);
  await press('All recordings');
  await until('on this computer');
  await shot('list');
  await press('Back');
  await press('Settings');
  await until('Countdown');
  await shot('settings');
  check('no errors in the panel', !(await p.run('return problems')).length, await p.run('return problems'));
} catch (e) { failed++; console.log('FAIL ' + e.stack); } finally { await b.close(); s.close(); fs.rmSync(ext, { recursive: true, force: true }); process.exit(failed ? 1 : 0); }
