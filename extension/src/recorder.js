// The hidden document that holds the screen, the microphone and the camera. It outlives the panel and the service worker.
import { channel, say } from './lib/talk.js';
import { saveTake, updateTake } from './lib/library.js';
import { LAYOUT } from './lib/compose.js';

const SILENT = 0.004; // about -48 dBFS
let state = { phase: 'idle' };
let worker, streams = [], options, starting, uploads = 0, run = 0;
let avoid = []; // encoders that did not work on this computer
const fastest = {}; // the smallest delay of pictures seen so far, by kind of source: on a busy computer a take may have no quick one

function set(change) {
  const before = state.phase;
  state = { ...state, ...change };
  say('panel', { type: 'state', state });
  if (state.phase !== before || change.left) chrome.runtime.sendMessage({ to: 'background', type: 'phase', phase: state.phase, left: state.left, id: state.take?.id }).catch(() => {});
}

function newWorker() {
  const own = worker = new Worker('worker.js', { type: 'module' });
  worker.onmessage = ({ data }) => { if (own === worker) heard[data.type]?.(data); };
  worker.onerror = e => heard.error({ message: e.message ?? 'The recorder stopped working.' });
  worker.postMessage({ type: 'warm', avoid });
}

const readable = track => new MediaStreamTrackProcessor({ track }).readable;
const running = () => ['recording', 'paused'].includes(state.phase);

function release() {
  streams.flatMap(s => s.getTracks()).forEach(t => t.stop());
  streams = [];
}

/** Back to the start, with a fresh worker whose encoder is warm. */
function reset(change = {}) {
  run++;
  release();
  worker?.terminate();
  newWorker();
  set({ phase: 'idle', left: 0, warning: null, ...change });
  leaveWhenAlone();
}

const heard = {
  avoid({ name }) { avoid = [...new Set([...avoid, name])]; },
  ready(info) { ({ avoid } = info); set({ info }); starting?.ready(); },
  started({ w, h }) { starting = null; set({ phase: 'recording', left: 0, info: { ...state.info, w, h } }); },
  // The picture ended: the user pressed "Stop sharing" or closed the tab.
  ended() { if (running()) orders.stop(); else starting?.fail(new Error('Sharing was stopped before the recording began.')); },
  status({ seconds, bytes, levels }) {
    const quiet = 'mic' in levels && !state.muted && levels.mic < SILENT ? (state.quiet ?? 0) + 0.2 : 0;
    const warning = lost.size ? 'The ' + [...lost].join(' and the ') + (lost.size > 1 ? ' are' : ' is') + ' gone. The recording goes on without.' : quiet > 5 ? 'No sound from the microphone.' : state.missing ?? null;
    set({ seconds, bytes, levels, quiet, warning });
  },
  peek({ picture }) { say('panel', { type: 'peek', picture }); },
  lost({ name }) { if (name !== 'tab' && running()) { lost.add(DEVICES[name].title); regain(); } },
  full() { if (running()) { set({ note: 'The disk is almost full, so the recording was ended.' }); orders.stop(); } },
  trouble({ message }) { console.warn(message); set({ log: [...(state.log ?? []), message].slice(-20) }); },
  async done(take) {
    release();
    take = { ...take, title: options.title, created: options.created };
    fastest[state.surface] = Math.min(fastest[state.surface] ?? Infinity, take.delay);
    const saved = saveTake(take).catch(e => console.warn(e)), old = worker;
    // The upload goes on beside the next recording.
    if (options.share) old.onmessage = async ({ data }) => {
      if (data.type !== 'shared') return;
      await saved;
      old.terminate();
      if (data.url) await updateTake(take.id, { link: data.url }).catch(e => console.warn(e));
      say('panel', { type: 'link', id: take.id, url: data.url, error: data.error });
      uploads--;
      leaveWhenAlone();
    };
    await saved;
    set({ phase: 'done', take });
    if (options.share) { uploads++; worker = null; }
    reset();
  },
  async error({ message }) {
    if (starting) return starting.fail(new Error(message));
    // What was recorded stays playable; the panel repairs it once the worker has let go of the file.
    release();
    worker.terminate();
    await new Promise(r => setTimeout(r, 500));
    reset({ error: 'The recording was interrupted (' + message + '). What was recorded until then is kept.', take: null });
  },
};

const pad = n => String(n).padStart(2, '0');
function names(d) {
  const day = d.getFullYear() + '-' + pad(d.getMonth() + 1) + '-' + pad(d.getDate()), time = [d.getHours(), d.getMinutes(), d.getSeconds()].map(pad);
  return { id: day.replaceAll('-', '') + '-' + time.join('') + '-' + Math.random().toString(36).slice(2, 6), title: 'Recording ' + day + ' ' + time[0] + '.' + time[1], created: d.getTime() };
}

const exact = id => id && id !== 'default' ? { deviceId: { exact: id } } : {};

async function openMicrophone() {
  const clean = options.cleanVoice !== false;
  const s = await navigator.mediaDevices.getUserMedia({ audio: { ...exact(options.mic), echoCancellation: clean, noiseSuppression: clean, autoGainControl: clean } });
  streams.push(s);
  return readable(s.getAudioTracks()[0]);
}

async function openCamera() {
  const s = await navigator.mediaDevices.getUserMedia({ video: { ...exact(options.camera), width: { ideal: 1280 }, height: { ideal: 720 }, frameRate: { ideal: 30 } } });
  streams.push(s);
  return readable(s.getVideoTracks()[0]);
}

// Chrome draws a tab that is smaller than this larger for the recording, so its text gets sharper than on the screen itself.
const LARGEST = { sharp: [2560, 1600] };

const openScreen = ([width, height] = LARGEST[options.look] ?? [1920, 1200]) => navigator.mediaDevices.getDisplayMedia({
  video: { displaySurface: options.source ?? 'browser', frameRate: { ideal: options.fps, max: options.fps }, width: { max: width }, height: { max: height } },
  // Without these, Chrome treats the sound of a tab like a phone call: mono, with echo and noise removed.
  audio: { echoCancellation: false, noiseSuppression: false, autoGainControl: false, channelCount: 2 },
  systemAudio: 'include', windowAudio: 'system', surfaceSwitching: 'include', selfBrowserSurface: 'exclude', monitorTypeSurfaces: 'include',
});

/**
 * Until the recording begins, Chrome is asked for one more picture again and again: a new copy of the track gets one at once. A page at rest
 * sends a single picture, often 70 ms late, and the worker would take that for the normal delay and put the sound beside the wrong picture.
 */
async function keepFresh(track, mine) {
  while (mine === run && track.readyState === 'live' && !running()) {
    const copy = track.clone(), reader = readable(copy).getReader();
    reader.read().then(({ value }) => value?.close(), () => {});
    await new Promise(r => setTimeout(r, 60));
    reader.cancel().catch(() => {});
    copy.stop();
  }
}

const orders = {
  hello() { say('panel', { type: 'state', state }); },

  async start(wanted) {
    if (state.phase !== 'idle') return;
    options = { fps: 30, look: 'auto', countdown: 3, ...wanted, layout: { ...LAYOUT, ...wanted.layout }, ...names(new Date()) };
    const only = options.source === 'camera'; // no screen at all: the camera fills the picture
    options.layout.mode = only ? 'full' : 'bubble';
    lost.clear();
    set({ phase: 'choosing', seconds: 0, bytes: 0, warning: null, error: null, note: null, take: null, muted: false, quiet: 0, missing: null, log: [], info: null });
    const mine = ++run;
    try {
      const screen = only ? null : await openScreen().catch(e => { throw e.name === 'NotAllowedError' ? null : e; });
      if (screen) streams.push(screen);
      const picture = screen?.getVideoTracks()[0], sound = screen?.getAudioTracks()[0], missing = [];
      const [mic, camera] = await Promise.all([
        options.mic && openMicrophone().catch(e => { missing.push('microphone (' + e.message + ')'); }),
        options.camera && openCamera().catch(e => { missing.push('camera (' + e.message + ')'); }),
      ]);
      const ready = new Promise((yes, no) => { starting = { ready: yes, fail: no }; });
      ready.catch(() => {});
      if (only && !camera) throw new Error('The camera did not start: ' + missing.join());
      const video = picture ? readable(picture) : null;
      const { id, title, fps, look, layout, share, target } = options, surface = only ? 'camera' : picture.getSettings().displaySurface;
      worker.postMessage({ type: 'open', options: { id, title, fps, look, layout, share, target, avoid, known: fastest[surface] }, video, sound: !!(sound || mic) }, video ? [video] : []);
      if (picture) keepFresh(picture, mine);
      for (const [name, stream] of [['tab', sound && readable(sound)], ['mic', mic]]) if (stream) worker.postMessage({ type: 'sound', name, stream }, [stream]);
      if (camera) worker.postMessage({ type: 'camera', stream: camera }, [camera]);
      set({ phase: 'countdown', surface, mode: layout.mode, hasMic: !!mic, hasCamera: !!camera, sending: share ? new URL(share.url).host : null, missing: missing.length ? 'Recording without ' + missing.join(' and ') : null });
      // The countdown never ends before the encoder works.
      for (let left = options.countdown; left > 0; left--) {
        set({ left });
        await Promise.race([new Promise(r => setTimeout(r, 1000)), ready.then(() => new Promise(() => {}))]);
        if (mine !== run) return;
      }
      await ready;
      if (mine !== run) return;
      worker.postMessage({ type: 'go' });
    } catch (e) {
      if (mine !== run) return;
      starting = null;
      reset({ error: e ? String(e.message ?? e) : null });
    }
  },

  stop() {
    if (state.phase === 'countdown') { starting = null; return reset(); }
    if (!running()) return;
    set({ phase: 'saving' });
    worker.postMessage({ type: 'stop' });
  },
  pause() { if (state.phase === 'recording') { worker.postMessage({ type: 'pause' }); set({ phase: 'paused' }); } },
  resume() { if (state.phase === 'paused') { worker.postMessage({ type: 'resume' }); set({ phase: 'recording' }); } },
  mute({ on = !state.muted }) {
    if (!running() || !state.hasMic) return;
    worker.postMessage({ type: 'mute', name: 'mic', on }); set({ muted: on, quiet: 0 }); },
  layout({ layout }) {
    if (!running()) return;
    options.layout = layout;
    worker.postMessage({ type: 'layout', layout });
    if (layout.mode !== state.mode) set({ mode: layout.mode });
  },
  /** The shortcut: corner, full, hidden, and around again. */
  camera() {
    const { mode } = options?.layout ?? {}, modes = ['bubble', 'full', 'hidden'];
    if (running() && state.hasCamera && state.surface !== 'camera') orders.layout({ layout: { ...options.layout, mode: modes[(modes.indexOf(mode) + 1) % 3] } });
  },
  peek() { if (running()) worker.postMessage({ type: 'peek' }); },
  /** Throws a running recording away. */
  async discard() {
    if (!running()) return;
    const { id } = options, root = await navigator.storage.getDirectory();
    reset();
    for (let i = 0; i < 20; i++) try { await root.removeEntry(id + '.mp4'); break; } catch { await new Promise(r => setTimeout(r, 100)); } // the worker's lock ends a little later
  },
};

channel.onmessage = ({ data }) => { if (data.to === 'recorder') orders[data.type]?.(data); };

// A microphone or camera that comes back, or another one in its place, is used again.
const lost = new Set();
const DEVICES = {
  mic: { title: 'microphone', open: openMicrophone, send: stream => worker.postMessage({ type: 'sound', name: 'mic', stream }, [stream]) },
  camera: { title: 'camera', open: openCamera, send: stream => worker.postMessage({ type: 'camera', stream }, [stream]) },
};
async function regain() {
  for (const [kind, device] of Object.entries(DEVICES)) {
    if (!lost.has(device.title) || !running()) continue;
    const wanted = options[kind];
    let stream = await device.open().catch(() => null);
    if (!stream) { options[kind] = 'default'; stream = await device.open().catch(() => null); options[kind] = wanted; }
    // The recording may have ended meanwhile; then nothing may stay switched on.
    if (!running()) return release();
    if (stream) { lost.delete(device.title); device.send(stream); }
  }
}
navigator.mediaDevices.addEventListener('devicechange', regain);

/** Every open panel holds a lock. When none is left and nothing is being recorded, this document goes too. */
function leaveWhenAlone() {
  navigator.locks.request('panel', async () => {
    // A second panel waits behind this very request, so it does not hold a lock yet.
    const { pending } = await navigator.locks.query();
    if (pending.some(l => l.name === 'panel' && l.mode === 'shared')) return setTimeout(leaveWhenAlone, 1000);
    if (state.phase === 'idle' && !uploads) window.close();
  });
}

newWorker();
leaveWhenAlone();
say('panel', { type: 'state', state });
