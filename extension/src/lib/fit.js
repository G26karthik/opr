// How a recording is made to fit a number of bytes. The recording itself is the first pass: its bytes say where the picture is busy.
//
// Measured with test/quality on 1080p scenes (text similarity at rest, bytes): scrolling text at full size and quantiser 36: 0.977, 376 kB;
// at two thirds of the size and quantiser 34: 0.784, 961 kB. A scaled copy moves by parts of a pixel, which the encoder cannot follow.
// So text is never made smaller. Video is: two thirds at 34 looks like full size at 40 and takes a quarter less.

export const BASE = 21; // the quantiser of recordings
const FINEST = 20; // finer than this only copies the noise of the original
export const HALVES = 12; // steps of the quantiser that halve the bytes of a screen; 6 would be the textbook value
/** Mean quantiser above which a copy is not offered. What stands still gets 3 steps less: at 34 code is clean, at 38 readable, at 42 not. */
export const READABLE = 37;
/** The same for video at full size: beyond it a smaller picture looks better. */
export const COARSE = 34;
const LEAST = 25000; // video bits per second below which nothing useful is left

/** Bytes of a finished file that are neither picture nor sound data. */
const tables = probe => 2048 + probe.pictures * 10 + probe.packets * 4.2 + probe.seconds * 12;

/**
 * `probe`: {videoBytes, soundBytes, pictures, packets, seconds}. {copy: true} when it fits as it is, {videoBytes} for the budget of the
 * video, null when the target is out of reach.
 */
export function plan(probe, target, mayCopy = true) {
  const other = tables(probe) + probe.soundBytes, videoBytes = Math.floor((target - other) * 0.985);
  if (mayCopy && probe.videoBytes + other <= target) return { copy: true };
  // Not even half the size or half the pictures would make up for this.
  if (videoBytes * 8 < LEAST * probe.seconds || BASE + HALVES * Math.log2(probe.videoBytes / videoBytes) > READABLE + 14) return null;
  return { videoBytes, scale: 1 };
}

/** Seconds of this recording that fit and stay readable: a guess from its own bytes, and from what a pass learned about them. */
export const fitting = (probe, target, factor = 1) => probe.seconds * target / (probe.videoBytes * factor / 2 ** ((READABLE - BASE) / HALVES) + tables(probe) + probe.soundBytes);

/** The next way after one that came out too coarse; null when there is none. `smooth`: video rather than text. */
export function coarser(steps, qp, smooth) {
  if (!smooth) return steps.fps ? null : { ...steps, fps: 15 };
  if (qp <= COARSE || steps.scale < 0.6) return null;
  return { ...steps, scale: steps.scale === 1 ? 2 / 3 : 0.5 };
}

/**
 * Which pictures stay at `fps` a second: one per interval, always the one that stands still afterwards, so that what is read is the latest,
 * and every one that changed much: scrolling in larger steps costs more, not less. What goes is every other picture of a face.
 */
export function keep(pictures, scale, fps) {
  if (!fps) return pictures.map(() => true);
  const sizes = pictures.map(p => p.size).sort((a, b) => a - b), much = 2.5 * sizes[sizes.length >> 1], step = scale / fps;
  let due = 0;
  return pictures.map((p, i) => {
    const stay = !i || p.key || p.size > much || p.ts >= due - step / 4 || p.dur >= step * 0.9;
    if (stay) due = Math.max(due, p.ts) + step;
    return stay;
  });
}

/**
 * Chooses the quantiser so that the video ends at its budget. Every picture's bytes are predicted from those it had in the recording; how
 * far that is off is learned on the way.
 */
export class Rate {
  spent = 0;
  sum = 0;
  count = 0;
  /** `shares`: bytes of every picture in the recording. `factor`: what an earlier pass learned. */
  constructor(budget, shares, factor = 1) {
    this.budget = budget;
    this.left = shares.reduce((a, b) => a + b, 0);
    this.seen = [factor * this.left * 0.02, this.left * 0.02]; // the first guess weighs as much as 2% of the video
    this.all = [0, 0];
    this.exact = this.wanted();
  }

  get factor() { return this.seen[0] / this.seen[1]; }
  wanted() { return Math.min(51, Math.max(FINEST, BASE + HALVES * Math.log2(Math.max(1e-6, this.factor * this.left / Math.max(this.budget - this.spent, this.budget * 1e-3))))); }

  /** Pictures that stay long enough to be read get more, those that rush by less. */
  qp(seconds, key) {
    this.exact += Math.min(0.5, Math.max(-0.5, this.wanted() - this.exact));
    this.sum += this.exact;
    this.count++;
    return Math.min(51, Math.max(FINEST, Math.round(this.exact) + (seconds >= 0.25 ? -3 : 1) - (key ? 1 : 0)));
  }

  /** An encoded picture of `bytes`, which was coded at `exact` and had `share` bytes in the recording. */
  packet(bytes, share, exact) {
    this.spent += bytes;
    this.left -= share;
    const expected = share / 2 ** ((exact - BASE) / HALVES), fade = 0.99;
    this.seen = [this.seen[0] * fade + bytes, this.seen[1] * fade + expected];
    this.all = [this.all[0] + bytes, this.all[1] + expected];
  }

  /** Whether the budget is missed even if everything that is left were coded at `limit`. */
  hopeless(limit) { return this.spent + this.factor * this.left / 2 ** ((limit - BASE) / HALVES) > this.budget * 1.03; }

  get mean() { return this.count ? this.sum / this.count : this.exact; }
}

/** Which packets lie in pauses: at least 40 dB below the voice and below -45 dBFS, for a tenth of a second or more. */
export function quietPackets(levels) {
  const loud = [...levels].sort((a, b) => a - b)[Math.floor(levels.length * 0.95)], most = Math.min(0.0056, loud / 100), quiet = Array(levels.length).fill(false);
  for (let i = 0; i < levels.length;) {
    let j = i;
    while (j < levels.length && levels[j] < most) j++;
    // One packet on each side stays, so that the voice fades as it did.
    if (j - i >= 5) quiet.fill(true, i ? i + 1 : 0, j === levels.length ? j : j - 1);
    i = Math.max(j, i + 1);
  }
  return quiet;
}

/** How much a picture loses by being halved: large for text, small for video. `pixels`: RGBA of w x h, both even. */
export function detail(pixels, w, h) {
  let lost = 0;
  const g = i => pixels[i * 4 + 1];
  for (let y = 0; y < h; y += 2) for (let x = 0; x < w; x += 2) {
    const i = y * w + x, a = g(i), b = g(i + 1), c = g(i + w), d = g(i + w + 1), m = (a + b + c + d) / 4;
    lost += Math.abs(a - m) + Math.abs(b - m) + Math.abs(c - m) + Math.abs(d - m);
  }
  return lost / (w * h);
}
export const SMOOTH = 1;
