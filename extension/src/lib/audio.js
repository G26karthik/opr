// Sound: resampling, mixing on the media timeline, silent packets. The rules are those of the desktop engine (crates/engine/src/audio.rs).

export const RATE = 48000;
const SLIP = 480; // blocks within 10 ms of the expected place are appended, the difference is absorbed one sample per block
const RING = 1 << 19; // about 11 s per source
const KNEE = 0.8;
const FADE = 240;
const GAP = 5e4; // us; a stamp further off than this is no jitter but a hole: following it slowly would play what comes after the hole too early

/**
 * Places the blocks of several sources on the media timeline and sums them. Holes become silence. A device clock that runs fast or
 * slow is corrected by stretching blocks by one sample, so drift never builds up. Chrome's own encoder would close every hole and
 * bring everything after it too early.
 */
export class Mixer {
  next = 0;
  sources = new Map();

  source(name) {
    let s = this.sources.get(name);
    if (!s) this.sources.set(name, s = { left: new Float32Array(RING), right: new Float32Array(RING), end: null, due: null, gain: 1, peak: 0, hole: 0 });
    return s;
  }

  /** `time` is the media time (us) of the first sample. */
  push(name, time, left, right = left) {
    const s = this.source(name), n = left.length;
    // The stamps jitter under load; the placement follows them slowly, and a drifting clock still pulls it along.
    const start = s.due !== null && Math.abs(time - s.due) < GAP ? s.due + (time - s.due) / 32 : time;
    s.due = start + n / RATE * 1e6;
    const at = Math.round(start * RATE / 1e6), off = s.end === null ? Infinity : at - s.end;
    if (at - this.next > RING - 2 * RATE) return; // a broken stamp; it would silence the source until then
    if (off > SLIP && s.end !== null) s.hole += off / RATE * 1000;
    let from = at, length = n;
    if (Math.abs(off) <= SLIP) {
      from = s.end;
      if (Math.abs(off) > 1 && n >= 64) length += Math.sign(off);
    }
    const first = Math.max(0, this.next - from, off < -SLIP ? s.end - from : 0);
    for (let i = first; i < length; i++) {
      const k = from + i & RING - 1;
      let l, r;
      if (length === n) { l = left[i]; r = right[i]; } else {
        const x = i * (n - 1) / (length - 1), j = Math.min(n - 2, Math.floor(x)), f = x - j;
        l = left[j] + (left[j + 1] - left[j]) * f;
        r = right[j] + (right[j + 1] - right[j]) * f;
      }
      s.left[k] = Number.isFinite(l) ? l : 0;
      s.right[k] = Number.isFinite(r) ? r : 0;
      s.peak = Math.max(s.peak, Math.abs(s.left[k]), Math.abs(s.right[k]));
    }
    s.end = Math.max(s.end ?? 0, from + length);
  }

  /** The next `frames` samples. */
  pull(frames) {
    const left = new Float32Array(frames), right = new Float32Array(frames);
    for (const s of this.sources.values()) {
      const to = s.muted ? 0 : 1;
      for (let i = 0; i < frames; i++) {
        const k = this.next + i & RING - 1;
        // A switched microphone fades within 5 ms, so that it does not click.
        if (s.gain !== to) s.gain = to ? Math.min(1, s.gain + 1 / FADE) : Math.max(0, s.gain - 1 / FADE);
        left[i] += s.left[k] * s.gain;
        right[i] += s.right[k] * s.gain;
        s.left[k] = s.right[k] = 0;
      }
    }
    for (let i = 0; i < frames; i++) { left[i] = limit(left[i]); right[i] = limit(right[i]); }
    this.next += frames;
    return [left, right];
  }

  /** The loudest sample of a source since the last call. */
  level(name) {
    const s = this.source(name), peak = s.peak;
    s.peak = 0;
    return peak;
  }
}

/** Identity up to the knee; above it the magnitude approaches 1 with a matching slope. */
export function limit(x) {
  const m = Math.abs(x);
  if (m <= KNEE) return x;
  const u = (m - KNEE) / (1 - KNEE);
  return Math.sign(x) * (KNEE + (1 - KNEE) * u / (1 + u));
}

/** Brings a source that runs at another rate to 48 kHz with a windowed sinc. */
export class Resampler {
  constructor(rate, channels) {
    const gcd = (a, b) => b ? gcd(b, a % b) : a, g = gcd(rate, RATE);
    this.up = RATE / g;
    this.down = rate / g;
    this.taps = 32;
    this.phase = 0;
    this.tail = Array.from({ length: channels }, () => new Float32Array(this.taps));
    const cut = Math.min(1, RATE / rate) * 0.94, half = this.taps / 2;
    this.table = Array.from({ length: this.up }, (_, p) => {
      const h = Float32Array.from({ length: this.taps }, (_, i) => {
        const x = i - half + 1 - p / this.up, w = Math.cos(Math.PI * x / (2 * half)) ** 2;
        return Math.abs(x) >= half ? 0 : w * (x === 0 ? cut : Math.sin(Math.PI * cut * x) / (Math.PI * x));
      });
      const sum = h.reduce((a, b) => a + b);
      return h.map(v => v / sum);
    });
  }

  run(planes) {
    const n = planes[0].length, count = Math.ceil((n * this.up - this.phase) / this.down);
    const out = planes.map((plane, c) => {
      const input = new Float32Array(this.taps + n), y = new Float32Array(Math.max(0, count));
      input.set(this.tail[c]);
      input.set(plane, this.taps);
      for (let i = 0; i < count; i++) {
        const at = this.phase + i * this.down, j = Math.floor(at / this.up), h = this.table[at % this.up];
        let sum = 0;
        for (let k = 0; k < this.taps; k++) sum += input[j + 1 + k] * h[k];
        y[i] = sum;
      }
      this.tail[c] = input.slice(n);
      return y;
    });
    this.phase += count * this.down - n * this.up;
    return out;
  }
}

/** A packet that holds nothing, by the length of its frame: stereo AAC-LC, and Opus. */
export const SILENT = { 1024: Uint8Array.of(0x21, 0x10, 0x04, 0x60, 0x8c, 0x1c), 960: Uint8Array.of(0xfc, 0xff, 0xfe) };
/** Three steps of 16-bit samples: some sound cards dither while nothing plays. */
const INAUDIBLE = 3 / 32768;

/** Replaces packets that hold only silence. The encoder spends as much on silence as on music: 43 MB an hour at 96 kbit/s. */
export class Silence {
  recent = [];
  blocks = 0;
  packets = 0;
  constructor(priming, frame = 1024) { this.priming = priming; this.frame = frame; }

  /** Notes a block on its way into the encoder. */
  block(...planes) {
    this.recent.push(planes.every(p => p.every(x => Math.abs(x) < INAUDIBLE)));
    this.blocks++;
    if (this.recent.length > 64) this.recent.shift();
  }

  /** Passes a packet from the encoder on, or the silent one in its place. */
  packet(data) {
    // The transform of a packet covers two blocks; one more on each side stays untouched, so that the encoder's windows fit together.
    const start = (this.packets++ - 1) * this.frame - this.priming, oldest = this.blocks - this.recent.length;
    const silent = block => block < 0 || (this.recent[block - oldest] ?? false);
    for (let b = Math.floor(start / this.frame); b <= Math.floor((start + 4 * this.frame - 1) / this.frame); b++) if (!silent(b)) return data;
    return SILENT[this.frame];
  }
}
