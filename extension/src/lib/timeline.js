// Times are microseconds. "Arrival time" is this thread's performance clock; "media time" is the position in the recording.

/** Maps arrival time to media time; pauses take no media time. */
export class Timeline {
  spans = [];
  start(now) { this.spans.push({ from: now, to: Infinity, base: this.length(now) }); }
  stop(now) { if (this.running) this.spans.at(-1).to = now; }
  /** Media time at which the running part begins. */
  get base() { return this.spans.at(-1).base; }
  get running() { return this.spans.at(-1)?.to === Infinity; }
  /** Media time of an arrival time, or null when nothing was being recorded then. */
  at(time) {
    const s = this.spans.findLast(s => time >= s.from);
    return s && time <= s.to ? s.base + time - s.from : null;
  }
  length(now) {
    const s = this.spans.at(-1);
    return s ? s.base + Math.max(0, Math.min(now, s.to) - s.from) : 0;
  }
}

/** Differences beyond these come from another clock, not from a delay: packets are often late, but never much earlier than the quickest. */
const FOREIGN = 5e5, EARLY = 3e4;

/**
 * Chrome stamps pictures and sound with different clocks. Each stream is placed on the arrival clock by its smallest delay.
 * Seen in Chrome 159: the first sound packet of some takes carried the clock of the page, the rest that of the worker. Only the later half of
 * the first second counts: the stamps count samples, so when Chrome loses some while it starts, everything after that has a longer delay than
 * the first few packets, for good. Stamps of one clock only go up; where they go down, another clock ends.
 */
export function clockOffset(pairs) {
  let i = pairs.length - 1, least = pairs[i][1] - pairs[i][0];
  for (; i > pairs.length >> 1 && pairs[i - 1][0] < pairs[i][0]; i--) least = Math.min(least, pairs[i - 1][1] - pairs[i - 1][0]);
  return least;
}

const WINDOW = 3e6;
/** Follows the offset of a running stream: the smallest delay of the last 3 to 6 seconds, so that lost sound and a drifting clock are followed too. */
export class StreamClock {
  constructor(offset, now) { this.old = this.young = offset; this.since = now; this.turn = now + WINDOW; this.strange = []; this.last = -Infinity; }
  /** When a packet stamped `stamp` would have arrived without any extra delay. */
  place(stamp, arrival) {
    const delay = arrival - stamp, offset = Math.min(this.old, this.young), extra = delay - offset;
    if (extra > FOREIGN || extra < -EARLY) {
      // A single foreign stamp is replaced by the arrival; when they stay, the stream has changed its clock. Packets that waited while this
      // thread was held up are only late: their stamps go on, and their delay shrinks from one to the next.
      this.strange.push([stamp, arrival]);
      if (this.strange.length > 20) this.strange.shift();
      const [first] = this.strange;
      if (this.strange.length === 20 && Math.abs(delay - (first[1] - first[0])) < EARLY) { this.old = this.young = clockOffset(this.strange); this.strange = []; this.last = stamp; return stamp + this.old; }
      if (extra < 0 || stamp <= this.last) return arrival;
      this.last = stamp;
      return stamp + offset;
    }
    this.strange = [];
    this.last = stamp;
    if (arrival > this.turn) { this.old = this.young; this.young = delay; this.turn = arrival + WINDOW; }
    if (arrival > this.since) this.young = Math.min(this.young, delay); // what came before was heard when the offset was decided
    return stamp + Math.min(this.old, this.young);
  }
}
