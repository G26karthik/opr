// Every way in which a page may take a file, and every way in which it could reach the wrong place: node test/insert.mjs [case...]
import { allowed, asking, browser, lending, serve, sleep, when } from './chrome.mjs';

// Where the file has to land without a question; null: it must not land anywhere before the page's own button is pressed.
const EXPECTED = { title: 'description', stopper: 'paste', zone: 'zone', welcome: 'editor', items: 'entry', frame: 'frame', shadow: 'shadow', field: 'f', button: 'button', label: 'label', picker: 'picker', nothing: null, drafts: null, fields: 'proof' };
const s = await serve(), ext = allowed(), b = await browser({ ext: ext.path }), wanted = process.argv.slice(2);
let failed = 0;
const check = (name, ok, seen) => { if (!ok) failed++; console.log((ok ? 'ok   ' : 'FAIL ') + name + ': ' + JSON.stringify(seen)); };
try {
  const page = await b.open(s.url + '/blank.html', 1000, 900), own = await b.open(b.url('panel.html'), 420, 900);
  const open = async name => { await page.run('globalThis.old = true'); await page.send('Page.navigate', { url: s.url + '/places.html?' + name }); await when('the page is there', () => page.run('return !globalThis.old && globalThis.ready').catch(() => false)); await page.send('Page.bringToFront'); };
  const panel = code => own.run("const { aim, askBox, giveUp, insert, leave, lendToButton } = await import('./lib/insert.js'), t = (await chrome.tabs.query({ title: 'Places' }))[0].id, f = (n = 4e6) => new File([new Uint8Array(n).fill(7)], 'a b.mp4'), wait = ms => new Promise(r => setTimeout(r, ms));" + code);
  /** A click of a person, which a script in the page cannot make. */
  const click = async what => { const [x, y] = await page.run('const r = document.querySelector(' + JSON.stringify(what) + ').getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]'); for (const type of ['mousePressed', 'mouseReleased']) await page.send('Input.dispatchMouseEvent', { type, x, y, button: 'left', clickCount: 1 }); };
  const got = () => page.run('return got'), clean = () => page.run("return !('__opr' in globalThis) && /native code/.test(HTMLInputElement.prototype.click) && !document.getAnimations().some(a => a.effect.getTiming().iterations === Infinity)");
  for (const [name, where] of Object.entries(EXPECTED)) {
    if (wanted.length && !wanted.includes(name)) continue;
    await open(name);
    const sure = await panel('return aim(t);'), how = await panel('return insert(t, f());');
    let lent = null;
    if (!how && where) {
      const waiting = panel('return lendToButton(t);');
      await lending(page);
      await click('#b');
      lent = await waiting;
    }
    await panel('await leave(t);');
    await sleep(100);
    const g = await got();
    check(name, sure && (where === null ? !g.length : g.length === 1 && g[0][0].match(where) && g[0].slice(1).join() === 'a b.mp4,video/mp4,4000000') && await clean(), { sure, how, lent, got: g });
  }
  if (!wanted.length) {
    // Two drafts, no cursor: OPR asks, and only the one that is clicked gets it.
    await open('two');
    const sure = await panel('return aim(t);'), asked = panel('return askBox(t);');
    await asking(page);
    const lines = await page.run('return document.getAnimations().length');
    await click('#a');
    const chosen = await asked, how = await panel('const how = await insert(t, f()); await leave(t); return how;');
    check('two drafts', sure === false && lines === 2 && chosen === 'chosen' && how === 'drop' && (await got()).map(g => g[0]).join() === 'a' && await clean(), { sure, lines, chosen, how, got: await got() });

    // Another conversation is opened while the copy is made.
    for (const [name, change] of [
      ['another conversation in the same text box', () => click('#other')],
      ['another address in the same page', () => page.run("history.pushState(null, '', '?chat#bob')")],
      ['the text box was replaced', () => page.run("const e = document.getElementById('e'); e.replaceWith(e.cloneNode()); drops(document.getElementById('e'), 'chat')")],
      ['the page was loaded anew', () => open('chat')],
    ]) {
      await open('chat');
      const sure = await panel('return aim(t);');
      await change();
      const how = await panel('return insert(t, f());'), none = await got(), again = panel('return askBox(t);');
      await asking(page);
      await click('#e');
      const chosen = await again, then = await panel('const how = await insert(t, f()); await leave(t); return how;');
      check(name, sure && how === 'changed' && !none.length && chosen === 'chosen' && then === 'drop' && (await got()).length === 1 && await clean(), { sure, how, none, chosen, then, got: await got() });
    }
    // Typing on in the same box is no other conversation, and the second of several parts goes where the first went.
    await open('chat');
    await panel('return aim(t);');
    await click('#e');
    await page.send('Input.insertText', { text: 'Look:' });
    const parts = await panel('const a = await insert(t, f()), b = await insert(t, f(5e6)); await leave(t); return [a, b];');
    check('typing on, and two parts', parts.join() === 'drop,drop' && (await got()).length === 2, { parts });

    // OPR has drawn on this page, as it does on a page while it records it: what is left of that may not stand in the way.
    await open('stopper');
    const after = await panel("const { overlay } = await import('./lib/onpage.js'); for (const mode of ['draw', '']) await chrome.scripting.executeScript({ target: { tabId: t }, func: overlay, args: [{ mode }] }); const sure = await aim(t), how = sure && await insert(t, f()); await leave(t); return [sure, how];");
    check('after OPR has drawn on the page', after.join() === 'true,paste' && (await got()).length === 1 && await page.run("return !!document.getElementById('__opr-sheet')"), after);

    // Another site in the same tab: OPR has no right there, and nothing is handed over.
    await open('chat');
    await panel('return aim(t);');
    const tab = await panel('return t;');
    await page.send('Page.navigate', { url: 'data:text/html,<textarea autofocus>' });
    await when('the other site is there', () => page.run("return location.protocol === 'data:' && document.readyState === 'complete'").catch(() => false));
    const gone = await own.run("return (await import('./lib/insert.js')).insert(" + tab + ", new File([new Uint8Array(9)], 'a.mp4')).then(how => how, () => 'refused');");
    check('another site', gone === 'refused', { gone });

    // Cancelled, then handed again: the first one's end must not take the second one's file away.
    await page.send('Page.navigate', { url: s.url + '/places.html?button' });
    await when('the page is there', () => page.run("return !!document.getElementById('b') && globalThis.ready").catch(() => false));
    const seen = await panel('await aim(t); await insert(t, f(1000)); const first = lendToButton(t); await wait(200); await giveUp(t); await leave(t); const a = await first; await aim(t); await insert(t, f(2000)); globalThis.second = lendToButton(t); return a;');
    await lending(page);
    // A script that opens a file window by itself gets nothing.
    await page.run("const i = document.createElement('input'); i.type = 'file'; i.onchange = () => got.push(['WRONG']); i.click();", false);
    await click('#b');
    const b2 = await own.run('return globalThis.second'), g = await got();
    check('cancelled and handed again', seen === null && b2 === 'button' && g.length === 1 && g[0][3] === 2000, { seen, b2, got: g });
  }
} catch (e) { failed++; console.log('FAIL ' + e.stack); } finally { await b.close(); s.close(); ext.remove(); process.exit(failed ? 1 : 0); }
