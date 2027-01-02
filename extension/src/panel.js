// The panel beside the page: choose, record, look, cut, send. The recorder document does the recording and tells the panel its state.
import { channel, say } from './lib/talk.js';
import { el, icon, size, time } from './lib/ui.js';
import { listTakes } from './lib/library.js';
import { LAYOUT, place } from './lib/compose.js';
import { hears } from './lib/hear.js';
import { LIMITS, placeOf } from './lib/places.js';
import { newId } from './lib/upload.js';
import { OUTGROWN } from './lib/scheduler.js';
import { result } from './result.js';

// While a panel is open the recorder stays loaded, with its encoder warm.
navigator.locks.request('panel', { mode: 'shared' }, () => new Promise(() => {}));

const app = document.getElementById('app'), side = location.search === '?side';
const DEFAULTS = { rings: true, source: 'browser', micOn: false, mic: 'default', cameraOn: false, camera: 'default', layout: LAYOUT, target: 'auto', countdown: 3, look: 'auto', fps: 30, cleanVoice: true, server: null, uploadLive: false };
export const options = { ...DEFAULTS, ...(await chrome.storage.local.get('options')).options };
options.layout = { ...LAYOUT, ...options.layout, mode: 'bubble' };
export const keep = change => { Object.assign(options, change); chrome.storage.local.set({ options }); };
let state = { phase: 'idle' }, screen, view = 'home', page = null, notice = null;

export function tell(text) {
  const box = document.getElementById('say'), line = el('span', {}, text);
  box.replaceChildren(line);
  setTimeout(() => { if (line.parentNode === box) line.remove(); }, 3500);
}

/** What is hidden in the page that is meant now. */
async function looked() {
  const key = 'hidden' + (idle() ? page?.id : (await chrome.storage.session.get('home')).home);
  hidden = (await chrome.storage.session.get(key))[key] ?? {};
}

/** The page beside the panel. Its address is only visible after a click on OPR's button there; without that OPR cannot reach it either. */
async function look() {
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
  const place = tab?.url && /^https?:/.test(tab.url) ? placeOf(tab.url) : tab?.url?.startsWith(chrome.runtime.getURL('welcome.html')) ? { host: 'welcome', name: 'the practice page', own: true } : null;
  page = tab ? { id: tab.id, title: place ? tab.title : null, ...place } : null;
  await looked();
  screen?.page?.(page);
}
export const here = () => page;
/** The size a recording has to fit: 0 for any. */
export const target = () => options.target === 'auto' ? page?.limit ?? LIMITS[0] : options.target;

export function show(name, ...args) {
  screen?.leave?.();
  // A screen that is drawn again keeps the keyboard where it was. Another screen takes it along, so that the keyboard and a screen reader are not left nowhere.
  const at = view === name && document.activeElement?.dataset.key, moved = screen && view !== name;
  view = name;
  screen = SCREENS[name](...args);
  app.replaceChildren(...[screen.root].flat());
  if (at) app.querySelector(`[data-key="${at}"]`)?.focus({ focusVisible: false });
  else if (moved) screen.first?.focus({ focusVisible: false });
  screen.page?.(page);
  screen.update?.(state);
}

/** Draw and hide on the page beside the panel. The state is what the page confirmed last. */
let drawing = null, hidden = {};
// While recording it is the page on which Record was pressed, whichever is beside the panel: only that one OPR may reach without stopping.
const idle = () => state.phase === 'idle' || state.phase === 'done';
const onPage = (mode, more) => chrome.runtime.sendMessage({ to: 'background', type: 'onpage', mode, tab: idle() ? page?.id : undefined, ...more });
function pageTools(...modes) {
  const note = el('p.soft.small', { style: { margin: '8px 0 0' } }), all = modes.map(([mode, text]) => el('button.pill', { 'data-key': 'page-' + mode, onclick: () => onPage(drawing === mode ? null : mode) }, text));
  const clear = el('button.pill', { onclick: () => onPage(null, { clear: true }) }, 'Show it all again');
  const root = el('div', {}, el('div.cuts', {}, ...all, clear), note);
  const draw = () => {
    all.forEach((b, i) => b.setAttribute('aria-pressed', String(drawing === modes[i][0])));
    clear.hidden = !hidden.count;
    note.textContent = drawing === 'hide' ? 'Click what nobody should see; click a cover to show it again. Esc when done. This guards a recording of this tab only, and OPR cannot know if the page shows the same in another form. Watch the video before you send it.'
      : drawing === 'draw' ? 'Draw in the page; the lines fade by themselves. Esc when done.'
      : hidden.lost ? 'The page was loaded anew. What you had hidden in it can be seen again.'
      : hidden.count ? 'Hidden in this page: ' + hidden.count + (hidden.wider ? '. The page drew something hidden anew, so OPR covers more, to be safe.' : '.') : '';
  };
  draw();
  return { root, draw };
}

const head = (title, ...right) => el('div.row', {}, el('h1.grow', {}, title), ...right);
const round = (name, label, onclick) => el('button.pill.icon', { 'aria-label': label, title: label, onclick }, icon(name));

const allowed = async name => (await navigator.permissions.query({ name })).state === 'granted';

const keys = chrome.commands.getAll().then(all => Object.fromEntries(all.map(c => [c.name, c.shortcut])));
/** Tells a button's shortcut to whoever points at it or has it read out. */
function shortcut(button, name) {
  keys.then(k => { if (k[name]) { button.title = k[name]; button.setAttribute('aria-keyshortcuts', k[name]); } });
  return button;
}
/** The shortcut of OPR's button, written on the button that does the same. */
function written(title) {
  const key = el('kbd', { hidden: true, title });
  keys.then(k => { if (k._execute_action) { key.textContent = k._execute_action; key.hidden = false; } });
  return key;
}

let asked = null;
/** The first time, the browser's question about a device has to be answered on a page of its own; then `change` is made. */
function ask(kind, change) {
  asked = { kind, change };
  return chrome.tabs.create({ url: 'permit.html?want=' + kind + '&back=' + (page?.id ?? '') });
}

async function toggle(kind) {
  const on = !options[kind + 'On'];
  if (on && !(await allowed(kind === 'mic' ? 'microphone' : 'camera'))) {
    await ask(kind, { [kind + 'On']: true });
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
  // In words as well: a filled button and a crossed-out sign are not read the same way by everybody.
  return el('div.device', {}, el('button.pill', { 'data-key': kind, 'aria-pressed': String(on), onclick: () => { notice = null; toggle(kind); } }, el('i.level'), icon(kind, !on), el('span.cut', {}, label, el('small', { 'aria-hidden': 'true' }, on ? 'On' : 'Off'))), el('label.pill.more', {}, icon('more'), choice));
}

const FULL = 1600; // width of the picture in which the camera is placed here; only its shape matters
/** The camera as it will stand in the picture; it can be dragged, and moved with the arrow keys. */
function bubble(stage, live) {
  const video = el('video', { muted: true, autoplay: true, playsInline: true }), b = el('button.bubble', { 'aria-label': 'Camera. Drag it, or use the arrow keys; plus and minus change its size.' }, video);
  const draw = () => {
    const { layout } = options, r = stage.getBoundingClientRect(), height = Math.round(FULL * (r.height / r.width || 9 / 16)), box = place(layout, FULL, height);
    b.hidden = !box;
    if (!box) return;
    Object.assign(b.style, { left: box.x / FULL * 100 + '%', top: box.y / height * 100 + '%', width: box.w / FULL * 100 + '%', height: box.h / height * 100 + '%', borderRadius: layout.mode === 'full' ? '6px' : layout.shape === 'circle' ? '50%' : 12 * box.h / box.w + '% / 12%' });
    b.dataset.edge = layout.mode === 'full' ? 'none' : layout.edge;
    // The same part of the camera as crop() in lib/compose.js takes.
    const seen = (video.videoWidth || 16) / (video.videoHeight || 9), want = box.w / box.h, w = Math.max(1, seen / want) * layout.zoom, h = Math.max(1, want / seen) * layout.zoom;
    Object.assign(video.style, { width: w * 100 + '%', height: h * 100 + '%', left: (1 - w) * (1 + layout.panX * (layout.mirror ? -1 : 1)) * 50 + '%', top: (1 - h) * (1 + layout.panY) * 50 + '%', transform: layout.mirror ? 'scaleX(-1)' : '' });
  };
  const move = change => { keep({ layout: { ...options.layout, ...change } }); draw(); if (live) say('recorder', { type: 'layout', layout: options.layout, at: performance.timeOrigin + performance.now() }); };
  const size = s => Math.min(0.9, Math.max(0.12, s));
  b.onpointerdown = e => {
    if (options.layout.mode === 'full') return;
    b.setPointerCapture(e.pointerId);
    const r = stage.getBoundingClientRect(), from = { ...options.layout }, x0 = e.clientX, y0 = e.clientY;
    b.onpointermove = m => move({ x: Math.min(1, Math.max(0, from.x + (m.clientX - x0) / r.width)), y: Math.min(1, Math.max(0, from.y + (m.clientY - y0) / r.height)) });
    b.onpointerup = () => { b.onpointermove = b.onpointerup = null; };
  };
  b.onkeydown = e => {
    const { x, y, size: s } = options.layout, on = v => Math.min(1, Math.max(0, v)), step = { ArrowLeft: { x: on(x - 0.05) }, ArrowRight: { x: on(x + 0.05) }, ArrowUp: { y: on(y - 0.05) }, ArrowDown: { y: on(y + 0.05) }, '+': { size: size(s + 0.03) }, '-': { size: size(s - 0.03) } }[e.key];
    if (step) { e.preventDefault(); move(step); }
  };
  stage.onwheel = e => { if (options.layout.mode === 'bubble') { e.preventDefault(); move({ size: size(options.layout.size - Math.sign(e.deltaY) * 0.02) }); } };
  video.onloadedmetadata = draw;
  const seen = new ResizeObserver(draw);
  seen.observe(stage);
  let stream, left = false;
  navigator.mediaDevices.getUserMedia({ video: options.camera === 'default' ? true : { deviceId: { exact: options.camera } } }).then(s => { if (left) return s.getTracks().forEach(t => t.stop()); stream = s; video.srcObject = s; }, async () => { if (await allowed('camera')) tell('The camera did not start.'); });
  stage.append(b);
  return { draw, move, leave: () => { left = true; seen.disconnect(); stream?.getTracks().forEach(t => t.stop()); } };
}

/** A row of buttons of which one is on: one stop for the Tab key, the arrow keys go along it. */
function choice(label, values, now, change) {
  const all = values.map(([value, text]) => el('button', { role: 'radio', 'data-key': label + value, 'aria-checked': String(value === now), tabIndex: value === now ? 0 : -1, onclick: () => { for (const b of all) { const on = b === all[values.findIndex(v => v[0] === value)]; b.setAttribute('aria-checked', String(on)); b.tabIndex = on ? 0 : -1; } change(value); } }, text));
  return el('div.tabs', { role: 'radiogroup', 'aria-label': label, onkeydown: e => {
    const step = { ArrowLeft: -1, ArrowUp: -1, ArrowRight: 1, ArrowDown: 1 }[e.key];
    if (!step) return;
    e.preventDefault();
    const next = all[(all.indexOf(e.target) + step + all.length) % all.length];
    next.focus();
    next.click();
  } }, all);
}
const slider = (label, value, least, most, change) => el('label.field', {}, label, el('input', { type: 'range', min: least, max: most, step: 0.01, value, oninput: e => change(Number(e.target.value)) }));

let customizing = false;
/** Shape, size, framing and edge of the camera. */
function cameraLook(camera) {
  const { layout } = options, set = key => value => camera.move({ [key]: value }), mirrored = () => (options.layout.mirror ? -1 : 1);
  return el('details.look', { open: customizing, ontoggle: e => { customizing = e.target.open; } }, el('summary', {}, 'Customize camera'),
    choice('Shape', [['circle', 'Circle'], ['square', 'Square'], ['wide', 'Wide']], layout.shape, set('shape')),
    slider('Size', layout.size, 0.12, 0.9, set('size')), slider('Zoom', layout.zoom, 1, 4, set('zoom')),
    slider('Left, right', layout.panX * mirrored(), -1, 1, v => camera.move({ panX: v * mirrored() })), slider('Up, down', layout.panY, -1, 1, set('panY')),
    el('label.field', {}, 'Line around it', el('select', { onchange: e => camera.move({ edge: e.target.value }) }, ...[['none', 'None'], ['light', 'Light'], ['dark', 'Dark']].map(([v, t]) => el('option', { value: v, selected: layout.edge === v }, t)))),
    el('label.field', {}, 'Mirror it', el('input', { type: 'checkbox', checked: layout.mirror, onchange: e => camera.move({ mirror: e.target.checked }) })),
    el('p.soft', {}, 'Drag the camera to place it, also while recording.'));
}

const limitName = n => n ? size(n) : 'any size';
/** Which size recordings have to fit. */
export function sizeChoice(changed = () => {}) {
  const auto = el('option', { value: 'auto' }), s = el('select', { 'aria-label': 'Size a recording has to fit', onchange: () => { keep({ target: s.value === 'auto' ? 'auto' : Number(s.value) }); changed(); } },
    auto, ...[...LIMITS, 0].map(n => el('option', { value: n }, limitName(n))));
  const name = () => { auto.textContent = page?.limit ? size(page.limit) + ', for ' + page.name : size(LIMITS[0]) + ', fits most places'; s.value = String(options.target); };
  name();
  return { field: el('label.field', {}, 'Make it fit', s), name };
}

let answered;
/** The recorder has said something: from then on it hears orders. On a slow computer that takes a while after the panel has opened. */
const listening = new Promise(r => { answered = r; });

async function start() {
  notice = null;
  await chrome.runtime.sendMessage({ to: 'background', type: 'wake' });
  await listening;
  await chrome.storage.session.set({ home: page?.id ?? null });
  const { source, micOn, mic, cameraOn, camera, layout, countdown, look, fps, cleanVoice, server, uploadLive } = options;
  say('recorder', { type: 'start', options: null, source, mic: micOn && mic, camera: (cameraOn || source === 'camera') && camera, layout, countdown, look, fps, cleanVoice, target: target(), share: server && uploadLive && { ...server, id: newId() } });
}

const SCREENS = {
  home() {
    const stage = el('div.stage'), recent = el('div'), warn = el('p.note', { hidden: true });
    const sources = choice('What to record', [['browser', 'Tab'], ['window', 'Window'], ['monitor', 'Screen'], ['camera', 'Camera']], options.source, async value => {
      if (value === 'camera' && !(await allowed('camera'))) await ask('camera', { source: 'camera' });
      else keep({ source: value });
      show('home');
    });
    // A device that is on but that Chrome does not let OPR use would be shown as on, and record nothing.
    Promise.all([['mic', 'microphone', options.micOn], ['camera', 'camera', options.cameraOn || options.source === 'camera']].map(async ([kind, name, on]) => on && !(await allowed(name)) && [kind, name])).then(found => {
      const gone = found.filter(Boolean);
      if (!gone.length || view !== 'home') return;
      keep({ ...Object.fromEntries(gone.map(([kind]) => [kind + 'On', false])), ...(options.source === 'camera' && gone.some(([kind]) => kind === 'camera') && { source: 'browser' }) });
      notice = 'Chrome does not let OPR use the ' + gone.map(g => g[1]).join(' and the ') + (gone.length > 1 ? ', so they are off.' : ', so it is off.') + ' Switch on again to be asked.';
      show('home');
    });
    const only = options.source === 'camera';
    options.layout.mode = only ? 'full' : 'bubble';
    const camera = (options.cameraOn || only) && bubble(stage), mic = device('mic', 'Mic'), listen = !options.micOn ? null : hears(options.mic, level => { mic.querySelector('.level').style.height = Math.min(100, Math.sqrt(level) * 100) + '%'; });
    const host = options.server && new URL(options.server.url).host;
    const picture = async () => {
      // What the recording will look like: the tab beside the panel, if OPR may see it.
      const url = options.source === 'browser' && page?.host ? await chrome.tabs.captureVisibleTab({ format: 'jpeg', quality: 70 }).catch(() => null) : null;
      stage.querySelector(':scope > img, :scope > .hint')?.remove();
      stage.prepend(url ? el('img', { src: url, alt: '' }) : el('div.hint', {}, { camera: '', browser: 'You choose the tab after pressing Record.', window: 'You choose the window after pressing Record.', monitor: 'You choose the screen after pressing Record. This panel closes meanwhile.' }[options.source]));
    };
    listTakes(state.busy).then(takes => {
      const rescued = takes.filter(t => t.rescued);
      if (rescued.length) notice = rescued.length === 1 ? 'A recording that was cut off has been saved: ' + rescued[0].title : rescued.length + ' recordings that were cut off have been saved.';
      if (notice) { warn.textContent = notice; warn.hidden = false; }
      if (!takes.length) recent.replaceChildren(el('p.soft', {}, 'Record something. Make it fit. Put it directly where you need it. No account; it stays on this computer until you put it somewhere.'));
      else recent.replaceChildren(el('h2', {}, 'Recent'), ...takes.slice(0, 3).map(row), ...(takes.length > 3 ? [el('button.take.soft', { onclick: () => show('list') }, 'All ' + takes.length + ' recordings')] : []));
    });
    const go = el('button.pill.wide.record', { onclick: start }, el('span.disc'), 'Record', written('Opens OPR, and stops a recording'));
    const bare = el('p.note', { hidden: true }, 'You have hidden parts of this page. OPR guards them only in a recording of the tab: in one of a window or the screen they show as soon as the page is loaded anew.');
    const guards = () => { bare.hidden = !hidden.count || !['window', 'monitor'].includes(options.source); };
    const tools = options.source === 'browser' && pageTools(['hide', 'Hide parts of this page']);
    queueMicrotask(() => { if (!document.activeElement || document.activeElement === document.body) go.focus({ focusVisible: false }); });
    return {
      // What to record, how it looks, camera and microphone, Record: in that order and in sight. What is used less comes after.
      root: [head('OPR', round('list', 'Recordings', () => show('list')), round('gear', 'Settings', () => show('settings'))), warn, bare, sources, stage,
        only ? mic : el('div.pair', {}, device('camera', 'Camera'), mic),
        host && el('label.field', {}, 'Upload to ' + host + ' while recording', el('input', { type: 'checkbox', checked: options.uploadLive, onchange: e => keep({ uploadLive: e.target.checked }) })), go,
        tools && tools.root, camera && cameraLook(camera), recent].filter(Boolean),
      first: go,
      page(p) { if (tools) tools.root.hidden = !p?.host || !!p.own; if (tools) tools.draw(); guards(); picture(); },
      onpage() { if (tools) tools.draw(); guards(); picture(); },
      update(s) { if (s.error) { warn.textContent = s.error; warn.hidden = false; } go.disabled = s.phase !== 'idle'; },
      leave() { camera?.leave?.(); listen?.(); },
    };
  },

  choosing() {
    const which = el('p.soft');
    return {
      root: [head('Choose what to record'), el('p.soft', {}, "Pick it in the browser's window, then press its blue button. For sound, leave the switch there on."), which],
      page(p) { which.textContent = options.source === 'browser' && p?.title ? 'The page beside this panel is listed there as “' + p.title + '”.' : ''; },
    };
  },

  countdown() {
    const ring = el('div.ring', { role: 'timer' }), warn = el('p.note', { hidden: true });
    const cancel = el('button.pill.wide', { onclick: () => say('recorder', { type: 'stop' }) }, 'Cancel');
    return { first: cancel, root: [ring, warn, cancel], update(s) { ring.textContent = s.left || ''; ring.setAttribute('aria-label', s.left ? 'Starts in ' + s.left : 'Starting'); warn.hidden = !s.missing; warn.textContent = s.missing ?? ''; } };
  },

  recording() {
    const clock = el('div.clock', { role: 'timer' }), bar = el('i'), meter = el('div.meter', {}, bar), left = el('p.soft', { style: { textAlign: 'center' } }), warn = el('p.note', { role: 'alert', hidden: true });
    const pause = shortcut(el('button.pill', { onclick: () => say('recorder', { type: state.phase === 'paused' ? 'resume' : 'pause' }) }), 'pause'), level = el('i.level'), label = el('span'), sign = el('span.row');
    const mute = shortcut(el('button.pill', { onclick: () => say('recorder', { type: 'mute', on: !state.muted }) }, level, sign, label), 'mute'), stage = el('div.stage'), shown = el('img', { alt: 'What is being recorded', hidden: true });
    stage.append(shown);
    // A tall recording may not push the rest out of sight: the height of the stage is bounded, and its shape stays.
    if (state.info?.w) { stage.style.aspectRatio = state.info.w + ' / ' + state.info.h; stage.style.setProperty('--shape', state.info.w / state.info.h); stage.classList.add('low'); }
    options.layout.mode = state.mode ?? options.layout.mode;
    const camera = state.hasCamera && bubble(stage, true), modes = state.surface !== 'camera' && camera && el('div');
    const drawModes = () => modes?.replaceChildren?.(choice('Camera', [['bubble', 'Bubble'], ['full', 'Full'], ['hidden', 'Hidden']], options.layout.mode, mode => camera.move({ mode })));
    drawModes();
    // The panel looks at the recording once a second, and only while it can be seen itself.
    const look = setInterval(() => { if (!document.hidden && state.surface !== 'camera') say('recorder', { type: 'peek' }); }, 1000);
    say('recorder', { type: 'peek' });
    const host = state.sending && el('p.soft', { style: { textAlign: 'center' } }, 'Uploading to ' + state.sending + ' at the same time');
    /** A button that throws the recording away asks for a second press. */
    const twice = (cls, text, really, type) => {
      let sure;
      const b = el(cls, { onclick: () => { if (sure) return say('recorder', { type }); sure = true; b.textContent = really; setTimeout(() => { sure = false; b.textContent = text; }, 3000); } }, text);
      return b;
    };
    const halt = el('button.pill.wide.record', { onclick: () => say('recorder', { type: 'stop' }) }, el('span.square'), 'Stop', written('Stops the recording'));
    const tools = state.surface === 'browser' && pageTools(['draw', 'Draw'], ['hide', 'Hide']);
    const bare = el('button.pill.wide', { hidden: true, onclick: () => chrome.runtime.sendMessage({ to: 'background', type: 'uncover' }) }, 'Record it as it is');
    const again = twice('button.pill', 'Start over', 'Really start over?', 'restart'), drop = twice('button.pill.danger', 'Discard', 'Really discard?', 'discard');
    let drawn = '', early;
    return {
      root: [clock, meter, left, host, warn, bare, halt, el('div.pair', {}, pause, state.hasMic ? el('div.device', { style: { gridTemplateColumns: '1fr' } }, mute) : el('button.pill', { disabled: true }, icon('mic', true), 'No mic')), stage, modes, tools && tools.root, el('div.pair', {}, again, drop)].filter(Boolean),
      first: halt,
      onpage() { if (tools) tools.draw(); },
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
        left.textContent = size(bytes) + (!limit ? '' : s.seconds < 10 || !rate ? ' of ' + size(limit) : bytes > limit * OUTGROWN ? '. Too long for ' + size(limit) + ' in one piece; it can go in parts.' : bytes > limit ? '. OPR will make it fit ' + size(limit) + '.' : more < 3600 ? ' of ' + size(limit) + ', about ' + (more < 90 ? Math.round(more / 10) * 10 + ' s' : Math.round(more / 60) + ' min') + ' left' : ' of ' + size(limit));
        bare.hidden = !s.still;
        const told = s.still ? 'The picture stands still, the sound goes on: what you have hidden could be seen now. The page was loaded anew, or another one is shown. Hide it again and press Esc, go back, or record it as it is.' : s.warning ?? '';
        warn.hidden = !told;
        if (warn.textContent !== told) warn.textContent = told;
        level.style.height = s.muted ? 0 : Math.min(100, Math.sqrt(s.levels?.mic ?? 0) * 100) + '%';
        if (camera && s.mode && s.mode !== options.layout.mode) { options.layout.mode = s.mode; camera.draw(); drawModes(); }
        const now = s.phase + s.muted;
        if (now === drawn) return;
        drawn = now;
        pause.replaceChildren(icon(s.phase === 'paused' ? 'play' : 'pause'), s.phase === 'paused' ? 'Resume' : 'Pause');
        sign.replaceChildren(icon('mic', s.muted));
        label.textContent = s.muted ? 'Muted' : 'Mic on';
        mute.setAttribute('aria-pressed', String(!s.muted));
      },
      peek(picture) { const old = shown.src; shown.src = URL.createObjectURL(picture); shown.hidden = false; if (old) URL.revokeObjectURL(old); },
      leave() { clearInterval(look); camera?.leave?.(); if (shown.src) URL.revokeObjectURL(shown.src); },
    };
  },

  saving: () => ({ root: [el('p.soft', { style: { textAlign: 'center', padding: '60px 0' } }, 'Saving')] }),

  result: (take, why) => result(take, why),

  list() {
    const box = el('div');
    listTakes(state.busy).then(takes => box.replaceChildren(...(takes.length ? [...takes.map(row), el('p.soft', { style: { padding: '12px' } }, size(takes.reduce((n, t) => n + t.bytes, 0)) + ' on this computer')] : [el('p.soft', {}, 'Nothing recorded yet.')])));
    const back = round('back', 'Back', () => show('home'));
    return { first: back, root: [head('Recordings', back), box] };
  },

  settings() {
    const pick = (label, key, values) => el('label.field', {}, label, el('select', { onchange: e => keep({ [key]: values.find(v => String(v[0]) === e.target.value)[0] }) }, ...values.map(([v, text]) => el('option', { value: v, selected: options[key] === v }, text))));
    const check = (label, on, change) => el('label.field', {}, label, el('input', { type: 'checkbox', checked: on, onchange: e => change(e.target.checked) }));
    const { url = '', token = '' } = options.server ?? {}, address = el('input', { type: 'url', value: url, placeholder: 'https://' }), secret = el('input', { type: 'password', value: token, autocomplete: 'off' });
    const connect = async () => {
      if (!address.value.trim()) { keep({ server: null, uploadLive: false }); return tell('Links are off'); }
      const base = address.value.trim().replace(/\/+$/, '');
      try {
        const { protocol, hostname } = new URL(base);
        if (protocol !== 'https:' && hostname !== 'localhost') return tell('The address has to begin with https://');
        const r = await fetch(base + '/api/check', { headers: { authorization: 'Bearer ' + secret.value.trim() } });
        if (!r.ok) throw new Error(r.status === 401 ? 'The password is not right' : 'The server answered ' + r.status);
        // Connecting allows nothing to leave the computer: that takes a press on Upload, or the switch on the start page.
        keep({ server: { url: base, token: secret.value.trim() }, uploadLive: false });
        tell('Connected. Nothing is uploaded until you ask for it.');
      } catch (e) { tell(e instanceof TypeError ? 'No share server was found there' : e.message); }
    };
    const back = round('back', 'Back', () => show('home'));
    return { first: back, root: [head('Settings', back),
      pick('Countdown', 'countdown', [[0, 'None'], [3, '3 seconds'], [5, '5 seconds']]),
      pick('Quality', 'look', [['small', 'Smallest files'], ['auto', 'Automatic'], ['sharp', 'Sharpest']]),
      pick('Frames per second', 'fps', [[30, '30'], [60, '60, larger files']]),
      check('Show where you click, in a recorded tab', options.rings, on => keep({ rings: on })),
      check('Remove noise and echo from the voice', options.cleanVoice, on => keep({ cleanVoice: on })),
      el('h2', {}, 'Shortcuts'),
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
  if (data.type === 'permitted') { keep(asked?.kind === data.want ? asked.change : { [data.want + 'On']: true }); asked = null; notice = null; show('home'); look(); }
  if (data.type === 'link') screen.link?.(data);
  if (data.type === 'peek') screen.peek?.(data.picture);
  if (data.type === 'onpage') {
    if ('mode' in data) drawing = data.mode;
    if (data.failed) tell("Click OPR's button in the toolbar on that page first.");
    looked().then(() => screen.onpage?.());
  }
  if (data.type !== 'state') return;
  answered();
  const before = state;
  state = data.state;
  // The panel would be in the picture.
  if (side && before.phase === 'choosing' && state.phase === 'countdown' && ['monitor', 'window'].includes(state.surface)) return window.close();
  const wanted = VIEWS[state.phase];
  if (wanted) { if (view !== wanted) show(wanted); else screen.update?.(state); return; }
  if (state.take && state.take.id !== before.take?.id) { chrome.storage.session.remove('fresh'); return show('result', state.take, state.note); }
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
