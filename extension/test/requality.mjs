// Measures the picture quality of the benchmark's recordings again: node test/requality.mjs
import { browser, out, serve } from './chrome.mjs';
import fs from 'node:fs';
import path from 'node:path';
const at = path.join(out, 'bench.json'), rows = JSON.parse(fs.readFileSync(at)), s = await serve(), b = await browser();
for (const r of rows) {
  const v = await b.open(s.url + '/blank.html'), f = r.scene + '-' + r.name + (r.name === 'cap' ? '.webm' : '.mp4');
  const q = await v.run(`const { quality } = await import('/quality.js'); return quality('/out/${f}', '${r.scene}', 40);`).catch(e => ({ error: e.message.slice(0, 200) }));
  Object.assign(r, { still: q.stillText, moving: q.movingText, worst: q.worstText, psnr: q.stillPsnr ?? q.movingPsnr, movingPsnr: q.movingPsnr });
  console.log([r.scene, r.name, r.kbps, 'text ' + r.still + ' / ' + r.moving, 'worst ' + r.worst, 'psnr ' + r.psnr + ' / ' + r.movingPsnr, q.error ?? ''].join('\t'));
  await v.close();
}
fs.writeFileSync(at, JSON.stringify(rows, null, 1));
await b.close();
s.close();
process.exit(0);
