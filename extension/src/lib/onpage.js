// What OPR does to the page that is being recorded, on the user's word: rings where they click, lines they draw, parts they blur. The picture of a
// tab holds all of it. Reaches only a page on which OPR's button was clicked (activeTab); nothing is read, kept or sent.

/** Runs in the page, so it uses nothing from outside itself. want: { mode: 'draw' | 'blur' | null, rings, clear }. */
export function overlay(want) {
  const o = globalThis.__oprPage ??= (() => {
    const canvas = document.createElement('canvas'), pen = canvas.getContext('2d'), marks = [], blurred = new Map(), RING = 500, LINE = 4000;
    const o = { mode: null, rings: false, blurred, canvas };
    canvas.id = '__opr';
    canvas.popover = 'manual';
    canvas.setAttribute('aria-hidden', 'true');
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
      beat = marks.length ? requestAnimationFrame(frame) : null;
    };
    // shortcut: the top page only; inside an embedded frame nothing rings or draws, and the frame is blurred as a whole.
    // The top layer lies over dialogs and full-screen players; shown anew, it lies over those that opened since.
    const raise = () => {
      if (!canvas.isConnected) document.documentElement.append(canvas);
      try { canvas.hidePopover(); canvas.showPopover(); } catch {}
      beat ??= requestAnimationFrame(frame);
    };
    const show = () => {
      canvas.style.cssText = 'position:fixed;inset:0;width:100vw;height:100vh;max-width:none;max-height:none;margin:0;padding:0;border:0;background:transparent;overflow:hidden;z-index:2147483647;' +
        (o.mode ? 'pointer-events:auto;touch-action:none;cursor:' + (o.mode === 'draw' ? 'crosshair' : 'pointer') : 'pointer-events:none');
    };
    const point = (el) => { if (under) under.style.outline = outline; under = el; if (el) { outline = el.style.outline; el.style.outline = '3px solid #d32a30'; } };
    // What lies under the pointer, below the canvas: also inside open shadow roots; an embedded frame as a whole.
    const target = e => {
      let el = document.elementsFromPoint(e.clientX, e.clientY).find(x => x !== canvas);
      for (let inner; (inner = el?.shadowRoot?.elementFromPoint(e.clientX, e.clientY)) && inner !== el;) el = inner;
      return el && el !== document.body && el !== document.documentElement ? el : null;
    };
    const on = (type, act) => addEventListener(type, act, { capture: true, passive: false });
    const swallow = e => { e.preventDefault(); e.stopImmediatePropagation(); };
    on('pointerdown', e => {
      if (e.button !== 0) return;
      if (o.mode === 'blur') return swallow(e);
      if (o.mode === 'draw') { swallow(e); line = { points: [[e.clientX, e.clientY], [e.clientX + 0.1, e.clientY]] }; marks.push(line); return raise(); }
      if (o.rings) { marks.push({ ring: true, x: e.clientX, y: e.clientY, at: performance.now() }); raise(); }
    });
    on('pointermove', e => {
      if (line) { swallow(e); line.points.push([e.clientX, e.clientY]); }
      else if (o.mode === 'blur') point(target(e));
    });
    for (const type of ['pointerup', 'pointercancel']) on(type, () => { if (line) { line.at = performance.now(); line = null; } });
    // While drawing or blurring, a click is meant for OPR and not for the page.
    for (const type of ['mousedown', 'mouseup', 'pointerup', 'dblclick', 'auxclick']) on(type, e => { if (o.mode) swallow(e); });
    on('click', e => {
      if (!o.mode) return;
      swallow(e);
      const el = o.mode === 'blur' && target(e);
      if (!el) return;
      if (blurred.has(el)) { el.style.filter = blurred.get(el); blurred.delete(el); return; }
      blurred.set(el, el.style.filter);
      // Large letters stay readable under a blur that hides small ones.
      el.style.setProperty('filter', 'blur(' + Math.max(8, parseFloat(getComputedStyle(el).fontSize) / 2) + 'px)', 'important');
    });
    on('keydown', e => {
      if (e.key !== 'Escape' || !o.mode) return;
      swallow(e);
      o.set({ mode: null });
      chrome.runtime.sendMessage({ to: 'background', type: 'onpage', mode: null }).catch(() => {});
    });
    o.set = ({ mode, rings, clear }) => {
      if (rings !== undefined) o.rings = rings;
      if (mode !== undefined) { o.mode = mode || null; line = null; point(null); }
      if (clear) { for (const [el, was] of blurred) el.style.filter = was; blurred.clear(); marks.length = 0; }
      show();
      if (o.mode) raise();
    };
    return o;
  })();
  o.set(want);
  return { blurred: o.blurred.size };
}
