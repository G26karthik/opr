// Puts a finished recording into the page being written: as if it had been dropped on the text box, then pasted, then through the page's own
// file field. When none of these works, the page's own attach button does. The page's uploader takes it from there. Needs the click on OPR's
// button (activeTab), and reaches no other page.

const STEP = 3 << 20;

async function base64(bytes) {
  let s = '';
  for (let i = 0; i < bytes.length; i += 32768) s += String.fromCharCode(...bytes.subarray(i, i + 32768));
  return btoa(s);
}

/** Runs in the page. Resolves to how the page took the file, or null. */
async function hand(name) {
  const file = globalThis.__opr.file = new File(globalThis.__opr.parts, name, { type: 'video/mp4' });
  let read = false;
  // A page may stop every drop only so that the browser does not open the file. It has taken the file when it also looked at it.
  const load = () => {
    const d = new DataTransfer();
    d.items.add(file);
    // Many pages ask every item whether it is a folder. One that a script has made has no answer to that, and would be refused.
    const [item] = d.items, entry = { isFile: true, isDirectory: false, name, fullPath: '/' + name, filesystem: null, file: yes => { setTimeout(yes, 0, file); } };
    Object.defineProperty(item, 'webkitGetAsEntry', { value: () => entry });
    Object.defineProperty(item, 'getAsFileSystemHandle', { value: async () => ({ kind: 'file', name, getFile: async () => file }) });
    for (const [k, v] of [['files', d.files], ['items', [item]]]) Object.defineProperty(d, k, { get() { read = true; return v; } });
    return d;
  };
  const taken = (target, event) => { read = false; return !target.dispatchEvent(event) && read; };

  let active = document.activeElement;
  for (let inner; (inner = active?.shadowRoot?.activeElement ?? active?.contentDocument?.activeElement); ) active = inner;
  const writable = e => e && (e.isContentEditable || e.tagName === 'TEXTAREA');
  const visible = e => { const r = e.getBoundingClientRect(); return r.width > 40 && r.height > 12 && getComputedStyle(e).visibility !== 'hidden'; };
  const all = (what, root = document) => [...root.querySelectorAll('*')].flatMap(e => [...(e.matches(what) ? [e] : []), ...(e.shadowRoot ? all(what, e.shadowRoot) : [])]);
  const around = active?.closest?.('form, dialog, [role=dialog]');
  let targets = [active];
  // The title field of an issue has the cursor when the page opens, but takes no file: then the text box next to it, or the largest one.
  if (!writable(active)) {
    const rank = e => (around?.contains(e) ? 1e9 : 0) + e.clientWidth * e.clientHeight;
    targets = all('textarea, [contenteditable=""], [contenteditable=true], [contenteditable=plaintext-only], [role=textbox]').filter(visible).sort((a, b) => rank(b) - rank(a)).slice(0, 3);
    targets.push(active ?? document.body);
  }
  for (const target of targets) {
    target.scrollIntoView?.({ block: 'nearest' });
    const root = target.getRootNode(), r = target.getBoundingClientRect(), inside = (v, most) => Math.min(Math.max(v, 1), most - 1);
    const at = { bubbles: true, cancelable: true, composed: true, clientX: inside(r.x + r.width / 2, innerWidth), clientY: inside(r.y + r.height / 2, innerHeight) };
    const drag = (type, on = target) => on.dispatchEvent(new DragEvent(type, { ...at, dataTransfer: load() }));
    const above = () => root.elementFromPoint(at.clientX, at.clientY), before = above();
    drag('dragenter');
    drag('dragover');
    // Some pages lay their drop zone over the box only now. What lay there before is something else, such as a welcome.
    await new Promise(r => setTimeout(r, 150));
    const top = above(), over = top && top !== before && !top.contains(target) && !target.contains(top) ? top : target;
    if (over !== target) { drag('dragenter', over); drag('dragover', over); }
    if (taken(over, new DragEvent('drop', { ...at, dataTransfer: load() }))) return 'drop';
    drag('dragleave', over);
    if (taken(target, new ClipboardEvent('paste', { bubbles: true, cancelable: true, composed: true, clipboardData: load() }))) return 'paste';
  }
  // A file field beside the text is meant for it. Elsewhere on the page it has to say that it takes videos, or several files of any kind.
  const near = around ?? targets[0]?.closest('form, dialog, [role=dialog]'), video = i => /video|mp4|\*\/\*/.test(i.accept);
  const field = all('input[type=file]').filter(i => !i.disabled && !i.webkitdirectory).filter(i => video(i) || !i.accept && (near?.contains(i) || i.multiple)).sort((a, b) => !!near?.contains(b) - !!near?.contains(a))[0];
  if (!field) return null;
  field.files = load().files;
  for (const type of ['input', 'change']) field.dispatchEvent(new Event(type, { bubbles: true }));
  return 'field';
}

/** Runs in the page: whatever would open a file window next gets the recording instead. Resolves to 'button', or null after `ms`. */
function lend(ms) {
  const { file } = globalThis.__opr, proto = HTMLInputElement.prototype, { click, showPicker } = proto, open = globalThis.showOpenFilePicker;
  return new Promise(done => {
    let timer;
    const end = how => {
      clearTimeout(timer);
      proto.click = click;
      proto.showPicker = showPicker;
      if (open) globalThis.showOpenFilePicker = open;
      removeEventListener('click', caught, true);
      delete globalThis.__opr;
      done(how);
    };
    const fits = i => i.type === 'file' && !i.webkitdirectory && (!i.accept || /video|mp4|\*\/\*/.test(i.accept));
    const give = i => {
      const d = new DataTransfer();
      d.items.add(file);
      i.files = d.files;
      for (const type of ['input', 'change']) i.dispatchEvent(new Event(type, { bubbles: true }));
      end('button');
    };
    const caught = e => { const i = e.composedPath()[0]; if (i.tagName === 'INPUT' && fits(i)) { e.preventDefault(); give(i); } };
    proto.click = function () { return fits(this) ? give(this) : click.call(this); };
    proto.showPicker = function () { return fits(this) ? give(this) : showPicker.call(this); };
    if (open) globalThis.showOpenFilePicker = async () => { end('button'); return [{ kind: 'file', name: file.name, getFile: async () => file, isSameEntry: async () => false, queryPermission: async () => 'granted', requestPermission: async () => 'granted' }]; };
    addEventListener('click', caught, true);
    globalThis.__opr.end = end;
    timer = setTimeout(end, ms, null);
  });
}

// In the page's own world, because only there OPR can see whether the page looked at the file.
const run = (tabId, func, ...args) => chrome.scripting.executeScript({ target: { tabId }, world: 'MAIN', func, args }).then(r => r[0]?.result);

/** Resolves to how the page took the file ('drop', 'paste', 'field') or null when nothing in it wanted a file. */
export async function insert(tabId, file, onProgress = () => {}) {
  await run(tabId, () => { globalThis.__opr?.end?.(null); globalThis.__opr = { parts: [] }; });
  for (let at = 0; at < file.size; at += STEP) {
    await run(tabId, part => { globalThis.__opr.parts.push(Uint8Array.from(atob(part), c => c.charCodeAt(0))); }, await base64(new Uint8Array(await file.slice(at, at + STEP).arrayBuffer())));
    onProgress(Math.min(1, (at + STEP) / file.size));
  }
  const how = await run(tabId, hand, file.name);
  if (how) await run(tabId, () => { delete globalThis.__opr; });
  return how;
}

/** After insert() found nothing: the next press on the page's own attach button gets the file. Resolves to 'button' or null. */
export const lendToButton = (tabId, ms = 90000) => run(tabId, lend, ms);
export const lendNoMore = tabId => run(tabId, () => globalThis.__opr?.end?.(null)).catch(() => {});
