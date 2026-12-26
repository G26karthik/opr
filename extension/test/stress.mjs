// Many short takes with everything on; none may be lost, silent or without its camera: node test/stress.mjs [takes] [seconds]
import { browser, serve, sleep } from './chrome.mjs';
import { panel } from './record.mjs';
import { makeWebcam, webcam } from './webcam.mjs';
const [, , takes = '100', seconds = '1.5'] = process.argv;
await makeWebcam();
const s = await serve(), b = await browser({ args: ['--use-file-for-fake-video-capture=' + webcam] }), bad = [], saved = [];
let done = 0;
try {
  await b.open(s.url + '/scene.html?s=app');
  await sleep(1500);
  const p = await panel(b), seen = new Set();
  for (; done < +takes; done++) {
    const began = Date.now();
    await p.say('start', { countdown: 0, mic: done % 3 ? 'default' : null, camera: done % 2 ? 'default' : null });
    await p.until('recording');
    // Every length from nothing on, so that a stop also comes while something is still starting.
    await sleep(done % 10 === 0 ? 0 : seconds * 1000 * (done % 10) / 5);
    await p.say('stop');
    let take;
    for (const end = Date.now() + 15000; Date.now() < end; await sleep(20)) { const st = await p.state(); if (st.error) throw new Error(st.error); if (st.phase === 'idle' && st.take && !seen.has(st.take.id)) { take = st.take; break; } }
    if (!take) { bad.push([done, 'never finished', await p.state()]); break; }
    seen.add(take.id);
    saved.push(Math.round(take.savedMs));
    const r = await p.recorder.run(`const { readMp4 } = await import('./lib/mp4.js'), root = await navigator.storage.getDirectory(), f = await (await root.getFileHandle('${take.id}.mp4')).getFile(), m = await readMp4(f), v = document.createElement('video'); v.src = URL.createObjectURL(f);
      const plays = await new Promise(r => { v.onloadeddata = () => r(v.duration); v.onerror = () => r('no: ' + v.error.message); }); const loud = m.tracks[1].chunks.flatMap(c => c.samples).filter(s => s.size > 20).length; for (const e of ['.mp4', '.json']) await root.removeEntry('${take.id}' + e); return { finished: m.finished, pictures: m.tracks[0].chunks.flatMap(c => c.samples).length, loud, plays };`);
    if (!r.finished || !r.pictures || typeof r.plays !== 'number' || Math.abs(r.plays - take.seconds) > 0.1 || take.seconds > 1.2 && !r.loud || take.trouble.length) bad.push([done, take, r]);
    if (done % 20 === 19) console.log(done + 1, 'takes,', bad.length, 'bad,', Date.now() - began, 'ms for the last one');
  }
} catch (e) { bad.push([done, e.stack]); }
console.log(done, 'takes,', bad.length, 'bad; saved after', Math.min(...saved), 'to', Math.max(...saved), 'ms', JSON.stringify(bad).slice(0, 2500));
await b.close();
s.close();
process.exit(bad.length ? 1 : 0);
