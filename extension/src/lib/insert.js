// Puts a finished recording into the page being written: first as if it had been dropped on the text box, then pasted, then through the
// page's own file field. The page's uploader takes it from there. Needs the click on OPR's button (activeTab), no access to other pages.

const STEP = 3 << 20;

async function base64(bytes) {
  let s = '';
  for (let i = 0; i < bytes.length; i += 32768) s += String.fromCharCode(...bytes.subarray(i, i + 32768));
  return btoa(s);
}

/** Runs in the page. */
function hand(name) {
  const file = new File(globalThis.__opr, name, { type: 'video/mp4' });
  delete globalThis.__opr;
  const seen = e => { const r = e.getBoundingClientRect(); return r.width > 40 && r.height > 12 && getComputedStyle(e).visibility !== 'hidden'; };
  let target = document.activeElement;
  while (target?.shadowRoot?.activeElement) target = target.shadowRoot.activeElement;
  const writable = e => e && (e.isContentEditable || e.tagName === 'TEXTAREA' || e.tagName === 'INPUT');
  if (!writable(target)) {
    // Nothing is being written in: the largest text box in sight.
    const boxes = [...document.querySelectorAll('textarea, [contenteditable=""], [contenteditable=true], [role=textbox]')].filter(seen), area = e => e.clientWidth * e.clientHeight;
    target = boxes.sort((a, b) => area(b) - area(a))[0] ?? document.body;
  }
  const load = () => { const d = new DataTransfer(); d.items.add(file); return d; };
  const r = target.getBoundingClientRect(), at = { bubbles: true, cancelable: true, composed: true, clientX: r.x + Math.min(20, r.width / 2), clientY: r.y + Math.min(12, r.height / 2) };
  const drag = type => !target.dispatchEvent(new DragEvent(type, { ...at, dataTransfer: load() }));
  drag('dragenter');
  drag('dragover');
  if (drag('drop')) return 'drop';
  drag('dragleave');
  if (!target.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, composed: true, clipboardData: load() }))) return 'paste';
  const takes = i => !i.disabled && (!i.accept || /video|mp4|\*\/\*/.test(i.accept));
  const field = [...(target.closest('form')?.querySelectorAll('input[type=file]') ?? []), ...document.querySelectorAll('input[type=file]')].find(takes);
  if (!field) return null;
  field.files = load().files;
  for (const type of ['input', 'change']) field.dispatchEvent(new Event(type, { bubbles: true }));
  return 'field';
}

/** Resolves to how the page took the file ('drop', 'paste', 'field') or null when nothing in it wanted a file. */
export async function insert(tabId, file, onProgress = () => {}) {
  const run = (func, ...args) => chrome.scripting.executeScript({ target: { tabId }, func, args }).then(r => r[0]?.result);
  await run(() => { globalThis.__opr = []; });
  for (let at = 0; at < file.size; at += STEP) {
    await run(part => { globalThis.__opr.push(Uint8Array.from(atob(part), c => c.charCodeAt(0))); }, await base64(new Uint8Array(await file.slice(at, at + STEP).arrayBuffer())));
    onProgress(Math.min(1, (at + STEP) / file.size));
  }
  return run(hand, file.name);
}
