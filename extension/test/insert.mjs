// Every way in which a page may take a file, against the code that hands it over: node test/insert.mjs [case...]
import { allowed, browser, serve, sleep } from './chrome.mjs';

const EXPECTED = { title: 'description', stopper: 'paste', zone: 'zone', welcome: 'editor', items: 'entry', frame: 'frame', shadow: 'shadow', field: 'f', button: 'button', label: 'label', picker: 'picker', nothing: null };
const s = await serve(), ext = allowed(), b = await browser({ ext: ext.path }), wanted = process.argv.slice(2);
let failed = 0;
try {
  const page = await b.open(s.url + '/blank.html', 1000, 800), own = await b.open(b.url('panel.html'), 420, 900);
  for (const [name, where] of Object.entries(EXPECTED)) {
    if (wanted.length && !wanted.includes(name)) continue;
    await page.send('Page.navigate', { url: s.url + '/places.html?' + name });
    await sleep(400);
    for (let i = 0; i < 50 && !(await page.run('return globalThis.ready')); i++) await sleep(50);
    const code = `const { insert, lendToButton } = await import('./lib/insert.js'), [t] = await chrome.tabs.query({ title: 'Places' });`;
    const how = await own.run(code + "globalThis.t = t.id; return insert(t.id, new File([new Uint8Array(4e6).fill(7)], 'a b.mp4'));");
    let lent = null;
    if (!how) {
      const waiting = own.run(code + 'return lendToButton(t.id, 1500);');
      await sleep(300);
      await page.run("document.getElementById('b')?.click()");
      lent = await waiting;
    }
    await sleep(100);
    const got = await page.run('return got'), clean = await page.run("return !('__opr' in globalThis) && /native code/.test(HTMLInputElement.prototype.click)");
    const ok = (where === null ? !got.length : got.length === 1 && got[0][0].match(where) && got[0].slice(1).join() === 'a b.mp4,video/mp4,4000000') && clean;
    if (!ok) failed++;
    console.log((ok ? 'ok   ' : 'FAIL ') + name + ': ' + JSON.stringify({ how, lent, got, clean }));
  }
  // Cancelled, then handed again: the first one's end must not take the second one's file away.
  if (!wanted.length) {
    await page.send('Page.navigate', { url: s.url + '/places.html?button' });
    await sleep(600);
    const code = "const { insert, lendToButton, lendNoMore } = await import('./lib/insert.js'), [t] = await chrome.tabs.query({ title: 'Places' }), f = n => new File([new Uint8Array(n)], n + '.mp4'), wait = ms => new Promise(r => setTimeout(r, ms));";
    const seen = await own.run(code + "await insert(t.id, f(1000)); const first = lendToButton(t.id, 1200); await wait(200); await lendNoMore(t.id); const a = await first; await insert(t.id, f(2000)); const second = lendToButton(t.id, 4000); await wait(1500); globalThis.second = second; return a;");
    await page.run("document.getElementById('b').click()");
    const b2 = await own.run('return globalThis.second'), got = await page.run('return got'), ok = seen === null && b2 === 'button' && got.length === 1 && got[0][3] === 2000;
    if (!ok) failed++;
    console.log((ok ? 'ok   ' : 'FAIL ') + 'cancelled and handed again: ' + JSON.stringify({ seen, b2, got }));
  }
} catch (e) { failed++; console.log('FAIL ' + e.stack); } finally { await b.close(); s.close(); ext.remove(); process.exit(failed ? 1 : 0); }
