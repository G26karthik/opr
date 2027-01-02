// One recording: pictures and sound in, a file out. Runs apart from every window, so a busy page cannot make it drop pictures.
// Only the user or the end of the picture ends a recording. Microphone, camera, tab sound and upload may fail and come back.
import { Mp4Writer } from './lib/mp4.js';
import { StreamClock, Timeline, clockOffset } from './lib/timeline.js';
import { Mixer, RATE, Resampler } from './lib/audio.js';
import { LOOKS, Scheduler } from './lib/scheduler.js';
import { PictureEncoder, encoders } from './lib/encoder.js';
import { SoundEncoder } from './lib/sound.js';
import { Composer, glide, place } from './lib/compose.js';
import { Uploader } from './lib/upload.js';
import { unseal } from './lib/seal.js';

const now = () => performance.now() * 1000;
const sleep = ms => new Promise(r => setTimeout(r, ms));
// On a slow computer the next picture is there before the last one is done. Without a turn for the others, the orders of the user, the sound
// and the saving would wait until there is a gap.
const { port1, port2 } = new MessageChannel(), turns = [];
port1.onmessage = () => turns.shift()();
const turn = () => new Promise(r => { turns.push(r); port2.postMessage(0); });
const SOUND_LAG = 400e3; // how far the mix stays behind the clock, for late packets
const SILENT = 5e6; // a source of sound that has sent nothing for this long is not waited for
const LATE = 9e5; // a picture may come this much later than it was taken and still get its own time, after a second without a change
const SAVE = 9e5; // how often everything there is goes to the disk: a crash loses about a second
const LOW_SPACE = 100e6;
const NO_PICTURE = 4e6; // a camera that is silent for this long counts as lost; twice as long after every opening that brought nothing
const UNSEALED = 1000; // milliseconds without the seal until the user is told; the picture stands still from the first one
const GLIDE = 280e3; // how long the camera takes from the corner to the full picture

/** Stands for the screen when only the camera is recorded, which then covers it. */
function blank() {
  const c = new OffscreenCanvas(1280, 720);
  c.getContext('2d', { alpha: false }).fillRect(0, 0, 1280, 720);
  return new VideoFrame(c, { timestamp: Math.round(now()) });
}

class Recording {
  timeline = new Timeline();
  mixer = new Mixer();
  readers = new Set();
  sounds = new Map();
  screen = null;
  camera = null;
  fresh = { screen: false, camera: false, layout: false };
  delay = { screen: Infinity, camera: Infinity };
  patience = NO_PICTURE;
  lastTs = -1;
  own = new Map(); // pictures in the encoder: when they were taken, by the clock of the screen (units of the track)
  looked = -Infinity;
  stats = { pictures: 0, skipped: 0, trouble: [] };
  timing = { pictureLate: 0, pictureMoved: 0, soundLate: {} }; // milliseconds: the longest wait of a picture and of sound, and how far a picture stands from its own time
  covered = new Set(); // where the camera's bubble has stood

  constructor(options) { Object.assign(this, options); }

  async open({ video, sound }) {
    const root = await navigator.storage.getDirectory(), handle = await root.getFileHandle(this.id + '.mp4', { create: true });
    this.file = await handle.createSyncAccessHandle();
    this.file.truncate(0);
    this.sound = sound ? await SoundEncoder.create(s => this.writer?.add(1, s), m => this.trouble(m)) : null;
    const first = new Promise((yes, no) => { this.firstPicture = yes; this.noPicture = no; setTimeout(no, 15000, new Error('The shared surface sent no picture.')); });
    if (video) this.read(video, f => this.onScreen(f)).then(() => { this.ended = true; postMessage({ type: 'ended' }); });
    else this.onScreen(blank());
    await first;
    this.firstAt = now();
    // On Linux that bar has been seen to open long after the capture began, later than the wait below: see go().
    this.late = !!video && navigator.userAgent.includes('Linux');
    // Chrome's own "sharing this tab" bar makes the tab smaller a moment after the capture has begun. The frame is chosen after that.
    for (let size = '', since = 0, began = now(); now() - since < 400e3 && now() - began < 2e6; await sleep(40)) {
      const s = this.screen.displayWidth + 'x' + this.screen.displayHeight;
      if (s !== size) { size = s; since = now(); }
    }
    await this.frame();
    if (this.share) this.upload = new Uploader({ ...this.share, title: this.title }, (at, size) => { const b = new Uint8Array(size); this.file.read(b, { at }); return b; });
    postMessage({ type: 'ready', w: this.w, h: this.h, encoder: this.encoder.kind, sound: this.sound?.config.codec ?? null, avoid: this.avoid });
  }

  /** The recording gets the size that the shared surface has now, and an encoder that is known to work. */
  async frame() {
    await this.encoder?.finish();
    this.file.truncate(0);
    // Even sizes, as H.264 stores colour for two by two pixels.
    const w = this.w = this.screen.displayWidth & ~1, h = this.h = this.screen.displayHeight & ~1;
    this.scheduler = new Scheduler(LOOKS[this.look] ?? LOOKS.auto, w, h, this.fps);
    this.composer = new Composer(w, h);
    this.encoder = Object.assign(new PictureEncoder(w, h, this.fps, s => this.onEncoded(s), m => this.trouble(m)), { avoid: this.avoid });
    const picture = new VideoFrame(this.composer.draw(this.screen, null), { timestamp: 0 });
    // What was started with the panel has a head start; a second one beside it would wait as long again for an encoder that is dead.
    const dead = await warming;
    if (dead && !this.avoid.includes(dead)) this.avoid.push(dead);
    await this.encoder.start(picture);
    picture.close();
    this.writer = new Mp4Writer((b, at) => this.file.write(b, { at }), [{ video: true, scale: 90000, w, h, entries: this.encoder.entries }, ...(this.sound ? [this.sound.track] : [])]);
  }

  trouble(message) { this.stats.trouble.push(message); postMessage({ type: 'trouble', message }); }

  async read(stream, take) {
    const reader = stream.getReader();
    this.readers.add(reader);
    try {
      for (;;) {
        const { value, done } = await reader.read();
        if (done) return;
        take(value);
        await turn();
      }
    } catch (e) { this.trouble('a source failed: ' + e); } finally { this.readers.delete(reader); }
  }

  /** When a picture was taken, on the arrival clock: the smallest delay of its source is taken for the delay of all. */
  taken(frame, source) {
    if (source === 'screen' && this.delay.screen === Infinity && this.known) {
      const known = this.known - performance.timeOrigin * 1000, delay = now() - frame.timestamp;
      if (Math.abs(delay - known) < 3e5) this.delay.screen = known; // the same clock as in earlier takes
    }
    this.delay[source] = Math.min(this.delay[source], now() - frame.timestamp);
    return frame.timestamp + this.delay[source];
  }

  onScreen(frame) {
    this.shot = this.taken(frame, 'screen');
    if (this.timeline.running) this.timing.pictureLate = Math.max(this.timing.pictureLate, (now() - this.shot) / 1000);
    // The tab that was chosen, or changed to, may be another one than OPR knows of. Looking costs time, so only when something is hidden in some tab.
    if (this.watch && !this.guard && now() - this.looked > 1e6) {
      this.looked = now();
      const clean = unseal(frame);
      if (clean) { clean.close(); this.guard = true; postMessage({ type: 'guarded' }); }
    }
    if (this.guard) {
      const clean = unseal(frame);
      this.unsealed?.close();
      this.unsealed = clean ? null : frame;
      if (!clean) { this.missing ??= setTimeout(() => this.stand(true), UNSEALED); return; }
      this.stand(false);
      frame.close();
      frame = clean;
    }
    this.screen?.close();
    this.screen = frame;
    this.fresh.screen = true;
    this.firstPicture?.();
    this.wake();
  }

  /** Whether the picture stands still because nobody vouches any more for what the user has hidden. */
  stand(still) {
    clearTimeout(this.missing);
    this.missing = still || null;
    if (still && !this.screen) return this.noPicture(new Error('What you have hidden is not in what you chose to record. Choose the tab in which you hid it, or show it all again there first.'));
    if (still !== !!this.still) postMessage({ type: 'still', on: this.still = still });
  }

  /** From now on only pictures with the seal of the page are taken, or, when the user says so, all. */
  setGuard(on) {
    this.guard = on;
    if (on) return;
    this.stand(false);
    const frame = this.unsealed;
    this.unsealed = null;
    if (!frame) return;
    this.fresh.layout = true; // it belongs to now, not to when it was held back
    this.onScreen(frame);
  }

  /** Stands for a camera; null switches it off. */
  setCamera(stream) {
    this.cameraReader?.cancel().catch(() => {});
    this.cameraReader = null;
    this.delay.camera = Infinity;
    if (!stream) { this.camera?.close(); this.camera = this.moving = this.at = null; this.fresh.layout = true; return; }
    const reader = this.cameraReader = stream.getReader(), gone = () => { this.setCamera(null); postMessage({ type: 'lost', name: 'camera' }); };
    let there = false;
    const tell = now => { if (now !== there) postMessage({ type: 'camera', there: there = now }); };
    this.cameraAlive = now();
    // A camera may be open and send nothing, for example when another program holds it. It is opened again.
    const watch = setInterval(() => { if (reader !== this.cameraReader || this.stopping) clearInterval(watch); else if (now() - this.cameraAlive > this.patience) { if (!this.camera) this.patience *= 2; gone(); } else if (now() - this.cameraAlive > 1e6) tell(false); }, 250);
    (async () => {
      for (;;) {
        const { value, done } = await reader.read().catch(() => ({ done: true }));
        if (done) break;
        if (reader !== this.cameraReader) { value.close(); break; }
        this.camera?.close();
        this.camera = value;
        this.cameraAlive = now();
        this.patience = NO_PICTURE;
        this.cameraShot = this.taken(value, 'camera');
        this.fresh.camera = true;
        tell(true);
        this.wake();
        await turn();
      }
      // A camera that was unplugged disappears from the picture instead of freezing in it.
      if (reader === this.cameraReader && !this.stopping) gone();
    })();
  }

  /** Encodes the newest pictures when the scheduler wants one; `urgent` does not wait for pictures that are still in the encoder. */
  wake(urgent = false) {
    if (!this.writer || !this.timeline.running) return;
    const time = now(), at = this.timeline.length(time), wait = this.scheduler.rest(at), box = this.camera && this.box(time);
    if (!urgent && (wait > 0 || this.encoder.busy)) {
      this.timer ??= setTimeout(() => { this.timer = null; this.wake(); }, Math.max(4, wait / 1000));
      return;
    }
    // A camera that fills the picture is the picture, and gets the quality of one.
    const filled = box && box.w === this.w && box.h === this.h;
    const newCamera = this.fresh.camera, seen = this.asked || this.fresh.layout || this.fresh.screen || newCamera && box;
    const hint = this.scheduler.tick(at, this.fresh.screen || this.fresh.layout || newCamera && filled, newCamera && !!box, this.force);
    if (!hint) return;
    // The same picture once more gets an early time: the next one may have been taken already, and only be on its way. It could not stand before this one.
    const shot = seen ? this.timeline.at(this.asked ?? (this.fresh.layout ? time : this.fresh.screen ? this.shot : this.cameraShot)) : Math.max(this.lastTs + 1e6 / this.fps, at - LATE);
    if (box && this.layout.mode === 'bubble' && !this.moving && this.covered.size < 200) this.covered.add([box.x / this.w, box.y / this.h, box.w / this.w, box.h / this.h].map(v => v.toFixed(3)).join());
    const own = seen && shot !== null && !this.asked && !this.fresh.layout && this.fresh.screen ? (shot - this.delay.screen) * 0.09 : undefined;
    this.asked = null;
    this.fresh.screen = this.fresh.camera = this.force = false;
    this.fresh.layout = !!this.moving; // goes on until the camera has arrived
    // Taken before the recording began or went on, it stands there. At its arrival it would push aside those that were taken since.
    this.lastTs = Math.max(this.lastTs + 1000, shot ?? this.timeline.base);
    if (shot !== null) this.timing.pictureMoved = Math.max(this.timing.pictureMoved, (this.lastTs - shot) / 1000);
    this.stats.pictures++;
    const same = this.screen.displayWidth === this.w && this.screen.displayHeight === this.h;
    const picture = !box && same ? this.screen : new VideoFrame(this.composer.draw(this.screen, this.camera, box, this.layout, newCamera), { timestamp: 0 });
    if (own !== undefined) this.own.set(Math.round(this.lastTs), own);
    this.encoder.encode(picture, this.lastTs, hint);
    if (picture !== this.screen) picture.close();
    if (this.moving) this.timer ??= setTimeout(() => { this.timer = null; this.wake(); }, 1000 / this.fps);
  }

  /** Where the camera is now, or null when it is hidden. */
  box(time) {
    const to = place(this.layout, this.w, this.h);
    if (!to) this.moving = null; // hidden on its way
    if (!this.moving) return this.at = to;
    const t = (time - this.moving.began) / GLIDE;
    if (t >= 1) this.moving = null;
    return this.at = t >= 1 ? to : glide(this.moving.from, to, t);
  }

  /** Dragging moves the camera at once; from the corner to the full picture it glides. */
  arrange(layout, asked) {
    const other = layout.mode !== this.layout.mode;
    // The change belongs to the moment of the press, however late this computer gets to it.
    if (other && asked) this.asked = Math.min(now(), Math.max(now() - 3e6, (asked - performance.timeOrigin) * 1000));
    if (other && this.at && layout.mode !== 'hidden') this.moving = { from: this.at, began: now() };
    this.layout = layout;
    this.fresh.layout = true;
    this.wake(other); // whoever hides the camera wants it gone now
  }

  /** A small picture of the screen for the panel, without the camera: that one the panel shows itself. */
  async peek() {
    if (!this.screen || !this.h) return;
    const c = this.small ??= new OffscreenCanvas(480, Math.round(480 * this.h / this.w));
    c.getContext('2d').drawImage(this.screen, 0, 0, c.width, c.height);
    postMessage({ type: 'peek', picture: await c.convertToBlob({ type: 'image/jpeg', quality: 0.7 }) });
  }

  onEncoded({ data, us, key, entry }) {
    this.scheduler.spent(data.length, key);
    this.writer.add(0, { data, ts: Math.round(us * 0.09), key, entry, own: this.own.get(us) });
    this.own.delete(us);
  }

  /** Reads one source of sound; a second call with the same name takes the place of the first. */
  addSound(name, stream) {
    const source = { held: [], clock: null, resampler: null };
    this.sounds.set(name, source);
    const put = ([data, arrival]) => {
      const length = data.numberOfFrames / data.sampleRate * 1e6, began = source.clock.place(data.timestamp, arrival) - length;
      let planes = [0, Math.min(1, data.numberOfChannels - 1)].map(planeIndex => {
        const p = new Float32Array(data.numberOfFrames);
        data.copyTo(p, { planeIndex, format: 'f32-planar' });
        return p;
      });
      if (data.sampleRate !== RATE) {
        if (source.resampler?.rate !== data.sampleRate) source.resampler = Object.assign(new Resampler(data.sampleRate, 2), { rate: data.sampleRate });
        planes = source.resampler.run(planes);
      }
      data.close();
      const at = this.timeline.at(began);
      source.heard = now();
      if (at === null) return;
      source.to = at + length;
      this.timing.soundLate[name] = Math.max(this.timing.soundLate[name] ?? 0, (arrival - began - length) / 1000);
      this.mixer.push(name, at, ...planes);
    };
    // The first second decides which clock the stamps belong to.
    source.release = () => {
      const held = source.held;
      source.held = null;
      if (!held?.length) return;
      source.clock = new StreamClock(clockOffset(held.map(([d, arrival]) => [d.timestamp, arrival])), held.at(-1)[1]);
      held.forEach(put);
    };
    this.read(stream, data => {
      const packet = [data, now()];
      if (!source.held) return put(packet);
      source.held.push(packet);
      if (packet[1] - source.held[0][1] > 1e6) source.release();
    }).then(() => { if (this.sounds.get(name) === source) postMessage({ type: 'lost', name }); });
  }

  /** Mixes and encodes the sound up to media time `until` (us). */
  mix(until) {
    if (!this.sound) return;
    if ([...this.sounds.values()].some(s => s.held?.length && now() - s.held[0][1] < 1.2e6) && !this.stopping) return;
    // What waited while this thread was held up is still to come; silence must not take its place.
    if (!this.stopping) for (const s of this.sounds.values()) if (now() - s.heard < SILENT) until = Math.min(until, s.to ?? until);
    while ((this.mixer.next + this.sound.frame) / RATE * 1e6 <= until) this.sound.encode(...this.mixer.pull(this.sound.frame));
  }

  async go() {
    // With a countdown these two seconds are long over. With none the size is not trusted before, or a black strip stays below the tab.
    while (this.late && now() - this.firstAt < 2e6) await sleep(40);
    while (Math.abs(this.screen.displayWidth - this.w) > 1 || Math.abs(this.screen.displayHeight - this.h) > 1) await this.frame();
    postMessage({ type: 'started', w: this.w, h: this.h });
    this.timeline.start(now());
    this.fresh.screen = true;
    this.saved = now();
    this.beat = setInterval(() => this.pulse(), 100);
    this.wake();
  }

  pause() { this.timeline.stop(now()); }

  resume() {
    this.timeline.start(now());
    this.fresh.screen = true;
    this.wake();
  }

  pulse() {
    this.beats = (this.beats ?? 0) + 1;
    this.wake();
    this.encoder.watch();
    this.mix(this.timeline.length(now()) - SOUND_LAG);
    if (now() - this.saved >= SAVE) this.save();
    if (this.target) { this.scheduler.used = this.writer.pos / this.target; this.encoder.economise(this.scheduler.saving); }
    if (this.beats % 100 === 1) navigator.storage.estimate().then(({ quota, usage }) => { if (quota - usage < LOW_SPACE) postMessage({ type: 'full' }); });
    if (this.beats % 2 === 0) postMessage({ type: 'status', seconds: this.timeline.length(now()) / 1e6, at: performance.timeOrigin + performance.now(), bytes: this.writer.pos, encoder: this.encoder.kind,
      levels: Object.fromEntries([...this.sounds.keys()].map(n => [n, this.mixer.level(n)])), sent: this.upload?.sent });
  }

  save() {
    this.saved = now();
    try {
      this.writer.fragment(this.timeline.length(this.saved) / 1e6);
      this.file.flush();
      this.upload?.push(this.writer.pos);
    } catch (e) {
      // Nothing more fits. What is on the disk stays playable.
      if (!this.broken) { this.broken = String(e); postMessage({ type: 'full', message: this.broken }); }
    }
  }

  async stop() {
    if (this.stopping) return;
    this.stopping = now();
    clearInterval(this.beat);
    this.timeline.stop(this.stopping);
    const length = this.timeline.length(this.stopping);
    if (this.sound && this.sounds.size) await sleep(120); // sound that is still on its way
    for (const r of [...this.readers, this.cameraReader]) r?.cancel().catch(() => {});
    for (const s of this.sounds.values()) s.release();
    this.mix(length + this.sound?.frame / RATE * 1e6);
    await Promise.all([this.encoder.finish(), this.sound?.finish()]);
    // How little a picture can be late is known only after some of them: on a busy computer the first ones were put too late.
    this.writer.finish(length / 1e6, this.delay.screen * 0.09);
    this.file.truncate(this.writer.pos);
    this.file.flush();
    const link = this.upload?.finish(this.writer.pos).then(({ url }) => ({ url }), e => ({ error: String(e.message ?? e) }));
    this.file.close();
    const { pictures, trouble } = this.stats;
    postMessage({ type: 'done', id: this.id, bytes: this.writer.pos, seconds: length / 1e6, w: this.w, h: this.h, pictures, trouble, lost: this.encoder.lost, timing: { ...this.timing, soundMissing: Object.fromEntries([...this.mixer.sources].map(([n, s]) => [n, s.hole])) }, encoder: this.encoder.kind, covered: [...this.covered].map(b => b.split(',').map(Number)), delay: this.delay.screen + performance.timeOrigin * 1000,
      savedMs: (now() - this.stopping) / 1000 });
    if (link) postMessage({ type: 'shared', id: this.id, ...await link, sharedMs: (now() - this.stopping) / 1000 });
  }
}

let recording, warming; // the first try of an encoder; ends with its name when it said nothing
const orders = {
  // The first hardware encoder of a browser session needs about five seconds, so one is started as soon as the panel opens. One that says
  // nothing for twelve is not used in this session.
  async warm({ avoid }) {
    const name = await (warming = tryOut(avoid));
    if (name) postMessage({ type: 'avoid', name });
  },
  async open({ options, video, sound }) { recording = new Recording(options); await recording.open({ video, sound }); },
  sound({ name, stream }) { recording?.addSound(name, stream); },
  camera({ stream }) { recording?.setCamera(stream); },
  layout({ layout, at }) { recording?.arrange(layout, at); },
  guard({ on }) { recording?.setGuard(on); },
  watch() { if (recording) recording.watch = true; },
  async peek() { await recording?.peek(); },
  mute({ name, on }) { if (recording) recording.mixer.source(name).muted = on; },
  async go() { await recording.go(); },
  pause() { recording.pause(); },
  resume() { recording.resume(); },
  async stop() { await recording.stop(); },
};

async function tryOut(avoid) {
  try {
    const [way] = await encoders(1280, 720, 30, avoid);
    if (!way) return;
    const e = new VideoEncoder({ output() {}, error() {} }), c = new OffscreenCanvas(1280, 720);
    c.getContext('2d').fillRect(0, 0, 1280, 720);
    e.configure(way);
    const f = new VideoFrame(c, { timestamp: 0 });
    e.encode(f, { keyFrame: true, ...(way.bitrateMode === 'quantizer' && { avc: { quantizer: 30 } }) });
    f.close();
    const works = await Promise.race([e.flush().then(() => true), sleep(12000)]);
    e.close();
    if (!works) return way.hardwareAcceleration.slice(7) + ' ' + way.bitrateMode;
  } catch (e) { console.warn('no warm encoder: ' + e); } // the recording finds a way of its own
}

onmessage = async ({ data }) => {
  try { await orders[data.type](data); } catch (e) { postMessage({ type: 'error', order: data.type, message: String(e?.message ?? e), stack: e?.stack }); }
};
