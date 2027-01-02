// The same live tab recorded by OPR and by the settings of others: size, picture quality, sound, processor, memory, time to the file.
// node test/bench.mjs [seconds] [scenes] [who]     results: out/bench.json
// Cap and Screenity stand for the recorder settings in their public source (docs/research/v2/source.md), run through Chrome's MediaRecorder; the
// products themselves were not installed.
import { browser, out, serve, sleep } from './chrome.mjs';
import { panel } from './record.mjs';
import { sync } from './sync.mjs';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

const [, , seconds = '30', scenes = 'code,app,scroll,motion,appcam', who = 'opr,cap,screenity,mp4'] = process.argv, SECONDS = +seconds;
const OTHERS = {
  cap: { mimeType: 'video/webm;codecs=vp9,opus' }, // the browser's own bitrate
  screenity: { mimeType: 'video/mp4;codecs=avc1.640028,mp4a.40.2', videoBitsPerSecond: 12e6, audioBitsPerSecond: 128e3 },
  mp4: { mimeType: 'video/mp4;codecs=avc1.640028,mp4a.40.2' },
};
const s = await serve(), b = await browser(), rows = fs.existsSync(path.join(out, 'bench.json')) ? JSON.parse(fs.readFileSync(path.join(out, 'bench.json'))) : [];
const memory = async () => {
  const ids = (await b.send('SystemInfo.getProcessInfo')).processInfo.map(p => p.id).join(',');
  return Math.round(Number(execFileSync('powershell', ['-NoProfile', '-Command', `(Get-Process -Id ${ids} -ErrorAction SilentlyContinue | Measure-Object PrivateMemorySize64 -Sum).Sum`], { encoding: 'utf8' })) / 1e6);
};
try {
  for (const scene of scenes.split(',')) {
    const page = await b.open(s.url + '/scene.html?s=' + scene);
    await sleep(4000);
    const p = await panel(b);
    await page.send('Page.bringToFront');
    // The encoder of a fresh browser and the sharing bar are out of the way after one short take.
    await p.say('start', { countdown: 2 });
    await p.until('recording');
    await sleep(1000);
    await p.say('stop');
    await sleep(2500);
    const span = async f => { const c = await b.cpu(), t = Date.now(); let m; const [r] = await Promise.all([f(), sleep(SECONDS * 600).then(async () => { m = await memory(); })]); return { r, cpu: Math.round((await b.cpu() - c) / (Date.now() - t) * 1e5), memory: m }; };
    const idle = await span(() => sleep(SECONDS * 1000));
    console.log(scene, 'page alone', idle.cpu + ' % of a core', idle.memory + ' MB');
    for (const name of who.split(',')) {
      const file = scene + '-' + name + (name === 'cap' ? '.webm' : '.mp4');
      let ready;
      const { cpu, memory: mb } = await span(async () => {
        if (name === 'opr') {
          await p.say('start', { countdown: 0 });
          await p.until('recording');
          await sleep(SECONDS * 1000);
          await p.say('stop');
          const { take } = await p.until('idle');
          ready = Math.round(take.savedMs);
          await p.save(take.id, file, s);
          return;
        }
        ready = await p.recorder.run(`const st = await navigator.mediaDevices.getDisplayMedia({ video: { frameRate: { ideal: 30, max: 30 }, width: { max: 1920 }, height: { max: 1200 } }, audio: { echoCancellation: false, noiseSuppression: false, autoGainControl: false, channelCount: 2 } });
          await new Promise(r => setTimeout(r, 1200)); const parts = [], r = new MediaRecorder(st, ${JSON.stringify(OTHERS[name])}); r.ondataavailable = e => parts.push(e.data); r.start(1000); await new Promise(r => setTimeout(r, ${SECONDS * 1000})); const t = performance.now(); r.stop(); await new Promise(z => { r.onstop = z; }); const ms = Math.round(performance.now() - t);
          st.getTracks().forEach(t => t.stop()); await fetch('${s.url}/save/${file}', { method: 'POST', body: new Blob(parts) }); return ms;`);
      });
      const f = path.join(out, file), viewer = await b.open(s.url + '/blank.html');
      const q = await viewer.run(`const { quality } = await import('/quality.js'); return quality('/out/${file}', '${scene}', 40);`).catch(e => ({ error: e.message.slice(0, 200) }));
      await viewer.close();
      const bytes = fs.statSync(f).size, late = sync(f), mid = [...late].sort((a, b) => a - b)[late.length >> 1];
      const row = { scene, name, kbps: Math.round(bytes * 8 / SECONDS / 1000), mb: +(bytes / 1e6).toFixed(2), still: q.stillText, moving: q.movingText, worst: q.worstText, psnr: q.stillPsnr ?? q.movingPsnr, pictures: new Set(q.seen).size + '/' + q.seen?.length, size: q.width + 'x' + q.height, sync: mid, spread: late.length ? Math.max(...late) - Math.min(...late) : null, cpu: cpu - idle.cpu, memory: mb - idle.memory, ready, error: q.error };
      rows.push(row);
      console.log(JSON.stringify(row));
      fs.writeFileSync(path.join(out, 'bench.json'), JSON.stringify(rows, null, 1));
      await page.send('Page.bringToFront');
      await sleep(1000);
    }
    await page.close();
    await p.page.close();
    await sleep(800);
  }
} catch (e) { console.log('Error', e.stack); } finally { await b.close(); s.close(); process.exit(0); }
