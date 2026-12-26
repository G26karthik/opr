// The panel as people use it, in Chrome's real side panel, with pictures of every screen in out/: node test/panel.mjs
import { browser, here, out, serve, sleep } from './chrome.mjs';
import { share } from './share.mjs';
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
  try {
  await until('Record');
  await shot('first');
  const key = k => p.run(`document.querySelector('[data-key="${k}"]').click()`);
  await key('camera');
  await sleep(1500);
  await key('mic');
  await sleep(1200);
  check('the microphone is heard before the recording', parseFloat(await p.run("return document.querySelector('[data-key=mic] .level').style.height")) > 0 || parseFloat(await p.run("await new Promise(r => setTimeout(r, 900)); return document.querySelector('[data-key=mic] .level').style.height")) > 0);
  await shot('home');
  await p.run("document.querySelector('.look summary').click()");
  await key('Shapewide');
  await p.run("for (const [i, v] of [[1, 1.6], [2, -0.4]]) { const r = document.querySelectorAll('.look input[type=range]')[i]; r.value = v; r.dispatchEvent(new Event('input')); }");
  await sleep(400);
  await shot('look');
  await p.run("document.querySelector('.look summary').click()");
  await p.run("document.querySelector('.record').click()");
  await until('Cancel');
  await sleep(700);
  await shot('countdown');
  await until('Stop');
  await sleep(3200);
  await shot('recording');
  check('the panel shows what is being recorded', await p.run("const i = document.querySelector('.stage img'); return i.naturalWidth === 480 && !i.hidden"));
  await key('Camerafull');
  await sleep(1500);
  await shot('full');
  await key('Camerabubble');
  await sleep(1800);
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
  const small = Math.round(all[0].size * (process.env.SLOW && process.platform !== 'darwin' ? 0.45 : 0.27)); // software cannot go as low as a graphics card
  await p.run(`(await import('./panel.js')).options.target = ${small};`);
  await press('Put into');
  await until('no longer be readable', 20000);
  await sleep(300);
  await shot('refused');
  const before = await page.run('return got.length');
  await p.run("[...document.querySelectorAll('button')].find(b => /^Send \\d+ parts/.test(b.innerText)).click()");
  await until('parts given to', 60000);
  // The page notes a file only once it has played it.
  const count = Number((await words()).match(/(\d+) parts given to/)?.[1]);
  for (let i = 0; i < 200 && (await page.run('return got.length')) < before + count; i++) await sleep(50);
  const parts = (await page.run('return got')).slice(before);
  check('sent in parts, each within the size', parts.length > 1 && parts.length === count && parts.every((g, i) => g.size <= small && g.name.includes(`(${i + 1} of ${parts.length})`)), parts.map(g => [g.name, g.size, g.plays]));
  await p.run("(await import('./panel.js')).options.target = 'auto';");
  check('the parts are asked for once', !(await words()).includes('Click into'));
  // A page that only takes files through its own button.
  await page.send('Page.navigate', { url: s.url + '/places.html?button' });
  await sleep(900);
  await press('Put into');
  await until('attach or upload button', 20000);
  await sleep(300);
  await shot('button');
  await sleep(200);
  const [bx, by] = await page.run("const r = document.getElementById('b').getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]");
  for (const type of ['mousePressed', 'mouseReleased']) await page.send('Input.dispatchMouseEvent', { type, x: bx, y: by, button: 'left', clickCount: 1 });
  await until('given to');
  check('handed over through the button of the page', (await page.run('return got'))[0]?.[0] === 'button', await page.run('return got'));
  // Two drafts and no cursor: OPR asks, and the clicked one gets it.
  await page.send('Page.navigate', { url: s.url + '/places.html?two' });
  await sleep(900);
  await press('Put into');
  await until('Click into the text box');
  await sleep(300);
  await shot('ask');
  const [ax, ay] = await page.run("const r = document.getElementById('a').getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]");
  for (const type of ['mousePressed', 'mouseReleased']) await page.send('Input.dispatchMouseEvent', { type, x: ax, y: ay, button: 'left', clickCount: 1 });
  for (let i = 0; i < 60 && !(await page.run('return got.length')); i++) await sleep(50);
  check('of two drafts the clicked one gets it', (await page.run('return got')).map(g => g[0]).join() === 'a');
  await page.send('Page.navigate', { url: s.url + '/places.html?button' });
  await sleep(900);
  // Left without an answer: the page's button is its own again.
  await press('Put into');
  await until('attach or upload button', 20000);
  await press('All recordings');
  await sleep(400);
  await page.send('Page.setInterceptFileChooserDialog', { enabled: true });
  await page.run("document.getElementById('b').click()");
  await sleep(400);
  check('nothing is handed over after leaving', (await page.run('return got')).length === 0);
  await p.run("document.querySelector('.take').click()");
  await sleep(400);
  // Google Drive, played by a stand-in that loses a connection and takes only half of a part.
  const drive = await p.run(`const { toDrive } = await import('./lib/drive.js'), log = [], size = 9000000, got = new Uint8Array(size), real = globalThis.fetch; let have = 0, calls = 0;
    chrome.identity = { getAuthToken: async () => ({ token: log.includes('forgotten') ? 'T' : 'old' }), removeCachedAuthToken: async ({ token }) => { if (token === 'old') log.push('forgotten'); } };
    globalThis.fetch = async (url, o) => { url = String(url); if (o.headers.authorization && o.headers.authorization !== 'Bearer T') return new Response('', { status: 401 });
      if (url.includes('uploadType')) return new Response('{}', { headers: { location: 'https://up/1' } });
      if (url.includes('/permissions')) { log.push(o.body); return new Response('{}'); }
      const range = o.headers['content-range']; calls++; if (calls === 2) throw new TypeError('network');
      if (!range.includes('*')) { const [, a, z] = range.match(/(\\d+)-(\\d+)/).map(Number), part = new Uint8Array(await o.body.arrayBuffer()), take = calls === 4 ? Math.floor(part.length / 2 / 262144) * 262144 : part.length; if (a !== have || part.length !== z - a + 1) throw new Error('wrong place'); got.set(part.subarray(0, take), a); have += take; }
      return have === size ? new Response(JSON.stringify({ id: 'F', webViewLink: 'https://drive/F' })) : new Response('', { status: 308, headers: { range: 'bytes=0-' + (have - 1) } }); };
    try { const data = new Uint8Array(size).map((_, i) => i * 31); const link = await toDrive(new File([data], 'a.mp4')); return { link, same: got.every((x, i) => x === data[i]), calls, log }; } finally { globalThis.fetch = real; }`);
  check('Google Drive: a link after a lost connection', drive.link === 'https://drive/F' && drive.same && drive.log.join().includes('anyone'), drive);
  await press('All recordings');
  await until('on this computer');
  await shot('list');
  await press('Back');
  await press('Settings');
  await until('Countdown');
  await shot('settings');
  // Connecting a server of one's own lets nothing leave the computer.
  const server = await share();
  await p.run(`const [a, w] = ['url', 'password'].map(t => document.querySelector('input[type=' + t + ']')); a.value = '${server.url.replace('127.0.0.1', 'localhost')}'; w.value = 'test';`);
  await press('Connect');
  await until('Nothing is uploaded until you ask');
  await press('Back');
  const live = await p.run("return [(await chrome.storage.local.get('options')).options.uploadLive, [...document.querySelectorAll('label.field')].find(l => l.innerText.includes('while recording'))?.querySelector('input').checked]");
  check('a connected server gets nothing by itself', live.join() === 'false,false' && server.store.size === 0, live);
  server.close();
  await p.run("(await import('./panel.js')).keep({ server: null }); (await import('./panel.js')).show('home');");
  check('where recordings went is still known', JSON.stringify(await p.run("return (await (await import('./lib/library.js')).listTakes())[0].sent")) === '["127.0.0.1"]');
  // The welcome page, on which the first recording lands.
  const { targetId } = await b.send('Target.createTarget', { url: b.url('welcome.html') }), welcome = await b.attach(targetId);
  await sleep(1200);
  await p.run("document.querySelector('.take').click()");
  await until('practice page');
  await press('Put into');
  await sleep(1500);
  check('the practice page plays it', await welcome.run("const v = document.querySelector('#box video'); return v?.readyState >= 1 && v.videoWidth === 1920"));
  fs.writeFileSync(path.join(out, 'welcome.png'), Buffer.from((await welcome.send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
  // Choosing the camera before Chrome has allowed it: nothing changes until it has.
  await b.send('Browser.setPermission', { origin: 'chrome-extension://' + b.extension, permission: { name: 'camera' }, setting: 'prompt' });
  await press('New recording');
  await key('What to recordcamera');
  const question = await b.find(t => t.url.includes('permit.html?want=camera'));
  await sleep(500);
  const source = () => p.run("return [...document.querySelectorAll('[aria-label=\\'What to record\\'] [aria-checked=true]')].map(b => b.innerText).join()");
  const asked = await source();
  await b.send('Browser.setPermission', { origin: 'chrome-extension://' + b.extension, permission: { name: 'camera' }, setting: 'granted' });
  await p.run("const c = new BroadcastChannel('opr'); c.postMessage({ to: 'panel', type: 'permitted', want: 'camera' }); await new Promise(r => setTimeout(r, 600));");
  check('the camera is chosen once it is allowed', asked === 'Tab' && (await source()) === 'Camera', [asked, await source()]);
  await question.close().catch(() => {});
  // Only the camera.
  await sleep(900);
  await shot('camera-only');
  await p.run("document.querySelector('.record').click()");
  await until('Stop');
  await sleep(2500);
  await press('Stop');
  const only = await until('1280 x 720');
  check('a recording of the camera alone', /0:0[23], /.test(only), only.slice(0, 60));
  await sleep(700);
  await shot('camera-result');
  check('no errors in the panel', !(await p.run('return problems')).length, await p.run('return problems'));
  } catch (e) { console.log('problems', await p.run('return problems')); throw e; }
} catch (e) { failed++; console.log('FAIL ' + e.stack); } finally { await b.close(); s.close(); fs.rmSync(ext, { recursive: true, force: true }); process.exit(failed ? 1 : 0); }
