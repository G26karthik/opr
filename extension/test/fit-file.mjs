// Fits a recording that is already in out/: node test/fit-file.mjs <name> [{"target":10000000,"end":400,...}] ...
import { browser, out, serve } from './chrome.mjs';
import fs from 'node:fs';
import path from 'node:path';
const [, , name, ...jobs] = process.argv, s = await serve(), b = await browser();
try {
  const p = await b.open(b.url('panel.html'), 420, 900);
  for (const job of jobs) console.log(job, '\n  ', JSON.stringify(await p.run(`const { remake } = await import('./lib/remake.js'), file = await (await fetch('${s.url}/out/${name}')).blob(); let whole = new Uint8Array(1 << 26), size = 0; const passes = [];
    const t = performance.now(), out = { truncate(n) { size = n; if (n) passes.push([n, Math.round(performance.now() - t)]); }, flush() {}, write(d, { at }) { whole.set(d, at); size = Math.max(size, at + d.length); } }, r = await remake(file, out, ${job});
    if (!r.tooBig) await fetch('${s.url}/save/fitted.mp4', { method: 'POST', body: new Blob([whole.slice(0, r.bytes)]) }); return { ...r, passes, ms: Math.round(performance.now() - t) };`)));
} catch (e) { console.log('Error', e.stack); } finally { await b.close(); s.close(); process.exit(0); }
