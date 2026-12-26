// The panel in the light theme: out/light-*.png
import { browser, out, sleep } from './chrome.mjs';
import fs from 'node:fs';
import path from 'node:path';
const b = await browser(), p = await b.open(b.url('panel.html'), 380, 760);
await p.send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value: 'light' }] });
const shot = async n => { await sleep(500); const { data } = await p.send('Page.captureScreenshot', { format: 'png' }); fs.writeFileSync(path.join(out, 'light-' + n + '.png'), Buffer.from(data, 'base64')); };
await shot('home');
await p.run("const { show } = await import('./panel.js'); show('settings');");
await shot('settings');
await b.close();
process.exit(0);
