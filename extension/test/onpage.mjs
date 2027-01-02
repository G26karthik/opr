// Rings, lines and hidden parts on the recorded page, judged in the page and in every picture of the recording: node test/onpage.mjs
import { execFileSync, spawn } from 'node:child_process';
import { allowed, browser, serve, sleep, when } from './chrome.mjs';
import { panel } from './record.mjs';

const ext = allowed(), s = await serve(), b = await browser({ ext: ext.path });
let failed = 0;
/** How many pixels of every picture are magenta, the colour that only secrets have here, and the colour of the square that changes with every act. */
const look = (file, w = 640, h = 360) => new Promise(done => {
  const all = [], p = spawn('ffmpeg', ['-v', 'error', '-i', file, '-vf', 'scale=' + w + ':' + h + ':flags=neighbor', '-fps_mode', 'passthrough', '-f', 'rawvideo', '-pix_fmt', 'rgb24', '-']), one = Buffer.alloc(w * h * 3);
  let n = 0;
  p.stdout.on('data', d => {
    for (let at = 0; at < d.length;) {
      const take = Math.min(d.length - at, one.length - n);
      d.copy(one, n, at, at + take);
      n += take; at += take;
      if (n < one.length) continue;
      n = 0;
      let secret = 0;
      for (let i = 0; i < one.length; i += 3) if (one[i] > one[i + 1] + 60 && one[i + 2] > one[i + 1] + 60) secret++;
      const b = (w * 8 + w - 12) * 3;
      all.push({ secret, beat: one[b + 2] > 128 ? 'cyan' : one[b] > 180 ? 'yellow' : 'other' });
    }
  });
  p.on('close', () => done(all));
});

/** The page does everything to its secrets that applications do. Not one picture may show one until the user says so. */
async function guarded(p) {
  const url = s.url + '/private.html?mark', page = await b.open(url, 1600, 956);
  const tab = await p.page.run("const [t] = await chrome.tabs.query({ title: 'opr-scene' }); await chrome.storage.session.set({ home: t.id }); return t.id;");
  const on = (mode, more) => p.page.run('await chrome.runtime.sendMessage(' + JSON.stringify({ to: 'background', type: 'onpage', mode, tab, ...more }) + ')');
  const note = () => p.page.run("return (await chrome.storage.session.get('hidden" + tab + "')).hidden" + tab);
  const escape = () => page.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
  const hide = async names => {
    for (const name of names) {
      const [x, y] = await page.run("const e = document.getElementById('" + name + "'), t = name => e.matches(name) ? e : e.querySelector(name) ?? e.shadowRoot?.querySelector(name), r = (t('.secret') ?? t('canvas, iframe')).getClientRects()[0]; return [r.x + Math.min(20, r.width / 2), r.y + r.height / 2]");
      for (const type of ['mousePressed', 'mouseReleased']) await page.send('Input.dispatchMouseEvent', { type, x, y, button: 'left', clickCount: 1 });
    }
  };
  const ALL = ['replace', 'list', 'around', 'later', 'fade', 'attributes', 'rows', 'view', 'box', 'moving', 'host', 'drawn', 'frame', 'transition', 'table', 'mixed'];
  const ready = () => when('the page is there', () => page.run("return !!globalThis.act && document.readyState === 'complete'").catch(() => false));
  await page.send('Page.bringToFront');
  await on('hide');
  await hide(ALL);
  await escape();
  await when('the page vouches', async () => (await note())?.count >= ALL.length && !(await note()).lost);
  // A cover is one flat grey: not a letter can be made out under it.
  await page.run('for (const a of document.getAnimations()) a.pause()');
  const uneven = [];
  for (const [what, x, y, width, height] of await page.run("return [...document.querySelectorAll('[data-opr-hidden]'), ...document.getElementById('host').shadowRoot.querySelectorAll('[data-opr-hidden]')].map(e => { const r = e.getBoundingClientRect(); return [e.parentNode.id || e.id || e.className, ...[r.x + 6, r.y + 2, r.width - 12, r.height - 4].map(Math.round)]; })")) {
    const { data } = await page.send('Page.captureScreenshot', { clip: { x, y, width, height, scale: 1 } });
    const raw = execFileSync('ffmpeg', ['-v', 'error', '-i', '-', '-f', 'rawvideo', '-pix_fmt', 'rgb24', '-'], { input: Buffer.from(data, 'base64'), maxBuffer: 1 << 28 });
    if (raw.some(v => v !== raw[0])) uneven.push(what);
  }
  await page.run('for (const a of document.getAnimations()) a.play()');
  check('what is covered is one flat grey', !uneven.length, uneven);

  await p.say('start', { countdown: 0, source: 'browser' });
  const { info } = await p.until('recording'), still = () => p.state().then(s => !!s.still), marks = [];
  const act = async name => { await page.run("await act('" + name + "')"); await sleep(250); marks.push(name + ' ' + (await p.state()).seconds); };
  const acts = ['replace', 'changed', 'list', 'around', 'later', 'fade', 'attributes', 'rows', 'message', 'view', 'scroll', 'moving', 'component', 'drawn', 'frame', 'transition', 'table', 'dialog'];
  for (const name of acts) await act(name);
  for (const zoom of [1.5, 0.8, 1]) { await p.page.run('await chrome.tabs.setZoom(' + tab + ', ' + zoom + ')'); await sleep(400); }
  await b.send('Browser.setWindowBounds', { windowId: page.windowId, bounds: { width: 1100, height: 800 } });
  await sleep(500);
  await act('replace');
  await b.send('Browser.setWindowBounds', { windowId: page.windowId, bounds: { width: 1600, height: 1000 } });
  await sleep(500);
  await act('fade');
  check('so far the picture never stood still for long', !await still());
  await act('body');
  // The page is loaded anew: nobody covers anything in it.
  await page.send('Page.reload');
  await when('the picture stands still', still);
  await ready();
  check('OPR knows that it lost the page', (await note()).lost, await note());
  // Hidden one after the other, and the rest can still be seen: the picture waits until the user is done.
  await on('hide');
  await hide(ALL.slice(0, 2));
  await sleep(700);
  check('the picture waits for Esc', await still());
  await hide(ALL.slice(2));
  await escape();
  await when('the picture goes on', async () => !await still());
  await act('replace');
  // To another page and back, where the browser may have kept everything or nothing.
  await page.send('Page.navigate', { url: s.url + '/private.html?mark&other' });
  await when('the picture stands still again', still);
  await ready();
  await sleep(500);
  const kept = (await p.state()).seconds;
  // The panel says so, and its button is the way out.
  const way = "const b = [...document.querySelectorAll('button')].find(b => b.innerText === 'Record it as it is'); ";
  check('the panel says that the picture stands still', await when('the button', () => p.page.run(way + "return b && !b.hidden && document.querySelector('.note[role=alert]').innerText.startsWith('The picture stands still')")));
  await p.page.run(way + 'b.click()');
  await when('the picture goes on as it is', async () => !await still());
  await sleep(700);
  await p.say('stop');
  const { take } = await p.until('idle'), file = await p.save(take.id, 'hidden.mp4', s), pictures = await look(file);
  const first = pictures.findIndex(f => f.secret > 0), { frames } = JSON.parse(execFileSync('ffprobe', ['-v', 'error', '-select_streams', 'v', '-show_entries', 'frame=pts_time', '-of', 'json', file], { maxBuffer: 1 << 28 }));
  const at = i => +frames[i]?.pts_time, beats = pictures.filter((f, i) => i && f.beat !== pictures[i - 1].beat).length;
  check('no picture shows a secret before the user says so', first > 0 && at(first) >= kept, { pictures: pictures.length, first: at(first), said: kept, seconds: take.seconds, pixels: pictures[first]?.secret, ...(at(first) < kept && { marks, shown: pictures.flatMap((f, i) => f.secret ? [at(i).toFixed(2) + ':' + f.secret] : []).slice(0, 40) }) });
  check('and then it is seen, so the test can see it', pictures.at(-1).secret > 1000, pictures.at(-1));
  check('the picture went on through the changes', beats >= acts.length, { beats, acts: acts.length, size: [info.w, info.h] });

  // Nothing is recorded as if it were protected after the page lost it.
  await on('hide');
  await hide(['replace']);
  await escape();
  await when('the page vouches again', async () => (await note())?.count === 1);
  await page.send('Page.reload');
  await when('that is noticed', async () => (await note()).lost);
  await p.say('start', { countdown: 0, source: 'browser' });
  const refused = await when('an answer', async () => (await p.state()).error);
  check('Record is refused once after that', /loaded anew/.test(refused), refused);
  // Another tab was chosen than the one beside the panel: the recorder sees in the picture itself that something is hidden there.
  await ready();
  await on('hide');
  await hide(['replace']);
  await escape();
  await when('the page vouches once more', async () => (await note())?.count === 1);
  await p.page.run('await chrome.storage.session.set({ home: null })');
  await p.say('start', { countdown: 0, source: 'browser' });
  await when('a recording', async () => (await p.state()).phase === 'recording');
  await page.send('Page.reload');
  check('a tab that OPR was not told of is guarded too', await when('the picture stands still', still));
}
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
  const seen = () => page.run("const c = document.getElementById('__opr-ink'); return { covered: getComputedStyle(document.getElementById('secret')).filter === 'contrast(0)', hash: location.hash, pointer: c && getComputedStyle(c).pointerEvents, popover: c?.parentNode.matches(':popover-open') }");

  await on('hide', { tab });
  await click(150, 120);
  const covered = await seen();
  check('a click hides what lies there, and the page does not get it', covered.covered && !covered.hash, covered);
  await click(150, 120);
  check('a second click shows it again', !(await seen()).covered);
  await click(150, 120);
  await page.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
  await when('the page is its own again', async () => (await seen()).pointer === 'none');
  check('Esc ends it and the cover stays', (await seen()).covered);

  await p.say('start', { countdown: 0, source: 'browser' });
  const { info } = await p.until('recording');
  const [w, h] = await page.run('return [innerWidth, innerHeight]');
  // A ring where the user clicks, and the page still gets that click.
  // Rings are switched on a moment after the recording has begun, the canvas is there from the cover already, and a ring fades within half a
  // second. So: click until one is seen, and look after the page has drawn.
  let ring = 0;
  await when('a ring', async () => {
    await click(150, 120);
    ring = await page.run("await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r))); const c = document.getElementById('__opr-ink'), k = devicePixelRatio, d = c.getContext('2d').getImageData(110 * k, 80 * k, 80 * k, 80 * k).data; let n = 0; for (let i = 3; i < d.length; i += 4) if (d[i]) n++; return n");
    return ring > 100;
  }, 20000).catch(() => {});
  check('a click rings, and reaches the page', ring > 100 && (await seen()).hash === '#gone', { ring, hash: (await seen()).hash });
  // The panel's own button, and the keyboard, which arrives on Stop.
  const ui = () => p.page.run("const b = document.querySelector('[data-key=page-draw]'); return { focus: document.activeElement.textContent, draw: b?.getAttribute('aria-pressed') }");
  await when('the panel shows the recording', async () => (await ui()).draw);
  check('the keyboard is on Stop', (await ui()).focus.startsWith('Stop'), await ui());
  await p.page.run("document.querySelector('[data-key=page-draw]').click()");
  await when('the button is pressed and the page listens', async () => (await ui()).draw === 'true' && (await seen()).pointer === 'auto');
  await mouse('mousePressed', 300, 400);
  for (let x = 300; x <= 900; x += 60) await mouse('mouseMoved', x, 400);
  await mouse('mouseReleased', 900, 400);
  await sleep(1200);
  await p.say('stop');
  const { take } = await p.until('idle');
  const file = await p.save(take.id, 'onpage.mp4', s);
  // Chrome's bar makes the tab lower. A recording that kept the height from before it would have a black strip below.
  check('the recording has the shape of the tab', Math.abs(info.h - h * info.w / w) <= 3, { recorded: [info.w, info.h], page: [w, h] });
  // One row of the last picture but half a second, across the line.
  const at = Math.round(600 * info.w / w), row = Math.round(400 * info.w / w); // by the width, which the bar does not change
  const strip = execFileSync('ffmpeg', ['-v', 'error', '-ss', String(Math.max(0, take.seconds - 0.5)), '-i', file, '-frames:v', '1', '-vf', 'crop=2:24:' + at + ':' + (row - 12), '-f', 'rawvideo', '-pix_fmt', 'rgb24', '-']);
  let red = 0;
  for (let i = 0; i < strip.length; i += 3) if (strip[i] > 150 && strip[i + 1] < 100 && strip[i + 2] < 100) red++;
  check('the line is in the recording', red >= 2, { red, seconds: take.seconds, recorded: [info.w, info.h], page: [w, h] });
  await when('drawing has ended with the recording', async () => (await seen()).pointer === 'none');
  await on('hide', { tab });
  await on(null, { tab });
  check('the button in the panel ends it too', (await seen()).pointer === 'none');
  await on(null, { tab, clear: true });
  check('everything is shown again', !(await seen()).covered);
  await page.close();
  await guarded(p);
} catch (e) { failed++; console.log('FAIL ' + e.stack); } finally { await b.close(); s.close(); ext.remove(); process.exit(failed ? 1 : 0); }
