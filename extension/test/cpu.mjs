// Processor time by process while recording: node test/cpu.mjs [scene] [seconds]
import { browser, serve, sleep } from './chrome.mjs';
import { panel } from './record.mjs';
import { makeWebcam, webcam } from './webcam.mjs';
await makeWebcam();
const [, , scene = 'app', seconds = '10'] = process.argv, s = await serve(), b = await browser({ args: ['--use-file-for-fake-video-capture=' + webcam] });
const names = async () => { const t = (await b.send('SystemInfo.getProcessInfo')).processInfo; return new Map(t.map(p => [p.id, p])); };
try {
  const page = await b.open(s.url + '/scene.html?s=' + scene);
  await sleep(2500);
  const p = await panel(b);
  await page.send('Page.bringToFront');
  const span = async label => { const a = await names(), t = Date.now(); await sleep(seconds * 1000); const z = await names(), d = Date.now() - t, sum = {}; for (const [id, x] of z) { const key = x.type; sum[key] = (sum[key] ?? 0) + (x.cpuTime - (a.get(id)?.cpuTime ?? 0)) / d * 1e5; } console.log(label.padEnd(34), Object.entries(sum).map(([k, v]) => k + ' ' + v.toFixed(0)).join(', ')); };
  await span('page and idle panel');
  for (const [label, o] of [['tab', {}], ['tab, microphone', { mic: 'default' }], ['tab, camera', { camera: 'default' }]]) { await p.say('start', { countdown: 1, ...o }); await p.until('recording'); await sleep(1500); await span(label); await p.say('stop'); await p.until('saving').catch(() => {}); await p.until('idle'); }
  await p.recorder.run("globalThis.cam = await navigator.mediaDevices.getUserMedia({ video: { width: { ideal: 1280 } } }); const [t] = cam.getVideoTracks(), r = new MediaStreamTrackProcessor({ track: t }).readable.getReader(); (async () => { for (;;) { const { value, done } = await r.read(); if (done) return; value.close(); } })();");
  await span('no recording, camera only opened');
  await p.recorder.run('cam.getTracks().forEach(t => t.stop())');
  await p.recorder.run("globalThis.st = await navigator.mediaDevices.getDisplayMedia({ video: { frameRate: 30, width: { max: 1920 }, height: { max: 1200 } } }); const [t] = st.getVideoTracks(), r = new MediaStreamTrackProcessor({ track: t }).readable.getReader(); (async () => { for (;;) { const { value, done } = await r.read(); if (done) return; value.close(); } })();");
  await sleep(1500);
  await span('no recording, tab only captured');
} catch (e) { console.log(e.stack); } finally { await b.close(); s.close(); process.exit(0); }
