// Which parts of a recording stay when parts are cut out of it. A part, or span, is [from, to] in seconds.

const LEAST = 0.05; // what is shorter holds nothing anybody would miss

/** What is left between `start` and `end` once `cuts`, in any order and possibly overlapping, are taken out. */
export function kept(start, end, cuts = []) {
  const left = [];
  let at = start;
  for (const [a, b] of [...cuts].sort((x, y) => x[0] - y[0])) {
    if (Math.min(a, end) - at > LEAST) left.push([at, Math.min(a, end)]);
    at = Math.max(at, b);
  }
  if (end - at > LEAST) left.push([at, end]);
  return left;
}

export const total = spans => spans.reduce((n, [a, b]) => n + b - a, 0);

/** The spans between `from` and `to` seconds of what is left. */
export function between(spans, from, to) {
  const out = [];
  let before = 0;
  for (const [a, b] of spans) {
    const x = a + Math.max(0, from - before), y = Math.min(b, a + to - before);
    if (y - x > 0.001) out.push([x, y]);
    before += b - a;
  }
  return out;
}

/**
 * The loudness below which a packet counts as silence: 30 dB under the speech, or, where the microphone hisses, twice the hiss (the quietest twentieth),
 * as long as that stays 18 dB under the speech.
 */
export function silence(levels) {
  const sorted = [...levels].sort((a, b) => a - b), at = share => sorted[Math.floor(sorted.length * share)] ?? 0, loud = at(0.95);
  return Math.max(0.002, Math.min(0.01, loud / 30), Math.min(loud / 8, at(0.05) * 2));
}

/** Where nothing was heard (`quiet`) and nothing moved (`still`) for `least` seconds, less a moment at both ends. Null means no sound at all. */
export function waits(quiet, still, least = 3, lead = 0.7, tail = 0.5) {
  const out = [];
  for (const [a, b] of still) for (const [c, d] of quiet ?? [[a, b]]) {
    const from = Math.max(a, c), to = Math.min(b, d);
    if (to - from >= least) out.push([from + lead, to - tail]);
  }
  return out;
}
