// The panel as people use it, in Chrome's real side panel, with pictures of every screen in out/: node test/panel.mjs
import { allowed, asking, browser, lending, out, serve, sleep, when } from './chrome.mjs';
import { share } from './share.mjs';
import fs from 'node:fs';
import path from 'node:path';

const ext = allowed();
const s = await serve(), b = await browser({ ext: ext.path, args: process.env.DARK ? ['--force-dark-mode'] : [] });
let failed = 0;
const check = (what, ok, seen) => { if (!ok) failed++; console.log((ok ? 'ok   ' : 'FAIL ') + what + (seen === undefined ? '' : ': ' + JSON.stringify(seen))); };
try {
  await b.open(s.url + '/scene.html?s=app');
  const page = await b.open(s.url + '/composers.html', 1500, 1000);
  await when('the page is there', () => page.run("return !!document.getElementById('drop') && !!globalThis.got"));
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
  const words = () => p.run('return document.body.innerText.replace(/\\s+/g, " ")');
  // The page may have the file while the panel still finishes: its buttons are grey until then, and a click on a grey one does nothing.
  const press = async text => {
    let waited = 0;
    await when('a button "' + text + '" that can be pressed', async () => {
      const did = await p.run(`const b = [...document.querySelectorAll('button')].find(b => (b.innerText + ' ' + (b.getAttribute('aria-label') ?? '')).includes(${JSON.stringify(text)})); if (!b) throw new Error('no button ' + ${JSON.stringify(text)} + ' in ' + document.body.innerText); if (b.disabled) return false; b.focus(); b.click(); return true;`);
      if (!did) waited++;
      return did;
    });
    if (waited) console.log('     "' + text + '" was grey at first');
  };
  const until = async (text, ms = 60000) => { for (const end = Date.now() + ms; ;) { const w = await words(); if (w.includes(text)) return w; if (Date.now() > end) throw new Error('no "' + text + '" in: ' + w + ' ' + JSON.stringify(await p.run('return problems'))); await sleep(50); } };
  console.log('window', win, await p.run('return [innerWidth, innerHeight]'));
  const gets = n => when('the page has ' + n + ' files', async () => (await page.run('return got.length')) >= n);
  /** Another page in the same tab; done when it is ready and the panel has noticed. */
  const visit = async query => {
    await page.run('globalThis.old = true');
    await page.send('Page.navigate', { url: s.url + '/places.html?' + query });
    await when('the page is there', () => page.run('return !globalThis.old && globalThis.ready').catch(() => false));
    await when('the panel has noticed', () => p.run("return (await import('./panel.js')).here()?.title === 'Places'"));
  };
  try {
  await until('Record');
  await shot('first');
  const key = k => p.run(`document.querySelector('[data-key="${k}"]').click()`);
  // One stop for the Tab key per row of choices; the arrow keys go along it.
  const arrow = k => p.run(`const a = document.querySelector('[aria-label="What to record"] [aria-checked=true]'); a.focus(); a.dispatchEvent(new KeyboardEvent('keydown', { key: '${k}', bubbles: true })); await new Promise(r => setTimeout(r, 300)); return [...document.querySelectorAll('[aria-label="What to record"] button')].map(b => b.innerText + ':' + b.tabIndex + ':' + b.getAttribute('aria-checked')).join()`);
  const right = await arrow('ArrowRight'), back = await arrow('ArrowLeft');
  check('the arrow keys move along the choices', right === 'Tab:-1:false,Window:0:true,Screen:-1:false,Camera:-1:false' && back.startsWith('Tab:0:true'), [right, back]);
  await key('camera');
  await when('the camera is seen', () => p.run("return document.querySelector('.bubble video')?.videoWidth"));
  await key('mic');
  // Chrome's microphone beeps for a moment once a second: whoever looks only twice can miss it.
  check('the microphone is heard before the recording', await when('a level', () => p.run("return parseFloat(document.querySelector('[data-key=mic] .level').style.height) > 0")));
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
  await press('Start over');
  await press('Really start over?');
  await until('Cancel', 10000);
  await until('Stop');
  check('the panel shows what is being recorded', await when('a picture of it', () => p.run("const i = document.querySelector('.stage img'); return i?.naturalWidth === 480 && !i.hidden")));
  await when('three seconds', () => p.run("return document.querySelector('.clock').textContent >= '0:03'"));
  await shot('recording');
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
  // On a small laptop the panel is low and narrow: the button that sends is in sight all the same.
  await p.send('Emulation.setDeviceMetricsOverride', { width: 320, height: 560, deviceScaleFactor: 1, mobile: false });
  await sleep(300);
  const low = await p.run("const r = document.querySelector('.pill.main').getBoundingClientRect(); return [r.top, r.bottom, innerHeight, document.documentElement.scrollHeight]");
  check('the button that sends is in sight', low[0] >= 0 && low[1] <= low[2] && low[3] > low[2], low);
  await shot('result-low');
  await p.send('Emulation.clearDeviceMetricsOverride');
  for (const where of ['drop', 'rich', 'subject']) {
    await page.run(`document.getElementById('${where}').focus()`);
    const n = await page.run('return got.length');
    await press('Put into');
    await gets(n + 1);
    const g = await page.run('return got.at(-1)');
    check('handed over by ' + where, g && g.plays.startsWith('1920 x 1080') && g.type === 'video/mp4', g);
  }
  check('it stays said who has it', await when('the words', async () => /has taken [\d.]+ .B/.test(await words()) && (await words()).includes('again')), await words());
  // Cut the start with the keyboard: one second, then send.
  await p.run("const g = document.querySelector('.grip'); for (let i = 0; i < 2; i++) g.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', shiftKey: true, bubbles: true }));");
  await sleep(400);
  await shot('cut');
  const n = await page.run('return got.length');
  await press('Put into');
  await gets(n + 1);
  const all = await page.run('return got');
  check('the cut is sent without its start', Math.abs(parseFloat(all.at(-1).plays.split(', ')[1]) - (parseFloat(all[0].plays.split(', ')[1]) - 2)) < 0.05, all.at(-1));
  // A part in the middle, taken out with the keyboard.
  const secs = g => parseFloat(g.plays.split(', ')[1]), before1 = secs(await page.run('return got.at(-1)'));
  await press('Cut out a part');
  await p.run("document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowLeft', bubbles: true }))");
  await sleep(400);
  await shot('cut-middle');
  // Playing goes over what is cut out.
  const over = await p.run("const v = document.querySelector('video.film'), [a, b] = [...document.querySelectorAll('.grip.inner')].map(g => +g.getAttribute('aria-valuenow')); v.currentTime = a - 0.3; await v.play(); const seen = []; for (let i = 0; i < 30; i++) { await new Promise(r => setTimeout(r, 30)); seen.push(v.currentTime); } v.pause(); return { a, b, inside: seen.filter(t => t > a + 0.15 && t < b - 0.15).length, behind: seen.some(t => t >= b - 0.1) };");
  check('playing goes over the cut part', over.behind && over.inside <= 1, over);
  const m = await page.run('return got.length');
  await press('Put into');
  await gets(m + 1);
  const short = await page.run('return got.at(-1)');
  check('a cut part is not sent', secs(short) < before1 - 0.2 && secs(short) > before1 / 2, [before1, short]);
  await press('Undo the cut part');
  await press('Cut out pauses');
  await until('No pauses found');
  check('and can be taken back', await p.run("return !document.querySelector('.grip.inner') && !document.querySelector('.gone')"));
  // A size that would blur text: OPR says so, and offers parts.
  const small = Math.round(all[0].size * (process.env.SLOW && process.platform !== 'darwin' ? 0.45 : 0.27)); // software cannot go as low as a graphics card
  await p.run(`(await import('./panel.js')).options.target = ${small};`);
  await press('Put into');
  console.log('     at ' + small + ' bytes: ' + ((await until('no longer be readable').catch(async e => { throw new Error('the copy was not refused; ' + JSON.stringify(await p.run("const b = document.querySelector('progress'); return { making: !b.hidden, share: b.value, grey: document.querySelector('.pill.main').disabled }")) + ', the page has ' + (await page.run('return got.length')) + ' files, before ' + (n + 1) + '. ' + e.message); })).match(/About [\d:]+ fit/)?.[0]));
  await sleep(300);
  await shot('refused');
  const before = await page.run('return got.length');
  await p.run("[...document.querySelectorAll('button')].find(b => /^Send \\d+ parts/.test(b.innerText)).click()");
  await until('parts given to');
  // The page notes a file only once it has played it.
  const count = Number((await words()).match(/(\d+) parts given to/)?.[1]);
  await gets(before + count);
  const parts = (await page.run('return got')).slice(before);
  check('sent in parts, each within the size', parts.length > 1 && parts.length === count && parts.every((g, i) => g.size <= small && g.name.includes(`(${i + 1} of ${parts.length})`)), parts.map(g => [g.name, g.size, g.plays]));
  await p.run("(await import('./panel.js')).options.target = 'auto';");
  check('the parts are asked for once', !(await words()).includes('Click into'));
  // Too large for the place: the copy is made before anybody asks for it.
  const most = Math.round(all[0].size * 0.9), had = await page.run('return got.length');
  await p.run(`const m = await import('./panel.js'); m.options.target = ${most}; m.show('result', (await (await import('./lib/library.js')).listTakes())[0]);`);
  await until('is ready');
  await shot('ready');
  await press('Put into');
  await gets(had + 1);
  const fitted = await page.run('return got.at(-1)');
  check('a copy that fits is made ahead, and is the one that is sent', fitted.size <= most && fitted.size < all[0].size, [most, fitted]);
  await p.run("(await import('./panel.js')).options.target = 'auto';");
  // A page that only takes files through its own button.
  await visit('button');
  await press('Put into');
  await until('attach or upload button');
  await lending(page);
  await shot('button');
  const [bx, by] = await page.run("const r = document.getElementById('b').getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]");
  for (const type of ['mousePressed', 'mouseReleased']) await page.send('Input.dispatchMouseEvent', { type, x: bx, y: by, button: 'left', clickCount: 1 });
  await until('given to');
  check('handed over through the button of the page', (await page.run('return got'))[0]?.[0] === 'button', await page.run('return got'));
  // Two drafts and no cursor: OPR asks, and the clicked one gets it.
  await visit('two');
  await press('Put into');
  await until('Click into the text box');
  await asking(page);
  await shot('ask');
  const [ax, ay] = await page.run("const r = document.getElementById('a').getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]");
  for (const type of ['mousePressed', 'mouseReleased']) await page.send('Input.dispatchMouseEvent', { type, x: ax, y: ay, button: 'left', clickCount: 1 });
  await gets(1);
  check('of two drafts the clicked one gets it', (await page.run('return got')).map(g => g[0]).join() === 'a');
  await visit('button');
  // Left without an answer: the page's button is its own again.
  await press('Put into');
  await until('attach or upload button');
  await lending(page);
  await press('All recordings');
  await when('the page is its own again', () => page.run("return /native code/.test(HTMLInputElement.prototype.click)"));
  await page.send('Page.setInterceptFileChooserDialog', { enabled: true });
  await page.run("document.getElementById('b').click()");
  await sleep(400);
  check('nothing is handed over after leaving', (await page.run('return got')).length === 0);
  await p.run("document.querySelector('.take').click()");
  await until('New recording');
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
  await when('the panel is beside the welcome page', () => p.run("return (await import('./panel.js')).here()?.own"));
  await p.run("document.querySelector('.take').click()");
  await until('practice page');
  await press('Put into');
  check('the practice page plays it', await when('the video in the box', () => welcome.run("const v = document.querySelector('#box video'); return v?.readyState >= 1 && v.videoWidth === 1920")));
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
  await p.run("const c = new BroadcastChannel('opr'); c.postMessage({ to: 'panel', type: 'permitted', want: 'camera' });");
  check('the camera is chosen once it is allowed', asked === 'Tab' && await when('the camera is chosen', async () => (await source()) === 'Camera'), asked);
  await question.close().catch(() => {});
  // Only the camera.
  await sleep(900);
  await shot('camera-only');
  await p.run("document.querySelector('.record').click()");
  await until('Stop');
  await when('two seconds', () => p.run("return document.querySelector('.clock').textContent >= '0:02'"));
  await press('Stop');
  const only = await until('1280 x 720');
  check('a recording of the camera alone', /0:0[2-5], /.test(only), only.slice(0, 60));
  await sleep(700);
  await shot('camera-result');
  // The browser owes the panel an answer and never gives it: the panel loads itself again.
  const stuck = await b.open('about:blank', 420, 900);
  await stuck.send('Page.enable');
  await stuck.send('Page.addScriptToEvaluateOnNewDocument', { source: "if (location.protocol === 'chrome-extension:' && !sessionStorage.stuck) { sessionStorage.stuck = 1; chrome.storage.local.get = () => new Promise(() => {}); }" });
  await stuck.send('Page.navigate', { url: b.url('panel.html') });
  check('a panel that stays empty loads itself again', await when('the panel draws itself', () => stuck.run("return sessionStorage.tries === '1' && document.getElementById('app').childElementCount > 0").catch(() => false)));
  await stuck.close();
  check('no errors in the panel', !(await p.run('return problems')).length, await p.run('return problems'));
  } catch (e) { console.log('problems', await p.run('return problems')); throw e; }
} catch (e) { failed++; console.log('FAIL ' + e.stack); } finally { await b.close(); s.close(); ext.remove(); process.exit(failed ? 1 : 0); }
