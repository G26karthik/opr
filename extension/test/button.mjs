// The way of a user, with the extension as it ships and no extra rights: the toolbar button opens the panel and lets OPR reach this one page;
// pressed again it stops the recording; the file then goes into that page and into no other.   node test/button.mjs
import { browser, serve, sleep, when } from './chrome.mjs';
const s = await serve(), b = await browser();
let failed = 0;
const check = (what, ok, seen) => { if (!ok) failed++; console.log((ok ? 'ok   ' : 'FAIL ') + what + (seen === undefined ? '' : ': ' + JSON.stringify(seen))); };
try {
  await b.open(s.url + '/scene.html?s=app');
  const page = await b.open(s.url + '/composers.html', 1200, 900);
  await when('the page is there', () => page.run("return !!document.getElementById('drop') && !!globalThis.got"));
  await page.run("document.getElementById('drop').focus()");
  const press = async () => {
    const tab = (await b.targets()).filter(t => t.type === 'tab').find(t => t.url === s.url + '/composers.html');
    await b.send('Extensions.triggerAction', { id: b.extension, targetId: tab.targetId });
  };
  await press();
  const p = await b.find(t => t.url.endsWith('panel.html?side'));
  const words = () => p.run('return document.body.innerText.replace(/\\s+/g, " ")');
  const until = async (text, ms = 15000) => { for (const end = Date.now() + ms; ;) { const w = await words(); if (w.includes(text)) return w; if (Date.now() > end) throw new Error('no "' + text + '" in: ' + w); await sleep(50); } };
  await until('Record');
  check('the page beside the panel is shown in it', await when('a picture of the page', () => p.run("return !!document.querySelector('.stage > img')")));
  await p.run("document.querySelector('.record').click()");
  await until('Stop', 60000); // a silent hardware encoder is given 12 s
  await when('three seconds', () => p.run("return document.querySelector('.clock').textContent >= '0:03'"));
  const t = Date.now();
  await press();
  const w = await until('Put into');
  check('the button stops the recording', w.includes('0:0'), { ms: Date.now() - t, w });
  await p.run("[...document.querySelectorAll('button')].find(b => b.innerText.includes('Put into')).click()");
  for (let i = 0; i < 100 && !(await page.run('return got.length')); i++) await sleep(50);
  check('the page got the file', (await page.run('return got.length')) === 1, { ...(await page.run('return got[0]')), msAfterStop: Date.now() - t });
  // Another page, on which the button was not pressed.
  const other = await b.attach((await b.send('Target.createTarget', { url: s.url + '/composers.html?other' })).targetId);
  check('on another page OPR asks for the click', !!await until("click OPR's button in the toolbar there"));
  await when('the other page is there', () => other.run('return !!globalThis.got'));
  await p.run("[...document.querySelectorAll('button')].find(b => b.innerText.includes('Put into')).click()");
  await sleep(600);
  check('and does not reach it before', !(await other.run('return got.length')));
} catch (e) { failed++; console.log('FAIL ' + e.stack); } finally { await b.close(); s.close(); process.exit(failed ? 1 : 0); }
