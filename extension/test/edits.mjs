// Start over, cutting parts out of the middle and finding pauses, on real recordings: node test/edits.mjs
import { browser, serve, sleep } from './chrome.mjs';
import { describe, panel } from './record.mjs';
import { marks, sync } from './sync.mjs';
import { numbers } from './compare.mjs';
import { between, kept, total } from '../src/lib/spans.js';

const s = await serve(), b = await browser();
let failed = 0;
const check = (what, ok, seen) => { if (!ok) failed++; console.log((ok ? 'ok   ' : 'FAIL ') + what + ': ' + JSON.stringify(seen)); };
try {
  const p = await panel(b);
  const edit = (id, options) => p.page.run(`const w = new Worker('editor.js', { type: 'module' }); w.postMessage(${JSON.stringify({ id, to: 'edit', ...options })}); const r = await new Promise(r => { w.onmessage = e => { if (!('share' in e.data)) r(e.data); }; w.onerror = e => r({ error: e.message }); }); w.terminate(); return r;`);
  const record = async (scene, seconds, during, wanted) => {
    const page = await b.open(s.url + '/scene.html?s=' + scene);
    await sleep(2000);
    await page.send('Page.bringToFront');
    await p.say('start', { countdown: 0, ...wanted });
    await p.until('recording', 60000);
    await during?.();
    await sleep(seconds * 1000);
    await p.say('stop');
    await p.until('saving').catch(() => {});
    const { take } = await p.until('idle');
    await page.close();
    return take;
  };
  const files = () => p.page.run("const names = []; for await (const n of (await navigator.storage.getDirectory()).keys()) names.push(n); return names.sort()");

  // A screen with a tone every second, thrown away after three seconds and begun anew without choosing again.
  let first;
  const take = await record('app', 13, async () => {
    await sleep(3000);
    first = (await p.state()).seconds;
    await p.say('restart');
    for (let i = 0; i < 200 && (await p.state()).seconds > 1; i++) await sleep(20);
    await p.until('recording', 60000);
  });
  const full = await p.save(take.id, 'full.mp4', s), original = numbers(full), left = await files();
  check('start over gives one new recording', first >= 2 && take.seconds > 11 && take.seconds < 16 && left.filter(n => n.endsWith('.mp4')).length === 1, { first, seconds: take.seconds, left });

  // Two parts cut out of the middle. No picture and no sound of what was cut may be in the file.
  const spans = kept(0, take.seconds, [[3.4, 5.7], [9.2, 11.3]]), r = await edit(take.id, { spans });
  if (r.error) throw new Error(r.error + ' ' + r.stack);
  const f = await p.save('edit', 'cuts.mp4', s), n = numbers(f);
  let before = 0;
  const wanted = spans.flatMap(([from, to]) => {
    const here = original.filter((x, i) => (original[i + 1]?.at ?? 1e9) > from + 0.0003 && x.at < to - 0.0003).map(x => ({ n: x.n, at: before + Math.max(0, x.at - from) }));
    before += to - from;
    return here;
  });
  const same = n.length === wanted.length && n.every((x, i) => x.n === wanted[i].n && Math.abs(x.at - wanted[i].at) < 0.005);
  check('the parts follow each other, picture by picture', same, { pictures: [n.length, wanted.length], off: n.map((x, i) => [x, wanted[i]]).filter(([x, w]) => !w || x.n !== w.n || Math.abs(x.at - w.at) >= 0.005).slice(0, 3) });
  const joins = spans.slice(0, -1).map((_, i) => total(spans.slice(0, i + 1))), late = sync(f, false, joins);
  check('length and sound', Math.abs(describe(f).seconds - total(spans)) < 0.1 && late.length >= 5 && late.every(ms => Math.abs(ms) < (process.env.SLOW || process.env.WEAK ? 150 : 60)), { seconds: describe(f).seconds, wanted: total(spans), late: late.join(' '), before: sync(full).join(' '), timing: take.timing, full: marks(full), cuts: marks(f), joins });

  // The same parts, made to fit: joined first, then shrunk.
  const target = Math.round(r.made.bytes * 0.7), small = await edit(take.id, { spans, target });
  if (small.error) throw new Error(small.error + ' ' + small.stack);
  check('cut and made to fit', small.made.tooBig || small.made.bytes <= target && Math.abs(small.made.seconds - total(spans)) < 0.1, { target, ...small.made });
  check('nothing is left over', !(await files()).some(x => x.startsWith('x-j-')), await files());
  check('parts of what is left', JSON.stringify(between([[0, 2], [5, 9]], 1, 4)) === '[[1,2],[5,7]]', between([[0, 2], [5, 9]], 1, 4));

  // A page that stands still for seconds between two scrolls, without a sound.
  const quiet = await record('scroll&tone=0&still=1', 16);
  const found = await edit(quiet.id, { find: true });
  if (found.error) throw new Error(found.error + ' ' + found.stack);
  const { cuts } = found.made, z = numbers(await p.save(quiet.id, 'quiet.mp4', s));
  // Scrolling fills 1.5 s of every 5 s: between the scrolls there are pictures that did not change for 3.5 s.
  const moving = cuts.flatMap(([a, c]) => z.filter((x, i) => i && x.at > a && x.at < c && x.n !== z[i - 1].n && z[i - 1].at > a).map(x => [a, c, x.at]));
  check('pauses are found', cuts.length >= 2 && total(cuts) > 4, { cuts, seconds: quiet.seconds, ms: Math.round(found.made.ms), moving: moving.length });
  const short = await edit(quiet.id, { spans: kept(0, quiet.seconds, cuts) });
  check('and cut out', !short.error && Math.abs(short.made.seconds - (quiet.seconds - total(cuts))) < 0.1, short.made ?? short);
  // The same with a camera in the corner: what moves there is no reason to keep a wait.
  const faced = await record('scroll&tone=0&still=1', 16, null, { camera: 'default', layout: { x: 0.89, y: 0.81, size: 0.26 } });
  const blind = await edit(faced.id, { find: true }), masked = await edit(faced.id, { find: true, covered: faced.covered });
  check('pauses are found beside a moving camera', faced.covered?.length && total(masked.made?.cuts ?? []) > 4 && total(blind.made?.cuts ?? []) < 1, { covered: faced.covered, masked: masked.made?.cuts, blind: blind.made?.cuts });
  // A screen on which something happens every second, with sound: nothing to cut.
  const busy = await edit(take.id, { find: true });
  check('no pause where there is none', busy.made?.cuts.length === 0, busy.made ?? busy);
} catch (e) { failed++; console.log('FAIL ' + e.stack); } finally { await b.close(); s.close(); process.exit(failed ? 1 : 0); }
