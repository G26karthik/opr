// Exact cut and make-it-fit on a real recording: node test/remake.mjs [scene] [seconds] [target share...]
import { browser, serve, sleep } from './chrome.mjs';
import { describe, panel } from './record.mjs';
import { sync } from './sync.mjs';
import { numbers } from './compare.mjs';

const [, , scene = 'scroll', seconds = '24', ...shares] = process.argv, s = await serve(), b = await browser();
let failed = 0;
const check = (what, ok, seen) => { if (!ok) failed++; console.log((ok ? 'ok   ' : 'FAIL ') + what + ': ' + JSON.stringify(seen)); };
try {
  const page = await b.open(s.url + '/scene.html?s=' + scene);
  await sleep(2000);
  const p = await panel(b);
  await page.send('Page.bringToFront');
  await p.say('start', { countdown: 0 });
  await p.until('recording', 60000);
  await sleep(seconds * 1000);
  await p.say('stop');
  await p.until('saving').catch(() => {});
  const { take } = await p.until('idle'), full = await p.save(take.id, 'full.mp4', s);
  console.log('recorded', JSON.stringify(describe(full)));
  const edit = (to, options) => p.page.run(`const w = new Worker('editor.js', { type: 'module' }); w.postMessage(${JSON.stringify({ id: take.id, to, ...options })}); const r = await new Promise(r => { w.onmessage = e => { if (!('share' in e.data)) r(e.data); }; w.onerror = e => r({ error: e.message }); }); w.terminate(); return r;`);
  const original = numbers(full);
  // Times come rounded to 0.1 ms: when a picture begins that close to a cut, nobody can say from here on which side it lies. Then 1 ms later.
  const clear = t => { while (original.some(x => Math.abs(x.at - t) < 0.0003)) t += 0.001; return t; };
  for (const [from, to] of [[0, 5.5], [3.21, 17.77], [12.5, 13.4], [0.4, 1e9]]) {
    const start = from && clear(from), end = clear(to);
    const r = await edit('cut', { start, end });
    if (r.error) { check('cut ' + start, false, r); continue; }
    const f = await p.save('cut', `cut-${start}.mp4`, s), n = numbers(f), wanted = original.filter((x, i) => (original[i + 1]?.at ?? 1e9) > start + 0.0001 && x.at < end - 0.0001);
    check(`cut ${start} to ${end}`, n.length === wanted.length && n.every((x, i) => x.n === wanted[i].n && Math.abs(x.at - Math.max(0, wanted[i].at - start)) < 0.002),
      { ms: Math.round(r.made.ms), first: [n[0], wanted[0]], pictures: [n.length, wanted.length], seconds: describe(f).seconds, sound: sync(f).join(' ') });
  }
  for (const share of shares.length ? shares.map(Number) : [0.6, 0.35, 0.2]) {
    const target = Math.round(take.bytes * share), r = await edit('fit', { target });
    if (r.error) { check('fit ' + share, false, r); continue; }
    if (r.made.tooBig) { console.log('     fit ' + share + ' refused: ' + JSON.stringify(r.made)); continue; }
    const f = await p.save('fit', `fit-${share}.mp4`, s);
    check('fit ' + share, r.made.bytes <= target && r.made.bytes > target * 0.85, { target, ...r.made, speed: +(take.seconds * 1000 / r.made.ms).toFixed(1), sound: sync(f).join(' ') });
  }
} catch (e) { failed++; console.log('FAIL ' + e.stack); } finally { await b.close(); s.close(); process.exit(failed ? 1 : 0); }
