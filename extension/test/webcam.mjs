// Makes out/webcam.mjpeg, the picture for Chrome's fake camera (6 s, 30 a second, 1280 x 720).
import { browser, out, serve } from './chrome.mjs';
import fs from 'node:fs';
import path from 'node:path';
export const webcam = path.join(out, 'webcam.mjpeg');
export async function makeWebcam() {
  if (fs.existsSync(webcam)) return;
  const s = await serve(), b = await browser(), p = await b.open(s.url + '/webcam.html', 1280, 800), all = [];
  for (let i = 0; i < 180; i += 10) for (const u of await p.run('return Array.from({ length: 10 }, (_, k) => frame(' + i + ' + k))')) all.push(Buffer.from(u.split(',')[1], 'base64'));
  fs.writeFileSync(webcam, Buffer.concat(all));
  await b.close();
  s.close();
}
if (process.argv[1].endsWith('webcam.mjs')) { await makeWebcam(); process.exit(0); }
