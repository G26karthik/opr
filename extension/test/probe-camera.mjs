// Bytes of a noisy camera in the picture: node test/probe-camera.mjs [scene] [seconds]
import { browser, serve, sleep } from './chrome.mjs'; import { describe, panel } from './record.mjs'; import { makeWebcam, webcam } from './webcam.mjs';
await makeWebcam(); const [, , scene = 'app', seconds = '15', ways = '[{}]'] = process.argv;
const s = await serve(), b = await browser({ args: ['--use-file-for-fake-video-capture=' + webcam] });
try { const page = await b.open(s.url + '/scene.html?tone=0&s=' + scene); await sleep(2000); const p = await panel(b); await page.send('Page.bringToFront');
 for (const [name, o] of [['without camera', {}], ['camera', { camera: 'default' }], ['large camera', { camera: 'default', layout: { x: .8, y: .7, size: .5, shape: 'circle', mirror: true } }]]) {
  await p.say('start', { countdown: 2, ...o }); await p.until('recording'); const c = await b.cpu(), t = Date.now(); await sleep(seconds * 1000); const cpu = Math.round((await b.cpu() - c) / (Date.now() - t) * 1e5); await p.say('stop'); await p.until('saving').catch(() => {}); const { take } = await p.until('idle'); const d = describe(await p.save(take.id, 'cam-' + name.replace(/ /g, '-') + '.mp4', s)); console.log(scene, name, d.kbps + ' kbit/s', take.pictures + ' pictures', cpu + ' % cpu'); }
} catch (e) { console.log(e.stack); } finally { await b.close(); s.close(); process.exit(0); }
