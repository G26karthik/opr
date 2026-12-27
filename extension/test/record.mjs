// One recording from start to file: node test/record.mjs [seconds] [scene] [options as JSON]
import { browser, ffprobe, out, serve, sleep } from './chrome.mjs';
import path from 'node:path';

/** Opens the panel page and gives simple orders to the recorder behind it. */
export async function panel(b) {
  const page = await b.open(b.url('panel.html'), 420, 900), recorder = await b.find(t => t.url.endsWith('/recorder.html')).catch(async e => {
    // Why there is none, as far as the panel and the service worker can say.
    const said = await page.run("const quick = (name, p) => Promise.race([p.then(() => name + ' answers', x => name + ' refuses: ' + x.message), new Promise(r => setTimeout(r, 2000, name + ' is silent'))]); return { loaded: performance.getEntriesByType('resource').map(r => r.name.split('/').pop() + (r.responseEnd ? '' : '?')).join(' '), age: Math.round(performance.now()), apis: await Promise.all([quick('storage.local', chrome.storage.local.get('options')), quick('storage.session', chrome.storage.session.get('fresh')), quick('tabs', chrome.tabs.query({ active: true, currentWindow: true })), quick('files', navigator.storage.getDirectory()), quick('locks', navigator.locks.query())]), panel: document.body.innerText.slice(0, 80), workers: (await navigator.serviceWorker?.getRegistrations?.().catch(() => []))?.length, wake: await chrome.runtime.sendMessage({ to: 'background', type: 'wake' }).then(r => r, x => 'refused: ' + x.message), exists: await chrome.offscreen.hasDocument().catch(String) }").catch(String);
    await sleep(3000);
    throw new Error('no recorder: ' + JSON.stringify(said) + ', errors: ' + JSON.stringify(await b.errors(page)) + ', after asking again it is ' + ((await b.targets()).some(t => t.url.endsWith('/recorder.html')) ? 'there' : 'still not there') + '. ' + e.message);
  });
  await recorder.run(`globalThis.test = new BroadcastChannel('opr'); globalThis.last = {}; test.onmessage = e => { if (e.data.state) last = e.data.state; }; test.postMessage({ to: 'recorder', type: 'hello' }); await new Promise(r => setTimeout(r, 200));`);
  const say = (type, more = {}) => recorder.run(`test.postMessage(${JSON.stringify({ to: 'recorder', type, ...more })})`), state = () => recorder.run('return last');
  const until = async (phase, ms = 60000) => {
    for (const end = Date.now() + ms; ;) {
      const s = await state();
      if (s.phase === phase) return s;
      if (s.error || Date.now() > end) throw new Error('waiting for ' + phase + ', got ' + JSON.stringify(s));
      await sleep(20);
    }
  };
  return { page, recorder, say, state, until,
    save: async (id, to = 'take.mp4', s) => { await recorder.run(`const f = await (await (await navigator.storage.getDirectory()).getFileHandle('${id}.mp4')).getFile(); await fetch('${s.url}/save/${to}', { method: 'POST', body: f.slice(0, f.size, '') });`); return path.join(out, to); } };
}

export function describe(file) {
  const { streams, format } = ffprobe(file, '-count_packets', '-show_entries', 'stream=codec_name,width,height,nb_read_packets,duration,start_time,color_space,color_primaries,color_range:format=duration,size,bit_rate');
  return { mb: +(format.size / 1e6).toFixed(3), kbps: Math.round(format.bit_rate / 1000), seconds: +(+format.duration).toFixed(3), streams: streams.map(s => Object.values(s).join(' ')) };
}

if (process.argv[1]?.endsWith('record.mjs')) {
  const [, , seconds = '6', scene = 'app', options = '{}'] = process.argv, s = await serve(), b = await browser();
  try {
    const page = await b.open(s.url + '/scene.html?s=' + scene);
    await sleep(3000);
    const p = await panel(b);
    await page.send('Page.bringToFront');
    await p.say('start', { options: null, countdown: 0, ...JSON.parse(options) });
    console.log('ready', JSON.stringify((await p.until('recording')).info));
    await sleep(seconds * 1000);
    await p.say('stop');
    const { take } = await p.until('done').catch(async e => p.until('idle'));
    console.log('take', JSON.stringify(take), JSON.stringify((await p.state()).log));
    console.log(JSON.stringify(describe(await p.save(take.id, 'take.mp4', s)), null, 1));
  } catch (e) { console.log('Error', e.stack); } finally { await b.close(); s.close(); process.exit(0); }
}
