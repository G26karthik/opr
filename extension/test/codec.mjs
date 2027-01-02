// Encoder settings against each other, without a recording: node test/codec.mjs '{"scene":"scroll","ways":[["name",{"codec":"avc1.640028"},21]]}'
import { browser, serve } from './chrome.mjs';
import fs from 'node:fs';
const arg = process.argv[2], { scene, ways, count = 240, from = 0 } = JSON.parse(arg.startsWith('{') ? arg : fs.readFileSync(arg));
const s = await serve(), b = await browser();
try {
  const v = await b.open(s.url + '/blank.html');
  for (const one of [scene].flat()) for (const [name, way, qp] of ways) { const cpu = await b.cpu(), r = await v.run(`const { trial } = await import('/codec.js'); return trial('${one}', ${JSON.stringify(way)}, ${JSON.stringify(qp ?? null)}, ${count}, ${from});`).catch(e => e.message.slice(0, 300)); console.log(one, name, JSON.stringify({ ...r, cpu: +(await b.cpu() - cpu).toFixed(1) })); }
} finally { await b.close(); s.close(); process.exit(0); }
