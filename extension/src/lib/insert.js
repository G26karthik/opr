// Puts a finished recording into the page being written: as if it had been dropped on the text box, then pasted, then through the file field
// beside it. When none of these works, the page's own attach button does. The page's uploader takes it from there. Needs the click on OPR's
// button (activeTab), and reaches no other page.
//
// One recording has one destination. It is settled when the button is pressed, before a copy is made, and looked at again in the moment of
// handing over. Where it is not clear, or the page has moved on meanwhile, the user clicks the text box. OPR never tries a second one.

const STEP = 3 << 20;

async function base64(bytes) {
  let s = '';
  for (let i = 0; i < bytes.length; i += 32768) s += String.fromCharCode(...bytes.subarray(i, i + 32768));
  return btoa(s);
}

/** Runs in the page, and stays there as globalThis.__opr until the recording is handed over, or for two minutes. */
function tools() {
  globalThis.__opr?.end();
  let target = null, near = null, seen = '', moved = false, parts = [], file, life, unwait = () => {};
  const writable = e => !!e && (e.isContentEditable || e.tagName === 'TEXTAREA' && !e.readOnly && !e.disabled);
  const host = e => { while (e.isContentEditable && e.parentElement?.isContentEditable) e = e.parentElement; return e; };
  const visible = e => { const r = e.getBoundingClientRect(); return r.width > 40 && r.height > 12 && getComputedStyle(e).visibility !== 'hidden'; };
  const inner = e => { try { return e.shadowRoot ?? (e.tagName === 'IFRAME' ? e.contentDocument : null); } catch { return null; } };
  const all = (what, root = document) => [...root.querySelectorAll('*')].flatMap(e => [...(e.matches(what) ? [e] : []), ...(inner(e) ? all(what, inner(e)) : [])]);
  const group = e => e?.closest?.('form, dialog, [role=dialog]') ?? null;
  const area = e => e.clientWidth * e.clientHeight;
  /** What the text box and the page say about where a text goes. */
  const words = () => [location.href, ...['aria-label', 'aria-placeholder', 'placeholder', 'data-placeholder'].map(a => target.getAttribute(a))].join('\n');

  function boxes() {
    const found = [...new Set(all('textarea, [contenteditable=""], [contenteditable=true], [contenteditable=plaintext-only], [role=textbox]:not(input)').filter(e => visible(e) && (writable(e) || e.role === 'textbox')).map(host))];
    // What lies under an open window is not being written in.
    const open = found.filter(e => { const r = e.getBoundingClientRect(), p = e.getRootNode().elementFromPoint(r.x + r.width / 2, r.y + r.height / 2); return !p || p.contains(e) || e.contains(p); });
    return (open.length ? open : found).filter((e, _, l) => !l.some(o => o !== e && o.contains(e)));
  }
  const fields = root => all('input[type=file]').filter(i => !i.disabled && !i.webkitdirectory && (!i.accept || /video|mp4|\*\/\*/.test(i.accept)) && (!root || root.contains(i)));
  /** The only one, or the only one that asks for videos. */
  const one = l => { if (l.length > 1) l = l.filter(i => i.accept); return l.length === 1 ? l[0] : null; };

  const inside = e => { const p = e.composedPath(); return p.includes(near ?? target) || p.includes(target); };
  const watch = e => { if (e.isTrusted && target && !inside(e)) moved = true; };
  for (const type of ['pointerdown', 'keydown']) addEventListener(type, watch, true);
  const settle = e => { target = e; near = group(e); moved = false; seen = words(); return true; };
  const same = () => target.isConnected && !moved && words() === seen;

  const stay = () => { clearTimeout(life); life = setTimeout(end, 120000); };
  function end() {
    clearTimeout(life);
    unwait();
    for (const type of ['pointerdown', 'keydown']) removeEventListener(type, watch, true);
    parts = file = null;
    if (globalThis.__opr === own) delete globalThis.__opr;
  }
  /** Something that goes on until it is answered, given up, or replaced. */
  const wait = begin => new Promise(done => { unwait(); let undo; const timer = setTimeout(() => unwait(), 90000); unwait = how => { clearTimeout(timer); unwait = () => {}; undo?.(); done(how ?? null); }; undo = begin(how => unwait(how)); });

  /** Settles the destination where it is clear: the box with the cursor, the one beside the cursor, or the only one. */
  function aim() {
    let active = document.activeElement;
    for (let next; (next = inner(active ?? document)?.activeElement); ) active = next;
    if (writable(active)) return settle(host(active));
    // Someone writes in a frame of another site, which OPR cannot look into.
    if (active?.tagName === 'IFRAME' && !inner(active) && boxes().length) return false;
    const around = group(active), found = boxes(), beside = around ? found.filter(e => around.contains(e)) : [];
    if (around && !beside.length && one(fields(around))) return settle(active);
    let left = (beside.length ? beside : found).sort((a, b) => area(b) - area(a));
    // Several boxes of one form belong to one message; its text is by far the largest.
    if (left.length > 1 && group(left[0]) && left.every(e => group(e) === group(left[0])) && area(left[0]) >= 2 * area(left[1])) left = [left[0]];
    return left.length < 2 && settle(left[0] ?? document.body);
  }

  /** Outlines the text boxes and waits for a click into one. Without any, it says so by 'none', and the attach button is left. */
  function ask() {
    const found = boxes();
    target = near = null;
    parts = [];
    if (!found.length) return 'none';
    return wait(done => {
      const lines = found.map(e => e.animate([{ outline: '3px solid #2f7df6', outlineOffset: '2px' }, { outline: '3px solid #2f7df6', outlineOffset: '2px' }], { duration: 1000, iterations: Infinity }));
      const roots = [globalThis, ...all('iframe').map(inner).filter(Boolean)];
      const click = e => { const box = e.isTrusted && e.composedPath().find(writable); if (box) { settle(host(box)); done('chosen'); } };
      for (const r of roots) r.addEventListener('click', click, true);
      return () => { for (const l of lines) l.cancel(); for (const r of roots) r.removeEventListener('click', click, true); };
    });
  }

  function add(part) { if (target && !same()) return false; stay(); parts.push(Uint8Array.from(atob(part), c => c.charCodeAt(0))); return true; }

  /** Resolves to how the page took the file; null when it did not, 'changed' when it is no longer the page that was meant. */
  async function hand(name) {
    file = new File(parts, name, { type: 'video/mp4' });
    parts = [];
    if (!target) return null;
    if (!same()) return 'changed';
    let read = false;
    // A page may stop every drop only so that the browser does not open the file. It has taken the file when it also looked at it.
    const load = () => {
      const d = new DataTransfer(), given = file;
      d.items.add(given);
      // Many pages ask every item whether it is a folder. One that a script has made has no answer to that, and would be refused.
      const [item] = d.items, entry = { isFile: true, isDirectory: false, name, fullPath: '/' + name, filesystem: null, file: yes => { setTimeout(yes, 0, given); } };
      Object.defineProperty(item, 'webkitGetAsEntry', { value: () => entry });
      Object.defineProperty(item, 'getAsFileSystemHandle', { value: async () => ({ kind: 'file', name, getFile: async () => given }) });
      for (const [k, v] of [['files', d.files], ['items', [item]]]) Object.defineProperty(d, k, { get() { read = true; return v; } });
      return d;
    };
    const taken = (on, event) => { read = false; return !on.dispatchEvent(event) && read; };
    target.scrollIntoView?.({ block: 'nearest' });
    const root = target.getRootNode(), r = target.getBoundingClientRect(), within = (v, most) => Math.min(Math.max(v, 1), most - 1);
    const at = { bubbles: true, cancelable: true, composed: true, clientX: within(r.x + r.width / 2, innerWidth), clientY: within(r.y + r.height / 2, innerHeight) };
    const drag = (type, on = target) => on.dispatchEvent(new DragEvent(type, { ...at, dataTransfer: load() }));
    const above = () => root.elementFromPoint(at.clientX, at.clientY), before = above();
    drag('dragenter');
    drag('dragover');
    // Some pages lay their drop zone over the box only now. What lay there before is something else, such as a welcome.
    await new Promise(r => setTimeout(r, 150));
    if (!same()) { drag('dragleave'); return 'changed'; }
    const top = above(), over = top && top !== before && !top.contains(target) && !target.contains(top) ? top : target;
    if (over !== target) { drag('dragenter', over); drag('dragover', over); }
    // Where it went can be seen in the page for a moment.
    const show = how => { if (target !== document.body) target.animate([{ outline: '3px solid #2f7df6', outlineOffset: '2px' }, { outline: '3px solid #2f7df600', outlineOffset: '2px' }], { duration: 1200, easing: 'ease-in' }); seen = words(); return how; };
    if (taken(over, new DragEvent('drop', { ...at, dataTransfer: load() }))) return show('drop');
    drag('dragleave', over);
    if (taken(target, new ClipboardEvent('paste', { bubbles: true, cancelable: true, composed: true, clipboardData: load() }))) return show('paste');
    // The file field of the same form is meant for this text. Any other only when the page has a single text, and the field takes videos or several files.
    const mine = near ? fields(near) : [], field = mine.length ? one(mine) : boxes().length < 2 ? one(fields().filter(i => i.accept || i.multiple)) : null;
    if (!field) return null;
    field.files = load().files;
    for (const type of ['input', 'change']) field.dispatchEvent(new Event(type, { bubbles: true }));
    return show('field');
  }

  /** Whatever the user makes open a file window next gets the recording instead. */
  const lend = () => wait(done => {
    stay();
    const given = file, proto = HTMLInputElement.prototype, { click, showPicker } = proto, open = globalThis.showOpenFilePicker;
    // Only a file window that a person opens gets the recording. The press in OPR's panel counts as one for Chrome, so it is not asked.
    let pressed = -Infinity;
    const press = e => { if (e.isTrusted) pressed = performance.now(); }, meant = () => performance.now() - pressed < 5000, PRESSES = ['pointerdown', 'keydown', 'click'];
    for (const type of PRESSES) addEventListener(type, press, true);
    const fits = i => meant() && i.type === 'file' && !i.webkitdirectory && (!i.accept || /video|mp4|\*\/\*/.test(i.accept));
    const end = () => { if (target) { moved = false; seen = words(); } done('button'); };
    const give = i => {
      const d = new DataTransfer();
      d.items.add(given);
      i.files = d.files;
      for (const type of ['input', 'change']) i.dispatchEvent(new Event(type, { bubbles: true }));
      end();
    };
    const caught = e => { const i = e.composedPath()[0]; if (i.tagName === 'INPUT' && fits(i)) { e.preventDefault(); give(i); } };
    proto.click = function () { return fits(this) ? give(this) : click.call(this); };
    proto.showPicker = function () { return fits(this) ? give(this) : showPicker.call(this); };
    if (open) globalThis.showOpenFilePicker = async o => { if (!meant()) return open(o); end(); return [{ kind: 'file', name: given.name, getFile: async () => given, isSameEntry: async () => false, queryPermission: async () => 'granted', requestPermission: async () => 'granted' }]; };
    addEventListener('click', caught, true);
    return () => {
      proto.click = click;
      proto.showPicker = showPicker;
      if (open) globalThis.showOpenFilePicker = open;
      removeEventListener('click', caught, true);
      for (const type of PRESSES) removeEventListener(type, press, true);
    };
  });

  const own = globalThis.__opr = { aim, ask, add, hand, lend, stop: () => unwait(), end };
}

// In the page's own world, because only there OPR can see whether the page looked at the file.
const run = (tabId, func, ...args) => chrome.scripting.executeScript({ target: { tabId }, world: 'MAIN', func, args }).then(r => r[0]?.result);
/** 'lost' when the page was loaded anew since aim(). */
const call = (tabId, what, ...args) => run(tabId, (what, args) => globalThis.__opr ? globalThis.__opr[what](...args) : 'lost', what, args);

/** Settles where in the page the recording goes. False: the user has to say it, see askBox(). Rejects where no extension may work. */
export async function aim(tabId) {
  await run(tabId, tools);
  return call(tabId, 'aim');
}

/** Waits for a click into a text box: 'chosen', 'none' when the page has no text box, null when nobody clicked. */
export async function askBox(tabId) {
  if (!await run(tabId, () => !!globalThis.__opr)) await run(tabId, tools);
  return call(tabId, 'ask').catch(() => null);
}

/** Resolves to how the page took the file ('drop', 'paste', 'field'), null when it wanted none, 'changed' when the user has to say again where. */
export async function insert(tabId, file, onProgress = () => {}) {
  for (let at = 0; at < file.size; at += STEP) {
    if (await call(tabId, 'add', await base64(new Uint8Array(await file.slice(at, at + STEP).arrayBuffer()))) !== true) return 'changed';
    onProgress(Math.min(1, (at + STEP) / file.size));
  }
  const how = await call(tabId, 'hand', file.name);
  return how === 'lost' ? 'changed' : how;
}

/** After insert() found nothing: the next press on the page's own attach button gets the file. Resolves to 'button' or null. */
export const lendToButton = tabId => call(tabId, 'lend').then(how => how === 'button' ? how : null);
/** Gives up askBox() or lendToButton(). */
export const giveUp = tabId => call(tabId, 'stop').catch(() => {});
/** Takes everything of OPR out of the page again. */
export const leave = tabId => call(tabId, 'end').catch(() => {});
