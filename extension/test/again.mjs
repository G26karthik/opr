// Cancels in the countdown and records again at once, over and over: node test/again.mjs [times]
// Guards against copies of the shared track: a second capture of the same tab then stayed without a picture, every other time.
import { browser, serve, sleep } from './chrome.mjs';
import { panel } from './record.mjs';
const s = await serve(), b = await browser(), times = +(process.argv[2] ?? 12);
let bad = 0;
const page = await b.open(s.url + '/scene.html?s=app');
await sleep(1500);
const p = await panel(b);
for (let i = 0; i < times; i++) try {
  await page.send('Page.bringToFront');
  await p.recorder.run('last = {}');
  await p.say('start', { countdown: 3 });
  await p.until('countdown');
  await sleep([900, 100, 400, 1500][i % 4]);
  await p.say('stop');
  await p.until('idle');
  await p.say('start', { countdown: 0 });
  await p.until('recording', 25000);
  await sleep(300);
  await p.say('stop');
  await p.until('idle');
} catch (e) { bad++; console.log('FAIL ' + i + ' ' + String(e).slice(0, 200)); }
console.log(bad ? 'FAIL ' + bad + ' of ' + times : 'ok   ' + times + ' times');
await b.close();
s.close();
process.exit(bad ? 1 : 0);
