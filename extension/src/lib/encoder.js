import { concat, videoEntry, view } from './mp4.js';

const STALL = 2500; // ms without output after which an encoder counts as dead; browsers' encoders can go silent without an error

/** H.264 High at the lowest level that allows this size. */
export function codecFor(w, h) {
  const blocks = Math.ceil(w / 16) * Math.ceil(h / 16);
  return 'avc1.6400' + (blocks <= 3600 ? '1f' : blocks <= 8192 ? '28' : blocks <= 22080 ? '32' : '33');
}

/** Ways to encode, best first. A quality set per picture is what keeps files small; where that is missing, the rate has to do. */
export async function encoders(w, h, fps, latencyMode = 'realtime') {
  const ways = [];
  for (const [hardwareAcceleration, bitrateMode] of [['prefer-hardware', 'quantizer'], ['prefer-software', 'quantizer'], ['prefer-hardware', 'variable'], ['prefer-software', 'variable']]) {
    const config = { codec: codecFor(w, h), width: w, height: h, framerate: fps, latencyMode, bitrateMode, hardwareAcceleration, avc: { format: 'avc' },
      ...(bitrateMode === 'variable' && { bitrate: Math.round(w * h * fps * 0.03) }) };
    if ((await VideoEncoder.isConfigSupported(config).catch(() => null))?.supported) ways.push(config);
  }
  return ways;
}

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
  #sent = []; // when each picture went in, for the watchdog
  #way = 0;

  constructor(w, h, fps, output, trouble = () => {}) { Object.assign(this, { w, h, fps, output, trouble }); }

  /** Starts an encoder and waits for its first picture: the first hardware encoder of a browser session needs about five seconds. */
  async start(frame) {
    this.ways = await encoders(this.w, this.h, this.fps);
    for (; this.#way < this.ways.length; this.#way++) {
      this.#open(true);
      try {
        this.encoder.encode(frame, { keyFrame: true, avc: { quantizer: 30 } });
        await Promise.race([this.encoder.flush(), new Promise((_, no) => setTimeout(no, 12000, new Error('no output')))]);
        if (this.entries.length) { this.#warming = false; return; }
      } catch (e) { this.trouble('encoder ' + this.kind + ' does not start: ' + e); }
      this.#close();
    }
    throw new Error('No H.264 encoder works in this browser.');
  }

  #warming = false;
  get kind() { const c = this.ways?.[this.#way]; return c ? c.hardwareAcceleration.slice(7) + ' ' + c.bitrateMode : 'none'; }
  get busy() { return this.encoder?.state !== 'configured' || this.encoder.encodeQueueSize > 3; }

  #open(warming) {
    this.#warming = warming;
    this.#sent = [];
    const own = this.encoder = new VideoEncoder({
      error: e => { if (own === this.encoder) this.#replace(String(e)); },
      output: (chunk, meta) => {
        if (own !== this.encoder) return;
        const config = meta?.decoderConfig;
        if (config && (!this.current || !same(view(config.description), this.current))) {
          this.current = view(config.description).slice();
          this.entries.push(videoEntry(config, this.w, this.h));
        }
        this.#sent.shift();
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
    this.lost += this.#sent.length;
    this.#close();
    // The software encoder is the way out; when that one dies too, start it again.
    const next = this.ways.findIndex((c, i) => i > this.#way && c.hardwareAcceleration === 'prefer-software');
    if (next > 0) this.#way = next;
    this.trouble('encoder replaced by ' + this.kind + ': ' + why);
    this.#open(false);
  }

  encode(frame, us, { key, qp }) {
    const own = new VideoFrame(frame, { timestamp: Math.round(us) + LEAD });
    try {
      this.encoder.encode(own, { keyFrame: key || this.wantsKey, avc: { quantizer: qp } });
      this.wantsKey = false;
      this.#sent.push(performance.now());
    } catch (e) { this.#replace(String(e)); } finally { own.close(); }
  }

  /** Call regularly. */
  watch() { if (this.#sent.length && performance.now() - this.#sent[0] > STALL) this.#replace('no output'); }

  async finish() {
    if (this.encoder.state === 'configured') await Promise.race([this.encoder.flush().catch(() => {}), new Promise(r => setTimeout(r, 4000))]);
    this.lost += this.#sent.length;
    this.#close();
  }
}

/** The warm-up picture has time 0, so the recording starts later on the encoder's clock. */
const LEAD = 1e6;
const same = (a, b) => a.length === b.length && a.every((x, i) => x === b[i]);
