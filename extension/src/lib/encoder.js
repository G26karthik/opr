import { concat, videoEntry, view } from './mp4.js';

const MOST = 8; // pictures that may be under way: they are kept until they come out, and there are not many to be had
const STALL = 2500; // ms without output after which an encoder counts as dead; browsers' encoders can go silent without an error. Doubled
// with every one that is replaced for it: on a busy computer an encoder may just be slow, and a new one is no faster.

/** H.264 High at the lowest level that allows this size. */
export function codecFor(w, h) {
  const blocks = Math.ceil(w / 16) * Math.ceil(h / 16);
  return 'avc1.6400' + (blocks <= 3600 ? '1f' : blocks <= 8192 ? '28' : blocks <= 22080 ? '32' : '33');
}

/**
 * Ways to encode, best first. A quality set per picture is what keeps files small. Chrome's software encoder only takes a rate, but told that
 * the picture holds detail it stays between clean and just readable by itself (test/codec.mjs), so the rate works like a coarse quality.
 * Without that hint, scrolling text gets three times as large and is blurred. `avoid`: names of ways that did not work before.
 */
export async function encoders(w, h, fps, avoid = []) {
  const ways = [], software = ['prefer-software', 'variable'], hardware = ['prefer-hardware', 'variable'];
  for (const [hardwareAcceleration, bitrateMode] of [['prefer-hardware', 'quantizer'], ['prefer-software', 'quantizer'], ...(w * h > 2.5e6 ? [hardware, software] : [software, hardware])]) {
    const config = { codec: codecFor(w, h), width: w, height: h, framerate: fps, latencyMode: 'realtime', bitrateMode, hardwareAcceleration, avc: { format: 'avc' },
      ...(bitrateMode === 'variable' && { contentHint: 'detail', bitrate: rateFor(24, w, h) }) };
    if (avoid.includes(nameOf(config))) continue;
    if ((await VideoEncoder.isConfigSupported(config).catch(() => null))?.supported) ways.push(config);
  }
  return ways;
}

const nameOf = c => c.hardwareAcceleration.slice(7) + ' ' + c.bitrateMode;

/** The rate at which the software encoder comes out near a quantiser: 24 is as fine as it gets, 35 as coarse. Two steps halve it. */
export const rateFor = (qp, w, h) => Math.round(Math.max(0.1, 6 / 2 ** ((Math.min(35, Math.max(24, qp)) - 24) / 2)) * w * h);

/** The parameter sets of an avcC as they stand inside a stream. */
export function parameterSets(avcC) {
  const b = view(avcC), out = [];
  let at = 5;
  for (const mask of [31, 255]) {
    for (let n = b[at++] & mask; n > 0; n--) {
      const size = b[at] << 8 | b[at + 1];
      out.push(Uint8Array.of(0, 0, size >> 8, size), b.subarray(at + 2, at + 2 + size));
      at += 2 + size;
    }
  }
  return concat(out);
}

/**
 * A video encoder that survives the death of the one it started with. `output` gets {data, us, key, entry}; `entries` are the sample
 * descriptions so far.
 */
export class PictureEncoder {
  entries = [];
  lost = 0;
  avoid = []; // names of ways that do not work on this computer
  #patience = STALL;
  #alive = 0; // when something came out last
  #sent = []; // pictures that went in and have not come out: {own, key, qp, at}
  #way = 0;

  constructor(w, h, fps, output, trouble = () => {}) { Object.assign(this, { w, h, fps, output, trouble }); }

  /** Starts an encoder and waits for its first picture: the first hardware encoder of a browser session needs about five seconds. */
  async start(frame) {
    this.ways = await encoders(this.w, this.h, this.fps, this.avoid);
    if (!this.ways.length) this.ways = await encoders(this.w, this.h, this.fps);
    for (; this.#way < this.ways.length; this.#way++) {
      const software = this.ways[this.#way].hardwareAcceleration === 'prefer-software'; // there is nothing better to change to
      this.#open(true);
      try {
        this.encoder.encode(frame, { keyFrame: true, avc: { quantizer: 30 } });
        await Promise.race([this.encoder.flush(), new Promise((_, no) => setTimeout(no, software ? 40000 : 12000, new Error('no output')))]);
        if (this.entries.length) { this.#warming = false; return; }
      } catch (e) { this.trouble('encoder ' + this.kind + ' does not start: ' + e); this.avoid.push(this.kind); }
      this.#close();
    }
    throw new Error('No H.264 encoder works in this browser.');
  }

  #warming = false;
  get kind() { const c = this.ways?.[this.#way]; return c ? nameOf(c) : 'none'; }
  get busy() { return this.encoder?.state !== 'configured' || this.encoder.encodeQueueSize > 3 || this.#sent.length >= MOST; }

  #open(warming) {
    this.#warming = warming;
    this.#sent = [];
    this.steps = undefined; // a new encoder starts at its full rate
    const own = this.encoder = new VideoEncoder({
      error: e => { if (own === this.encoder) this.#replace(String(e)); },
      output: (chunk, meta) => {
        if (own !== this.encoder) return;
        this.#alive = performance.now();
        const config = meta?.decoderConfig;
        if (config && (!this.current || !same(view(config.description), this.current))) {
          this.current = view(config.description).slice();
          this.entries.push(videoEntry(config, this.w, this.h));
        }
        this.#sent.shift()?.own.close();
        if (this.#warming) return;
        let data = new Uint8Array(chunk.byteLength);
        chunk.copyTo(data);
        // The header of an unfinished file only knows the first encoder. A later one carries its parameters in its key frames.
        if (chunk.type === 'key' && this.entries.length > 1) data = concat(parameterSets(this.current), data);
        this.output({ data, us: chunk.timestamp - LEAD, key: chunk.type === 'key', entry: this.entries.length - 1 });
      },
    });
    this.encoder.configure(this.ways[this.#way]);
    if (!warming) this.wantsKey = true;
  }

  #close() { try { if (this.encoder.state !== 'closed') this.encoder.close(); } catch {} }

  #replace(why) {
    const kept = this.#sent;
    this.#close();
    // The software encoder is the way out; when that one dies too, start it again.
    const next = this.ways.findIndex((c, i) => i > this.#way && c.hardwareAcceleration === 'prefer-software');
    if (next > 0) this.#way = next;
    this.trouble('encoder replaced by ' + this.kind + ': ' + why);
    this.#open(false);
    // What the old one never gave back goes into the new one, at its own time: hiding the camera must not get lost, for example.
    for (const k of kept) if (k.again) this.#drop(k); else { k.again = true; this.#put(k); }
  }

  #drop(k) { this.lost++; k.own.close(); }

  #put(k) {
    this.#sent.push(k);
    k.at = performance.now();
    try {
      this.encoder.encode(k.own, { keyFrame: k.key || this.wantsKey, avc: { quantizer: k.qp } });
      this.wantsKey = false;
    } catch (e) { this.#replace(String(e)); }
  }

  encode(frame, us, { key, qp }) {
    this.#put({ own: new VideoFrame(frame, { timestamp: Math.round(us) + LEAD }), key, qp });
  }

  /** Where the quality cannot be set per picture, the rate goes down with the size that is left: by the steps the scheduler saves. */
  economise(steps) {
    const way = this.ways[this.#way];
    if (way.bitrateMode !== 'variable' || steps === this.steps || this.encoder.state !== 'configured') return;
    this.steps = steps;
    this.encoder.configure(this.ways[this.#way] = { ...way, bitrate: rateFor(24 + steps, this.w, this.h) });
  }

  /** Call regularly. */
  watch() {
    if (!this.#sent.length || performance.now() - Math.max(this.#sent[0].at, this.#alive) < this.#patience) return;
    this.#patience *= 2;
    this.#replace('no output');
  }

  async finish() {
    for (const last of [false, true]) {
      if (this.encoder.state === 'configured') {
        let out = false;
        const began = performance.now(), all = this.encoder.flush().catch(() => {}).then(() => { out = true; });
        // As long as something comes out it is only slow.
        while (!out && performance.now() - Math.max(began, this.#alive) < Math.max(4000, this.#patience)) await Promise.race([all, new Promise(r => setTimeout(r, 100))]);
      }
      if (!this.#sent.length || last) break;
      this.#replace('no output at the end');
    }
    for (const k of this.#sent.splice(0)) this.#drop(k);
    this.#close();
  }
}

/** The warm-up picture has time 0, so the recording starts later on the encoder's clock. */
const LEAD = 1e6;
const same = (a, b) => a.length === b.length && a.every((x, i) => x === b[i]);
