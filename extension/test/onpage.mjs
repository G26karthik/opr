// Rings, lines and blur on the recorded page, judged in the page and in the recording: node test/onpage.mjs
import { execFileSync } from 'node:child_process';
import { allowed, browser, serve, sleep, when } from './chrome.mjs';
import { panel } from './record.mjs';

const ext = allowed(), s = await serve(), b = await browser({ ext: ext.path });
let failed = 0;
const check = (what, ok, seen) => { if (!ok) failed++; console.log((ok ? 'ok   ' : 'FAIL ') + what + (seen === undefined ? '' : ': ' + JSON.stringify(seen))); };
try {
  const page = await b.open(s.url + '/scene.html?s=app&still=1&tone=0');
  await sleep(2000);
  const p = await panel(b);
  await page.send('Page.bringToFront');
  // A secret on the page, and a link that a click for OPR must not follow.
  await page.run("document.body.insertAdjacentHTML('beforeend', '<a id=secret href=\"#gone\" style=\"position:fixed;left:100px;top:100px;font:40px sans-serif;background:#fff;color:#000\">key 4f9a-77c1</a>')");
  const tab = await p.page.run("const [t] = await chrome.tabs.query({ title: 'opr-scene' }); await chrome.storage.session.set({ home: t.id }); return t.id;");
  const on = (mode, more) => p.page.run('await chrome.runtime.sendMessage(' + JSON.stringify({ to: 'background', type: 'onpage', mode, ...more }) + ')');
  const mouse = (type, x, y) => page.send('Input.dispatchMouseEvent', { type, x, y, button: 'left', buttons: type === 'mouseReleased' ? 0 : 1, clickCount: 1 });
  const click = async (x, y) => { await mouse('mousePressed', x, y); await mouse('mouseReleased', x, y); };
  const seen = () => page.run("const c = document.getElementById('__opr'); return { filter: document.getElementById('secret').style.filter, hash: location.hash, pointer: c && getComputedStyle(c).pointerEvents, popover: c?.matches(':popover-open') }");

  await on('blur', { tab });
  await click(150, 120);
  const blurred = await seen();
  check('a click blurs what lies there, and the page does not get it', /blur/.test(blurred.filter) && !blurred.hash, blurred);
  await click(150, 120);
  check('a second click shows it again', (await seen()).filter === '');
  await click(150, 120);
  await page.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
  await when('the page is its own again', async () => (await seen()).pointer === 'none');
  check('Esc ends it and the blur stays', /blur/.test((await seen()).filter));

  await p.say('start', { countdown: 0, source: 'browser' });
  const { info } = await p.until('recording');
  const [w, h] = await page.run('return [innerWidth, innerHeight]');
  // A ring where the user clicks, and the page still gets that click.
  await when('rings are on', () => page.run("return !!document.getElementById('__opr')"));
  await click(150, 120);
  await sleep(100);
  const ring = await page.run("const c = document.getElementById('__opr'), k = devicePixelRatio, d = c.getContext('2d').getImageData(110 * k, 80 * k, 80 * k, 80 * k).data; let n = 0; for (let i = 3; i < d.length; i += 4) if (d[i]) n++; return n");
  check('a click rings, and reaches the page', ring > 100 && (await seen()).hash === '#gone', { ring, hash: (await seen()).hash });
  // The panel's own button, and the keyboard, which arrives on Stop.
  const ui = () => p.page.run("const b = document.querySelector('[data-key=page-draw]'); return { focus: document.activeElement.textContent, draw: b?.getAttribute('aria-pressed') }");
  await when('the panel shows the recording', async () => (await ui()).draw);
  check('the keyboard is on Stop', (await ui()).focus === 'Stop', await ui());
  await p.page.run("document.querySelector('[data-key=page-draw]').click()");
  await when('the button is pressed and the page listens', async () => (await ui()).draw === 'true' && (await seen()).pointer === 'auto');
  await mouse('mousePressed', 300, 400);
  for (let x = 300; x <= 900; x += 60) await mouse('mouseMoved', x, 400);
  await mouse('mouseReleased', 900, 400);
  await sleep(1200);
  await p.say('stop');
  const { take } = await p.until('idle');
  const file = await p.save(take.id, 'onpage.mp4', s);
  // One row of the last picture but half a second, across the line.
  const at = Math.round(600 * info.w / w), row = Math.round(400 * info.h / h);
  const strip = execFileSync('ffmpeg', ['-v', 'error', '-ss', String(Math.max(0, take.seconds - 0.5)), '-i', file, '-frames:v', '1', '-vf', 'crop=2:24:' + at + ':' + (row - 12), '-f', 'rawvideo', '-pix_fmt', 'rgb24', '-']);
  let red = 0;
  for (let i = 0; i < strip.length; i += 3) if (strip[i] > 150 && strip[i + 1] < 100 && strip[i + 2] < 100) red++;
  check('the line is in the recording', red >= 2, { red, seconds: take.seconds });
  await when('drawing has ended with the recording', async () => (await seen()).pointer === 'none');
  await on('blur', { tab });
  await on(null, { tab });
  check('the button in the panel ends it too', (await seen()).pointer === 'none');
  await on(null, { tab, clear: true });
  check('everything is shown again', (await seen()).filter === '');
} catch (e) { failed++; console.log('FAIL ' + e.stack); } finally { await b.close(); s.close(); ext.remove(); process.exit(failed ? 1 : 0); }
