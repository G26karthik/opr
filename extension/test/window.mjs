// With real windows on a hidden desktop: a window as the source, and Chrome's own picker as a user sees it.
// python test/desk.py test/out/window.log node test/window.mjs
import { browser, here, out, serve, sleep } from './chrome.mjs';
import { describe, panel } from './record.mjs';
import { execFileSync } from 'node:child_process';
import path from 'node:path';
const windows = (...a) => execFileSync('python', [path.join(here, 'windows.py'), ...a], { encoding: 'utf8' });
const s = await serve();
{
  const b = await browser({ headless: false, pick: '--auto-select-window-capture-source-by-title=opr-scene' });
  try {
    const page = await b.open(s.url + '/scene.html?s=app', 1280, 720);
    await sleep(2500);
    const p = await panel(b);
    await p.say('start', { source: 'window', countdown: 1 });
    const { surface, info } = await p.until('recording');
    await sleep(5000);
    await b.send('Browser.setWindowBounds', { windowId: page.windowId, bounds: { width: 1000, height: 700 } });
    await sleep(2500);
    await p.say('stop');
    await p.until('saving').catch(() => {});
    const { take } = await p.until('idle');
    console.log('window recorded', surface, JSON.stringify(info), JSON.stringify(describe(await p.save(take.id, 'window.mp4', s))));
  } catch (e) { console.log('Error', e.stack); }
  await b.close();
}
{
  const b = await browser({ headless: false, pick: '--no-pings' });
  try {
    await b.open(s.url + '/scene.html?s=app', 1280, 720);
    await sleep(1500);
    const p = await panel(b);
    console.log('before\n' + windows());
    await p.say('start', { source: 'browser', countdown: 1 });
    await sleep(3000);
    console.log((await p.state()).phase, '\nwith the picker\n' + windows(out));
  } catch (e) { console.log('Error', e.stack); }
  await b.close();
}
s.close();
process.exit(0);
