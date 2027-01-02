// What OPR does to the page that is being recorded, on the user's word: rings where they click, lines they draw, parts they hide. The picture of a
// tab holds all of it. Reaches only a page on which OPR's button was clicked (activeTab). Nothing is stored or sent; what stood in a hidden part is
// remembered in that page alone, to hide it again where the page shows it next.

/** Goes into the page with the origin "user": its !important is above everything the page can say, animations too.
 * One grey whatever lies under it, as what is only blurred can be made out. Two ways at once: everything inside is painted over, and the result loses all contrast. */
export const COVER = `
[data-opr-hidden], [data-opr-hidden] * { background: #808080 !important; color: transparent !important; -webkit-text-fill-color: transparent !important; text-shadow: none !important; fill: transparent !important; stroke: transparent !important;
  transition: none !important; view-transition-name: none !important; }
[data-opr-hidden] { filter: contrast(0) !important; clip-path: inset(0) !important; border-radius: 0 !important; }
[data-opr-hidden=inline] { display: inline-block !important; }
[data-opr-hidden] :is(:popover-open, :modal, :fullscreen) { visibility: hidden !important; }`;

/** Runs in the page, so it uses nothing from outside itself. want: { mode: 'draw' | 'hide' | null, rings, clear, hold, seal }.
 *
 * What the user hides stays hidden when the page draws it anew. Nobody can tell in general what has taken the place of what, so in doubt more is hidden:
 * whatever is put where a hidden part was taken out, what is put beside one in its likeness, and the same words elsewhere. A page is changed before it is
 * painted, and so is this. While something is hidden the seal is shown (lib/seal.js). `hold`: after a page was loaded anew it waits until the user is done. */
export function overlay(want) {
  const o = globalThis.__oprPage ??= (() => {
    const sheet = document.createElement('div'), canvas = document.createElement('canvas'), pen = canvas.getContext('2d'), marks = [], RING = 500, LINE = 4000;
    const o = { mode: null, rings: false };
    canvas.id = '__opr';
    // Only there while there is something on it: an empty one over a page that is being captured has been seen to turn white.
    canvas.style.cssText = 'display:none;width:100%;height:100%';
    sheet.id = '__opr-sheet';
    sheet.popover = 'manual';
    sheet.setAttribute('aria-hidden', 'true');
    sheet.append(canvas);
    let beat = null, line = null, under = null, outline = '';
    const frame = () => {
      const now = performance.now(), k = devicePixelRatio, w = Math.round(innerWidth * k), h = Math.round(innerHeight * k);
      if (canvas.width !== w || canvas.height !== h) { canvas.width = w; canvas.height = h; }
      pen.setTransform(k, 0, 0, k, 0, 0);
      pen.clearRect(0, 0, innerWidth, innerHeight);
      for (let i = marks.length - 1; i >= 0; i--) {
        const m = marks[i], age = m === line ? 0 : now - m.at, life = m.ring ? RING : LINE;
        if (age > life) { marks.splice(i, 1); continue; }
        pen.globalAlpha = m.ring ? 1 - age / life : Math.min(1, (life - age) / 600);
        pen.beginPath();
        if (m.ring) pen.arc(m.x, m.y, 8 + 22 * age / life, 0, 7);
        else for (const [x, y] of m.points) pen.lineTo(x, y);
        // Seen on light pages and dark ones.
        pen.lineCap = pen.lineJoin = 'round';
        for (const [ink, width] of [['#fff', 7], ['#d32a30', 4]]) { pen.strokeStyle = ink; pen.lineWidth = width; pen.stroke(); }
      }
      canvas.style.display = marks.length ? 'block' : 'none';
      beat = marks.length ? requestAnimationFrame(frame) : null;
    };
    // shortcut: the top page only; inside an embedded frame nothing rings or draws, and the frame is hidden as a whole.
    // The top layer lies over dialogs and full-screen players; shown anew, it lies over those that opened since.
    const raise = () => {
      if (!sheet.isConnected) document.documentElement.append(sheet);
      try { sheet.hidePopover(); sheet.showPopover(); } catch {}
      beat ??= requestAnimationFrame(frame);
    };
    const HIDE = 'data-opr-hidden', NEVER = /^(SCRIPT|STYLE|LINK|META|HEAD|TITLE|TEMPLATE|NOSCRIPT)$/;
    const hidden = new Map(), places = new Map(); // hidden elements, and where some were taken out; each with the nodes that were above it
    const words = new Set(); // what stood in hidden parts and nowhere else in sight
    let beside = new WeakSet(), watched = new WeakSet(), hold = false, unsure = false, wider = false, said = '[0,false,false,false]';
    const up = n => n.parentNode ?? n.host ?? null, above = n => { const all = []; while ((n = up(n))) all.push(n); return all; };
    const over = n => { for (; n; n = up(n)) if (hidden.has(n)) return n; return null; };
    const count = () => hidden.size + (hidden.size ? 0 : places.size), sealed = () => count() > 0 && !hold && !unsure;
    const watch = root => { if (!watched.has(root)) { watched.add(root); observer.observe(root, { childList: true, subtree: true, characterData: true, attributeFilter: [HIDE, 'open'] }); } };
    const mark = el => {
      if (getComputedStyle(el).display === 'inline') el.setAttribute(HIDE, 'inline'); else el.setAttribute(HIDE, '');
      if (!getComputedStyle(el).filter.includes('contrast(0)')) unsure = true;
    };
    const cover = n => {
      while (n && n.nodeType !== 1) n = up(n);
      n ??= document.documentElement;
      while (n.ownerSVGElement) n = n.ownerSVGElement;
      if (over(n)) return;
      hidden.set(n, above(n));
      mark(n);
      for (const root of hidden.get(n)) if (root.host) watch(root);
      watch(document);
    };
    const texts = root => { const all = [], w = document.createTreeWalker(root, 4); while (w.nextNode()) if (!NEVER.test(up(w.currentNode).tagName)) all.push(w.currentNode); return all; };
    const wordsOf = el => [...new Set([...texts(el).map(t => t.data), el.value].map(t => typeof t === 'string' ? t.trim() : '').filter(t => t.length > 3))];
    /** What the user clicked. Its words are hidden where they turn up later, and where they stand unseen now, as in the same menu for a narrow window; not what stands in sight elsewhere, as "Edit" in every row. */
    const pick = el => {
      const mine = wordsOf(el).slice(0, 200);
      cover(el);
      const rest = texts(document).filter(t => !over(t));
      for (const w of mine) {
        const others = rest.filter(t => t.data.includes(w));
        if (others.some(t => up(t).checkVisibility?.({ opacityProperty: true, visibilityProperty: true }))) continue;
        words.add(w);
        others.forEach(cover);
      }
    };
    const show1 = el => { for (const w of wordsOf(el)) words.delete(w); places.delete(up(el)); hidden.delete(el); el.removeAttribute(HIDE); };
    /** The smallest elements in which the word stands, also when it is made of several. */
    const spots = (n, w) => { const inner = [...n.children].filter(c => c.textContent.includes(w)); return inner.length ? inner.flatMap(c => spots(c, w)) : NEVER.test(n.tagName) ? [] : [n]; };
    /** Put beside a hidden part, or beside something that holds one and built like it: what fades from one to the other has both for a while. */
    const twin = n => [n.previousElementSibling, n.nextElementSibling].some(s => {
      if (!s || s.tagName !== n.tagName) return false;
      if (hidden.has(s)) return !beside.has(s);
      for (const [el, was] of hidden) {
        const i = was.indexOf(s);
        if (i >= 0 && n.querySelector(':scope > ' + [el, ...was.slice(0, i)].map(x => x.localName ? CSS.escape(x.localName) : '*').reverse().join(' > '))) return true;
      }
      return false;
    });
    const follow = records => {
      for (const kept of [hidden, places]) for (const [n, was] of kept) {
        if (n.isConnected) { kept.set(n, above(n)); if (kept === hidden && !n.hasAttribute(HIDE)) mark(n); continue; }
        kept.delete(n);
        beside = new WeakSet();
        const place = was.find(x => x.isConnected) ?? document;
        if (!over(place)) places.set(place, above(place));
      }
      let top = false;
      for (const r of records) {
        if (r.attributeName === 'open') top = true;
        for (const n of r.type === 'characterData' ? [r.target] : r.addedNodes) {
          const text = n.nodeType === 3;
          if (n === sheet || !n.isConnected || !text && n.nodeType !== 1 || NEVER.test(n.tagName) || text && !n.data.trim() || over(n)) continue;
          if (r.type === 'childList' && places.has(up(n))) { wider = true; cover(n); continue; }
          if (!text && twin(n)) { wider = true; cover(n); beside.add(n); continue; }
          // A copy that the page made of a hidden element.
          if (!text) for (const el of [n, ...n.querySelectorAll('[' + HIDE + ']')]) if (el.hasAttribute(HIDE)) cover(el);
          const around = text ? up(n) : n, all = words.size ? around.textContent : '';
          for (const w of words) if (all.includes(w)) spots(around, w).forEach(cover);
        }
      }
      if (sealed() && (top || !sheet.isConnected)) raise();
      tell();
    };
    const observer = new MutationObserver(follow);
    /** The service worker passes it on to the panel and to the recorder. */
    const tell = () => {
      show();
      if (sealed() && !sheet.matches(':popover-open')) raise();
      const now = JSON.stringify(Object.values(o.now()));
      if (now !== said) chrome.runtime.sendMessage({ to: 'background', type: 'hidden', ...o.now() }).catch(() => {});
      said = now;
    };
    o.now = () => ({ count: count(), sealed: sealed(), wider, hold });
    let worn;
    const show = () => {
      const wear = 'position:fixed;inset:0;width:100vw;height:100vh;max-width:none;max-height:none;margin:0;padding:0;border:0;background:' + (sealed() ? o.seal : 'transparent') + ';overflow:hidden;z-index:2147483647;' +
        (o.mode ? 'pointer-events:auto;touch-action:none;cursor:' + (o.mode === 'draw' ? 'crosshair' : 'pointer') : 'pointer-events:none');
      if (wear !== worn) sheet.style.cssText = worn = wear;
    };
    const point = (el) => { if (under) under.style.outline = outline; under = el; if (el) { outline = el.style.outline; el.style.outline = '3px solid #d32a30'; } };
    // What lies under the pointer, below the sheet: also inside open shadow roots; an embedded frame as a whole.
    const target = e => {
      let el = document.elementsFromPoint(e.clientX, e.clientY).find(x => !sheet.contains(x));
      for (let inner; inner = el?.shadowRoot?.elementsFromPoint(e.clientX, e.clientY).find(x => x.getRootNode() === el.shadowRoot);) el = inner;
      return el && el !== document.body && el !== document.documentElement ? el : null;
    };
    const on = (type, act) => addEventListener(type, act, { capture: true, passive: false });
    const swallow = e => { e.preventDefault(); e.stopImmediatePropagation(); };
    on('pointerdown', e => {
      if (e.button !== 0) return;
      if (o.mode === 'hide') return swallow(e);
      if (o.mode === 'draw') { swallow(e); line = { points: [[e.clientX, e.clientY], [e.clientX + 0.1, e.clientY]] }; marks.push(line); return raise(); }
      if (o.rings) { marks.push({ ring: true, x: e.clientX, y: e.clientY, at: performance.now() }); raise(); }
    });
    on('pointermove', e => {
      if (line) { swallow(e); line.points.push([e.clientX, e.clientY]); }
      else if (o.mode === 'hide') point(target(e));
    });
    for (const type of ['pointerup', 'pointercancel']) on(type, () => { if (line) { line.at = performance.now(); line = null; } });
    // While drawing or hiding, a click is meant for OPR and not for the page.
    for (const type of ['mousedown', 'mouseup', 'pointerup', 'dblclick', 'auxclick']) on(type, e => { if (o.mode) swallow(e); });
    on('click', e => {
      if (!o.mode) return;
      swallow(e);
      const el = o.mode === 'hide' && e.isTrusted && target(e);
      if (!el) return;
      point(null);
      const there = over(el);
      if (there) show1(there); else pick(el);
      tell();
    });
    on('keydown', e => {
      if (e.key !== 'Escape' || !o.mode) return;
      swallow(e);
      o.set({ mode: null });
      chrome.runtime.sendMessage({ to: 'background', type: 'onpage', mode: null }).catch(() => {});
    });
    // What opens later in the top layer would lie over the seal.
    on('beforetoggle', e => { if (sealed() && e.target !== sheet && e.newState === 'open') queueMicrotask(raise); });
    on('fullscreenchange', () => { if (sealed()) raise(); });
    // The first picture after that can be the old one, squeezed into the new size and so without a seal in its place. A page that stands still would send no other.
    on('resize', () => { if (sealed()) for (const ms of [50, 300, 900]) setTimeout(() => { sheet.style.opacity = sheet.style.opacity ? '' : '0.999'; }, ms); });
    o.set = ({ mode, rings, clear, hold: wait, seal }) => {
      o.seal = seal;
      if (wait && !count()) hold = true;
      if (rings !== undefined) o.rings = rings;
      if (mode !== undefined) { o.mode = mode || null; line = null; point(null); }
      if (clear) {
        for (const el of hidden.keys()) el.removeAttribute(HIDE);
        for (const all of [hidden, places, words]) all.clear();
        observer.disconnect();
        watched = new WeakSet();
        hold = unsure = wider = false;
        marks.length = 0;
      }
      if (mode !== undefined && mode !== 'hide' && count()) hold = false;
      tell();
      if (o.mode) raise();
    };
    return o;
  })();
  o.set(want);
  return o.now();
}
