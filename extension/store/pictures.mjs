// The pictures of the store entry, from the real extension with invented pages and a drawn person: node store/pictures.mjs    results: store/pictures
import { browser, serve, sleep } from '../test/chrome.mjs';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

const root = path.join(import.meta.dirname, '..'), to = path.join(import.meta.dirname, 'pictures'), W = 792, P = 392, H = 628;
fs.mkdirSync(to, { recursive: true });
const s = await serve(root), port = s.url.split(':').at(-1), at = (host, page) => `http://${host}.example:${port}/store/pages/${page}.html`, temp = name => path.join(to, name + '.png');
const shoot = async (page, name, w, h, scale) => {
  await page.run("if (!document.getElementById('bare')) { const c = document.createElement('style'); c.id = 'bare'; c.textContent = '::-webkit-scrollbar{display:none}'; document.head.append(c); }");
  if (w) { await page.send('Emulation.setDeviceMetricsOverride', { width: Math.round(w), height: Math.round(h), deviceScaleFactor: scale, mobile: false }); await sleep(600); }
  fs.writeFileSync(temp(name), Buffer.from((await page.send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
};
const rules = '--host-resolver-rules=MAP *.example 127.0.0.1', parts = [];
let b = await browser({ args: [rules] });
const person = await b.open(at('x', 'person'), 1280, 720);
await shoot(person, 'person', 1280, 720, 1);
await b.close();
const film = path.join(to, 'person.mjpeg');
execFileSync('ffmpeg', ['-v', 'error', '-y', '-loop', '1', '-i', temp('person'), '-t', '2', '-r', '30', '-q:v', '2', '-pix_fmt', 'yuvj420p', film]);
b = await browser({ args: [rules, '--use-file-for-fake-video-capture=' + film, '--force-dark-mode'], pick: '--auto-select-tab-capture-source-by-title=Shop' });
try {
  const shop = await b.open(at('shop', 'shop'), 1920, 1136), page = await b.open(at('harbor', 'tracker'), 1200, 900);
  const tab = (await b.targets()).filter(t => t.type === 'tab').find(t => t.url === at('harbor', 'tracker'));
  await b.send('Extensions.triggerAction', { id: b.extension, targetId: tab.targetId });
  const p = await b.find(t => t.url.endsWith('panel.html?side')), key = k => p.run(`document.querySelector('[data-key="${k}"]').click()`);
  const panel = async name => { await shoot(p, name, P, H, 2); await p.send('Emulation.clearDeviceMetricsOverride'); }, words = async text => { for (let i = 0; i < 600; i++, await sleep(50)) if ((await p.run('return document.body.innerText')).includes(text)) return; throw new Error('never saw ' + text); };
  await sleep(2000);
  await key('camera');
  await sleep(1200);
  await key('mic');
  await sleep(1200);
  await shoot(page, 'page', W, H, 2);
  await page.send('Emulation.clearDeviceMetricsOverride');
  await panel('home');
  await p.run("document.querySelector('.look summary').click()");
  await key('Shapesquare');
  await p.run("for (const [i, v] of [[0, .36], [1, 1.35]]) { const r = document.querySelectorAll('.look input[type=range]')[i]; r.value = v; r.dispatchEvent(new Event('input')); }");
  await panel('look');
  await p.run("document.querySelector('.look summary').click()");
  await p.run("document.querySelector('.record').click()");
  await words('Stop');
  await sleep(13000);
  await panel('recording');
  await p.run("[...document.querySelectorAll('button')].find(b => b.innerText === 'Stop').click()");
  await words('Put into');
  await p.run("const n = document.querySelector('.name'); n.value = 'Pay button jumps'; n.dispatchEvent(new Event('change')); const g = document.querySelectorAll('.grip'); for (let i = 0; i < 3; i++) g[0].dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', shiftKey: true, bubbles: true })); for (let i = 0; i < 2; i++) g[1].dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowLeft', shiftKey: true, bubbles: true }));");
  await sleep(700);
  await panel('cut');
  await p.run("[...document.querySelectorAll('button')].find(b => b.innerText.includes('Put into')).click()");
  await words('and given to');
  await sleep(4500); // until the message at the bottom has gone
  await panel('given');
  await shoot(page, 'filled', W, H, 2);
  await shoot(shop, 'shop', W * 1.6, H * 1.6, 1.5);
  const frame = await b.open(at('x', 'frame'), 1280, 800);
  const shots = [
    ['1-put-it-there', 'filled', 'given', 'Put it directly where you need it.', 'One press hands the video to the page, like a file you attached.'],
    ['2-choose', 'page', 'home', 'Record something.', 'A tab, a window, the screen or just you. No account.'],
    ['3-recording', 'shop', 'recording', 'See what you record, and how large it is.', 'OPR watches the size while you record.'],
    ['4-camera', 'shop', 'look', 'Your camera, your way.', 'Place it, shape it, frame it. Move it or fill the picture while you record.'],
    ['5-cut', 'shop', 'cut', 'Make it fit.', 'Cut the ends. If it is still too large, OPR makes a smaller copy, or says that text would blur.'],
  ];
  for (const [name, left, right, title, text] of shots) {
    await frame.run(`document.querySelector('h1').textContent = ${JSON.stringify(title)}; document.querySelector('p').textContent = ${JSON.stringify(text)}; for (const [q, n] of [['.page', ${JSON.stringify(left)}], ['.panel', ${JSON.stringify(right)}]]) { const i = new Image(); i.src = '/store/pictures/' + n + '.png'; await i.decode(); document.querySelector(q).style.backgroundImage = 'url(' + i.src + ')'; } await new Promise(r => setTimeout(r, 300));`);
    await shoot(frame, name, 1280, 800, 1);
  }
  await frame.send('Page.navigate', { url: at('x', 'tile') });
  await sleep(500);
  await shoot(frame, 'tile-440x280', 440, 280, 1);
  await shoot(frame, 'tile-1400x560', 1400, 560, 1);
  // The logo for Edge, 300 x 300.
  await frame.run('document.body.innerHTML = ' + JSON.stringify(fs.readFileSync(path.join(root, '../docs/media/logo.svg'), 'utf8')) + "; document.querySelector('svg').style.cssText = 'position:fixed;inset:0;width:100vw;height:100vh'; document.body.style.background = '#fff';");
  await shoot(frame, 'logo-300', 300, 300, 1);
  parts.push('person', 'page', 'home', 'look', 'recording', 'cut', 'given', 'filled', 'shop');
} catch (e) { console.log('FAIL ' + e.stack); } finally {
  await b.close(); s.close();
  if (!process.env.KEEP) for (const n of parts) fs.rmSync(temp(n), { force: true });
  fs.rmSync(film, { force: true });
  console.log(fs.readdirSync(to).join(' '));
  process.exit(0);
}
