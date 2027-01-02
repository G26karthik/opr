// A long talk: scene, noisy camera, spoken microphone. Says how memory and sync behave and what fits into 10 MB.
// node test/long.mjs [minutes] [scene] [options as JSON]
import { browser, out, serve, sleep } from './chrome.mjs';
import { describe, panel } from './record.mjs';
import { makeWebcam, webcam } from './webcam.mjs';
import { sync } from './sync.mjs';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

const [, , minutes = '12', scene = 'app', options = '{"mic":"default","camera":"default"}'] = process.argv, wav = path.join(out, 'speech.wav');
await makeWebcam();
if (!fs.existsSync(wav)) execFileSync('powershell', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', path.join(import.meta.dirname, 'speech.ps1'), wav]);
const s = await serve(), b = await browser({ args: ['--use-file-for-fake-video-capture=' + webcam, '--use-file-for-fake-audio-capture=' + wav] });
const memory = async () => { const all = (await b.send('SystemInfo.getProcessInfo')).processInfo, r = execFileSync('powershell', ['-NoProfile', '-Command', all.map(p => `(Get-Process -Id ${p.id} -ErrorAction SilentlyContinue).PrivateMemorySize64`).join(';')], { encoding: 'utf8' }).trim().split(/\s+/).map(Number); return Math.round(r.reduce((a, x) => a + x, 0) / 1e6); };
try {
  const page = await b.open(s.url + '/scene.html?s=' + scene);
  await sleep(2000);
  const p = await panel(b);
  await page.send('Page.bringToFront');
  await p.say('start', { countdown: 2, ...JSON.parse(options) });
  await p.until('recording');
  const began = Date.now(), trail = [];
  while (Date.now() - began < minutes * 60000) {
    await sleep(Math.min(60000, minutes * 60000 - (Date.now() - began)));
    const st = await p.state();
    trail.push([Math.round(st.seconds), +(st.bytes / 1e6).toFixed(1), await memory()]);
    if (st.phase !== 'recording') throw new Error(JSON.stringify(st));
  }
  console.log('second, MB in the file, MB of memory in all of Chrome:', JSON.stringify(trail));
  await p.say('stop');
  await p.until('saving').catch(() => {});
  const { take } = await p.until('idle'), f = await p.save(take.id, 'long.mp4', s);
  console.log('stopped', JSON.stringify({ ...take, id: undefined }), JSON.stringify(describe(f)));
  const late = sync(f, true), part = Math.max(1, Math.floor(late.length / 6));
  // The voice sometimes speaks just before the tone and is taken for it, at any distance. The true offset is the one that comes again and again.
  const often = l => l.map(x => [l.filter(y => Math.abs(y - x) <= 5).length, x]).sort((a, b) => b[0] - a[0])[0];
  console.log('sound late by, most frequent in six stretches (how often, ms):', Array.from({ length: 6 }, (_, i) => often(late.slice(i * part, (i + 1) * part)).join(' x ')).join(', '));
  for (const target of [10e6, 5e6]) {
    const r = await p.page.run(`const w = new Worker('editor.js', { type: 'module' }); w.postMessage(${JSON.stringify({ id: take.id, to: 'x-fit', target })}); const r = await new Promise(r => { w.onmessage = e => { if (!('share' in e.data)) r(e.data); }; w.onerror = e => r({ error: e.message }); }); w.terminate(); return r;`);
    console.log('into ' + target / 1e6 + ' MB:', JSON.stringify(r.made ?? r));
    if (r.made && !r.made.tooBig) await p.save('x-fit', 'long-fit-' + target / 1e6 + '.mp4', s);
  }
} catch (e) { console.log('Error', e.stack); } finally { await b.close(); s.close(); process.exit(0); }
