// The panel beside the page: choose, record, look, cut, send. The recorder document does the recording and tells the panel its state.
import { channel, say } from './lib/talk.js';
import { el, icon, size, time } from './lib/ui.js';
import { listTakes } from './lib/library.js';
import { LAYOUT, place } from './lib/compose.js';
import { LIMITS, placeOf } from './lib/places.js';
import { newId } from './lib/upload.js';
import { OUTGROWN } from './lib/scheduler.js';
import { result } from './result.js';

// While a panel is open the recorder stays loaded, with its encoder warm.
navigator.locks.request('panel', { mode: 'shared' }, () => new Promise(() => {}));

const app = document.getElementById('app'), side = location.search === '?side';
const DEFAULTS = { source: 'browser', micOn: false, mic: 'default', cameraOn: false, camera: 'default', layout: LAYOUT, target: 'auto', countdown: 3, look: 'auto', cleanVoice: true, server: null };
export const options = { ...DEFAULTS, ...(await chrome.storage.local.get('options')).options };
const keep = change => { Object.assign(options, change); chrome.storage.local.set({ options }); };
let state = { phase: 'idle' }, screen, view = 'home', page = null, notice = null;

export function tell(text) {
  const box = document.getElementById('say'), line = el('span', {}, text);
  box.replaceChildren(line);
  setTimeout(() => { if (line.parentNode === box) line.remove(); }, 3500);
}

/** The page beside the panel. Its address is only visible after a click on OPR's button there; without that OPR cannot reach it either. */
async function look() {
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
  const place = tab?.url && /^https?:/.test(tab.url) ? placeOf(tab.url) : null;
  page = tab ? { id: tab.id, title: place ? tab.title : null, ...place } : null;
  screen?.page?.(page);
}
export const here = () => page;
/** The size a recording has to fit: 0 for any. */
export const target = () => options.target === 'auto' ? page?.limit ?? LIMITS[0] : options.target;

export function show(name, ...args) {
  screen?.leave?.();
  // A screen that is drawn again keeps the keyboard where it was.
  const at = view === name && document.activeElement?.dataset.key;
  view = name;
  screen = SCREENS[name](...args);
  app.replaceChildren(...[screen.root].flat());
  if (at) app.querySelector(`[data-key="${at}"]`)?.focus({ focusVisible: false });
  screen.page?.(page);
  screen.update?.(state);
}

const head = (title, ...right) => el('div.row', {}, el('h1.grow', {}, title), ...right);
const round = (name, label, onclick) => el('button.pill.icon', { 'aria-label': label, title: label, onclick }, icon(name));

const allowed = async name => (await navigator.permissions.query({ name })).state === 'granted';

/** Switches a device on; the first time Chrome's question has to be answered on a page of its own. */
async function toggle(kind) {
  const on = !options[kind + 'On'];
  if (on && !(await allowed(kind === 'mic' ? 'microphone' : 'camera'))) {
    await chrome.tabs.create({ url: 'permit.html?want=' + kind + '&back=' + (page?.id ?? '') });
    return;
  }
  keep({ [kind + 'On']: on });
  show('home');
}

function device(kind, label) {
  const on = options[kind + 'On'], choice = el('select', { 'data-key': kind + '-choice', 'aria-label': 'Choose the ' + label.toLowerCase(), onchange: () => { keep({ [kind]: choice.value, [kind + 'On']: true }); show('home'); } });
  navigator.mediaDevices.enumerateDevices().then(all => {
    const mine = all.filter(d => d.kind === (kind === 'mic' ? 'audioinput' : 'videoinput') && d.deviceId && d.deviceId !== 'communications');
    choice.replaceChildren(...(mine.length ? mine.map(d => el('option', { value: d.deviceId, selected: d.deviceId === options[kind] }, d.label || label)) : [el('option', { value: 'default' }, label)]));
  });
  return el('div.device', {}, el('button.pill', { 'data-key': kind, 'aria-pressed': String(on), onclick: () => toggle(kind) }, icon(kind, !on), el('span.cut', {}, label)), el('label.pill.more', {}, icon('more'), choice));
}

/** The camera as it will stand in the picture; it can be dragged, and moved with the arrow keys. */
function bubble(stage, live) {
  const { layout } = options, video = el('video', { muted: true, autoplay: true, playsInline: true });
  const b = el('button.bubble', { 'aria-label': 'Camera. Drag it, or use the arrow keys; plus and minus change its size.' }, video);
  const draw = () => {
    const { side: s, x, y } = place(options.layout, 1600, 900);
    Object.assign(b.style, { left: x / 16 + '%', top: y / 9 + '%', width: s / 16 + '%', height: s / 9 + '%' });
    b.classList.toggle('square', options.layout.shape === 'square');
    b.classList.toggle('mirror', options.layout.mirror);
  };
  const move = change => { keep({ layout: { ...options.layout, ...change } }); draw(); if (live) say('recorder', { type: 'layout', layout: options.layout }); };
  b.onpointerdown = e => {
    b.setPointerCapture(e.pointerId);
    const r = stage.getBoundingClientRect(), from = { ...options.layout }, x0 = e.clientX, y0 = e.clientY;
    b.onpointermove = m => move({ x: Math.min(1, Math.max(0, from.x + (m.clientX - x0) / r.width)), y: Math.min(1, Math.max(0, from.y + (m.clientY - y0) / r.height)) });
    b.onpointerup = () => { b.onpointermove = b.onpointerup = null; };
  };
  b.onkeydown = e => {
    const { x, y, size: s } = options.layout, step = { ArrowLeft: { x: x - 0.05 }, ArrowRight: { x: x + 0.05 }, ArrowUp: { y: y - 0.05 }, ArrowDown: { y: y + 0.05 }, '+': { size: s + 0.03 }, '-': { size: s - 0.03 } }[e.key];
    if (!step) return;
    e.preventDefault();
    move(Object.fromEntries(Object.entries(step).map(([k, v]) => [k, Math.min(k === 'size' ? 0.9 : 1, Math.max(k === 'size' ? 0.12 : 0, v))])));
  };
  stage.onwheel = e => { e.preventDefault(); move({ size: Math.min(0.9, Math.max(0.12, options.layout.size - Math.sign(e.deltaY) * 0.02)) }); };
  draw();
  let stream, left = false;
  navigator.mediaDevices.getUserMedia({ video: options.camera === 'default' ? true : { deviceId: { exact: options.camera } } }).then(s => { if (left) return s.getTracks().forEach(t => t.stop()); stream = s; video.srcObject = s; }, () => tell('The camera did not start.'));
  stage.append(b);
  return { redraw: draw, leave: () => { left = true; stream?.getTracks().forEach(t => t.stop()); } };
}

const limitName = n => n ? size(n) : 'any size';
/** Which size recordings have to fit. */
export function sizeChoice(changed = () => {}) {
  const auto = el('option', { value: 'auto' }), s = el('select', { 'aria-label': 'Size a recording has to fit', onchange: () => { keep({ target: s.value === 'auto' ? 'auto' : Number(s.value) }); changed(); } },
    auto, ...[...LIMITS, 0].map(n => el('option', { value: n }, limitName(n))));
  const name = () => { auto.textContent = page?.limit ? size(page.limit) + ', for ' + page.name : size(LIMITS[0]) + ', fits most places'; s.value = String(options.target); };
  name();
  return { field: el('label.field', {}, 'Fits in', s), name };
}

async function start() {
  notice = null;
  await chrome.runtime.sendMessage({ to: 'background', type: 'wake' });
  chrome.storage.session.set({ home: page?.id ?? null });
  const { source, micOn, mic, cameraOn, camera, layout, countdown, look, cleanVoice, server } = options;
  say('recorder', { type: 'start', options: null, source, mic: micOn && mic, camera: cameraOn && camera, layout, countdown, look, cleanVoice, target: target(), share: server && { ...server, id: newId() } });
}

const SCREENS = {
  home() {
    const stage = el('div.stage'), chosen = sizeChoice(), recent = el('div'), warn = el('p.note', { hidden: true });
    const sources = [['browser', 'Tab'], ['window', 'Window'], ['monitor', 'Screen']].map(([value, label]) => el('button', { role: 'radio', 'data-key': value, 'aria-checked': String(options.source === value), onclick: () => { keep({ source: value }); show('home'); } }, label));
    const key = el('kbd', { hidden: true });
    chrome.commands.getAll().then(all => { const k = all.find(c => c.name === '_execute_action')?.shortcut; if (k) { key.textContent = k; key.hidden = false; key.title = 'Opens OPR, and stops a recording'; } });
    const camera = options.cameraOn && bubble(stage);
    const picture = async () => {
      // What the recording will look like: the tab beside the panel, if OPR may see it.
      const url = options.source === 'browser' && page?.host ? await chrome.tabs.captureVisibleTab({ format: 'jpeg', quality: 70 }).catch(() => null) : null;
      stage.querySelector(':scope > img, :scope > .hint')?.remove();
      stage.prepend(url ? el('img', { src: url, alt: '' }) : el('div.hint', {}, { browser: 'You choose the tab after pressing Record.', window: 'You choose the window after pressing Record.', monitor: 'You choose the screen after pressing Record. This panel closes meanwhile.' }[options.source]));
    };
    listTakes(state.busy).then(takes => {
      const rescued = takes.filter(t => t.rescued);
      if (rescued.length) notice = rescued.length === 1 ? 'A recording that was cut off has been saved: ' + rescued[0].title : rescued.length + ' recordings that were cut off have been saved.';
      if (notice) { warn.textContent = notice; warn.hidden = false; }
      if (takes.length) recent.replaceChildren(el('h2', {}, 'Recent'), ...takes.slice(0, 3).map(row), ...(takes.length > 3 ? [el('button.take.soft', { onclick: () => show('list') }, 'All ' + takes.length + ' recordings')] : []));
    });
    const go = el('button.pill.wide.record', { onclick: start }, el('span.disc'), 'Record', key);
    queueMicrotask(() => { if (!document.activeElement || document.activeElement === document.body) go.focus({ focusVisible: false }); });
    return {
      root: [head('OPR', round('list', 'Recordings', () => show('list')), round('gear', 'Settings', () => show('settings'))), warn, stage,
        el('div.tabs', { role: 'radiogroup', 'aria-label': 'What to record' }, sources), el('div.pair', {}, device('camera', 'Camera'), device('mic', 'Mic')), chosen.field, go, recent],
      page() { picture(); chosen.name(); },
      update(s) { if (s.error) { warn.textContent = s.error; warn.hidden = false; } go.disabled = s.phase !== 'idle'; },
      leave() { camera?.leave?.(); },
    };
  },

  choosing: () => ({ root: [head('Choose what to record'), el('p.soft', {}, "Pick it in Chrome's window. Sound comes along when its switch there is on.")] }),

  countdown() {
    const ring = el('div.ring', { role: 'timer' }), warn = el('p.note', { hidden: true });
    return { root: [ring, warn, el('button.pill.wide', { onclick: () => say('recorder', { type: 'stop' }) }, 'Cancel')], update(s) { ring.textContent = s.left || ''; ring.setAttribute('aria-label', s.left ? 'Starts in ' + s.left : 'Starting'); warn.hidden = !s.missing; warn.textContent = s.missing ?? ''; } };
  },

  recording() {
    const clock = el('div.clock', { role: 'timer' }), bar = el('i'), meter = el('div.meter', {}, bar), left = el('p.soft', { style: { textAlign: 'center' } }), warn = el('p.note', { role: 'alert', hidden: true });
    const pause = el('button.pill', { onclick: () => say('recorder', { type: state.phase === 'paused' ? 'resume' : 'pause' }) }), level = el('i.level'), label = el('span'), sign = el('span.row');
    const mute = el('button.pill', { onclick: () => say('recorder', { type: 'mute', on: !state.muted }) }, level, sign, label), stage = el('div.stage'), camera = state.hasCamera && bubble(stage, true);
    let sure;
    const drop = el('button.pill.danger', { onclick: () => { if (sure) return say('recorder', { type: 'discard' }); sure = true; drop.textContent = 'Really discard?'; setTimeout(() => { sure = false; drop.textContent = 'Discard'; }, 3000); } }, 'Discard');
    let drawn = '', early;
    return {
      root: [clock, meter, left, warn, camera && stage, el('div.pair', {}, pause, state.hasMic ? el('div.device', { style: { gridTemplateColumns: '1fr' } }, mute) : drop), el('button.pill.wide.record', { onclick: () => say('recorder', { type: 'stop' }) }, el('span.square'), 'Stop'), state.hasMic && drop].filter(Boolean),
      update(s) {
        clock.textContent = time(s.seconds ?? 0);
        const limit = target(), bytes = s.bytes ?? 0;
        // The first picture is large and says nothing about the rest.
        if (s.seconds >= 2) early ??= [s.seconds, bytes];
        const rate = early ? (bytes - early[1]) / Math.max(1, s.seconds - early[0]) : 0;
        meter.hidden = !limit;
        bar.style.width = Math.min(100, bytes / (limit || 1) * 100) + '%';
        meter.classList.toggle('over', limit > 0 && bytes > limit);
        const more = (limit - bytes) / rate;
        left.textContent = size(bytes) + (!limit || s.seconds < 10 || !rate ? '' : bytes > limit * OUTGROWN ? '. Too long for ' + size(limit) + ' in one piece; it can go in parts.' : bytes > limit ? '. OPR will make it fit ' + size(limit) + '.' : more < 3600 ? ' of ' + size(limit) + ', about ' + (more < 90 ? Math.round(more / 10) * 10 + ' s' : Math.round(more / 60) + ' min') + ' left' : ' of ' + size(limit));
        warn.hidden = !s.warning;
        warn.textContent = s.warning ?? '';
        level.style.height = s.muted ? 0 : Math.min(100, Math.sqrt(s.levels?.mic ?? 0) * 100) + '%';
        const now = s.phase + s.muted;
        if (now === drawn) return;
        drawn = now;
        pause.replaceChildren(icon(s.phase === 'paused' ? 'play' : 'pause'), s.phase === 'paused' ? 'Go on' : 'Pause');
        sign.replaceChildren(icon('mic', s.muted));
        label.textContent = s.muted ? 'Muted' : 'Microphone';
        mute.setAttribute('aria-pressed', String(!s.muted));
      },
      leave() { camera?.leave?.(); },
    };
  },

  saving: () => ({ root: [el('p.soft', { style: { textAlign: 'center', padding: '60px 0' } }, 'Saving')] }),

  result: take => result(take),

  list() {
    const box = el('div');
    listTakes(state.busy).then(takes => box.replaceChildren(...(takes.length ? [...takes.map(row), el('p.soft', { style: { padding: '12px' } }, size(takes.reduce((n, t) => n + t.bytes, 0)) + ' on this computer')] : [el('p.soft', {}, 'Nothing recorded yet.')])));
    return { root: [head('Recordings', round('back', 'Back', () => show('home'))), box] };
  },

  settings() {
    const pick = (label, key, values) => el('label.field', {}, label, el('select', { onchange: e => keep({ [key]: values.find(v => String(v[0]) === e.target.value)[0] }) }, ...values.map(([v, text]) => el('option', { value: v, selected: options[key] === v }, text))));
    const check = (label, on, change) => el('label.field', {}, label, el('input', { type: 'checkbox', checked: on, onchange: e => change(e.target.checked) }));
    const { url = '', token = '' } = options.server ?? {}, address = el('input', { type: 'url', value: url, placeholder: 'https://' }), secret = el('input', { type: 'password', value: token, autocomplete: 'off' });
    const connect = async () => {
      if (!address.value.trim()) { keep({ server: null }); return tell('Links are off'); }
      const base = address.value.trim().replace(/\/+$/, '');
      try {
        const origin = new URL(base).origin;
        if (!(await chrome.permissions.request({ origins: [origin + '/*'] }))) return tell('Chrome was not allowed to reach the server');
        const r = await fetch(base + '/api/check', { headers: { authorization: 'Bearer ' + secret.value.trim() } });
        if (!r.ok) throw new Error(r.status === 401 ? 'The password is not right' : 'The server answered ' + r.status);
        keep({ server: { url: base, token: secret.value.trim() } });
        tell('Connected. Every recording now gets a link.');
      } catch (e) { tell(e instanceof TypeError ? 'No server was found there' : e.message); }
    };
    return { root: [head('Settings', round('back', 'Back', () => show('home'))),
      pick('Countdown', 'countdown', [[0, 'None'], [3, '3 seconds'], [5, '5 seconds']]),
      pick('Picture', 'look', [['small', 'Smallest files'], ['auto', 'Automatic'], ['sharp', 'Sharpest']]),
      check('Remove noise and echo from the voice', options.cleanVoice, on => keep({ cleanVoice: on })),
      el('h2', {}, 'Camera'),
      el('label.field', {}, 'Shape', el('select', { onchange: e => keep({ layout: { ...options.layout, shape: e.target.value } }) }, ...[['circle', 'Circle'], ['square', 'Square']].map(([v, t]) => el('option', { value: v, selected: options.layout.shape === v }, t)))),
      check('Mirror it', options.layout.mirror, on => keep({ layout: { ...options.layout, mirror: on } })),
      el('h2', {}, 'Keys'),
      el('button.pill', { onclick: () => chrome.tabs.create({ url: 'chrome://extensions/shortcuts' }) }, 'Change the shortcuts'),
      el('h2', {}, 'Links from your own server'),
      el('p.soft', {}, 'For people who run one. Without it, recordings go into the page you write on, or into a file.'),
      el('label.field', {}, 'Address', address), el('label.field', {}, 'Password', secret), el('button.pill', { onclick: connect }, 'Connect')] };
  },
};

const row = t => el('button.take', { onclick: () => show('result', t) }, icon('play'), el('span.grow.cut', { style: { flex: 1 } }, t.title), el('span.soft', {}, time(t.seconds) + ', ' + size(t.bytes)));

const VIEWS = { choosing: 'choosing', countdown: 'countdown', recording: 'recording', paused: 'recording', saving: 'saving' };

channel.onmessage = ({ data }) => {
  if (data.to !== 'panel') return;
  if (data.type === 'page') look();
  if (data.type === 'permitted') { keep({ [data.want + 'On']: true }); show('home'); look(); }
  if (data.type === 'link') screen.link?.(data);
  if (data.type !== 'state') return;
  const before = state;
  state = data.state;
  // The panel would be in the picture.
  if (side && before.phase === 'choosing' && state.phase === 'countdown' && ['monitor', 'window'].includes(state.surface)) return window.close();
  const wanted = VIEWS[state.phase];
  if (wanted) { if (view !== wanted) show(wanted); else screen.update?.(state); return; }
  if (state.take && state.take.id !== before.take?.id) { chrome.storage.session.remove('fresh'); return show('result', state.take); }
  if (Object.values(VIEWS).includes(view)) return show('home');
  screen.update?.(state);
};

chrome.tabs.onActivated.addListener(look);
chrome.tabs.onUpdated.addListener((_, change) => { if (change.status === 'complete' || change.title) look(); });

await look();
// A panel that is opened by stopping a recording shows that one.
const { fresh } = await chrome.storage.session.get('fresh'), id = location.hash.slice(1) || fresh;
const opened = id && (await listTakes()).find(t => t.id === id);
chrome.storage.session.remove('fresh');
show(...(opened ? ['result', opened] : ['home']));
await chrome.runtime.sendMessage({ to: 'background', type: 'wake' });
say('recorder', { type: 'hello' });
