// Decides which pictures are encoded and at which quality: V1's rules (crates/engine/src/schedule.rs) for a browser, which already
// delivers a picture only when something changed, but not how much of it changed.
//
// Sustained heavy change raises the quantiser until the bitrate respects a cap. When the picture then comes to rest it is encoded once
// more at the normal quality, so that text is sharp when there is time to read it. Times are microseconds.

const SETTLE = 200e3; // quiet time after which the picture counts as settled
const MAX_GAP = 1000e3; // longest gap between two pictures: a crash loses little, and a stalled encoder is noticed
const MAX_GOP = 30e6; // longest distance between two key frames of a still screen
const BURST = 0.5; // seconds of bitrate at the cap that may be spent before the quality drops
const FILM = 3; // more steps once the picture has moved without a rest for 10 s: that is a film, not somebody scrolling, and nobody sees them
const WORST = 38; // whatever adds up, never coarser
const CAMERA_QP = 5; // a picture that only the camera changed needs less than text: at 26 the face is as good as it gets for its bytes (V1's docs/research/compression.md)

/** Times the size it has to fit, beyond which a recording can no longer be made to fit readably. */
export const OUTGROWN = 1.7;

export const LOOKS = {
  // Steps of the quantiser: 6 double the bitrate. `bits` per pixel and picture make the cap: 0.064 is 4 Mbit/s at 1080p30.
  small: { qp: 27, bits: 0.04, easy: 0.2, easySteps: 8, most: 12 },
  auto: { qp: 21, bits: 0.064, easy: 0.2, easySteps: 9, most: 14 },
  sharp: { qp: 19, bits: 0.2, easy: 0, easySteps: 0, most: 12 },
};

export class Scheduler {
  constructor(look, w, h, fps, keySeconds = 10) {
    Object.assign(this, look, { cap: look.bits * w * h * fps, step: 1e6 / fps, maxGop: keySeconds * fps });
    this.debt = this.easyDebt = this.cameraDebt = this.now = this.next = 0;
    this.last = this.lastKey = this.lastChange = null;
    this.moving = this.blurred = false;
    this.counted = true;
    this.gop = this.saving = this.cameraStep = this.film = 0;
  }

  /**
   * How much of the size it has to fit a recording has used, 0 to 1 and more. From 40 % on it economises step by step, first with the camera,
   * so that most recordings fit when they end and nothing has to be encoded again. Text at rest ends at 29, which is still clean.
   * A recording that has outgrown its size by far will not fit in one piece any more, and gets its full quality back.
   */
  set used(share) {
    const u = share > OUTGROWN ? 0 : Math.min(1, Math.max(0, (share - 0.4) / 0.6));
    this.saving = Math.round(8 * u);
    this.cameraStep = u === 0 ? 0 : 1e6 / (u < 0.35 ? 20 : 15);
  }

  /** How long from `now` no new picture is needed; half a step early is allowed, because pictures arrive with jitter. */
  rest(now) { return Math.max(0, this.next - this.step / 2 - now); }

  /** What to do at media time `now`: null, or {key, qp}. `screen` and `camera` say whether they have a new picture. */
  tick(now, screen, camera, force = false) {
    const seconds = Math.max(0, now - this.now) / 1e6, drain = (debt, limit) => Math.max(0, debt - limit * seconds);
    this.debt = drain(this.debt, this.cap);
    this.easyDebt = drain(this.easyDebt, this.cap * this.easy);
    this.cameraDebt = drain(this.cameraDebt, this.cap * this.easy);
    this.now = now;
    if (screen) {
      this.moving = this.lastChange !== null && now - this.lastChange < this.step * 1.5;
      this.lastChange = now;
    }
    // Alone, a camera picture would take the place of the screen picture that is on its way. It goes along with that one instead.
    if (camera && !screen && this.moving && now - this.lastChange < 2 * this.step) camera = false;
    if (camera && !screen && this.last !== null && now - this.last < this.cameraStep * 0.9) camera = false;
    const first = this.last === null, settled = now - (this.lastChange ?? now) >= SETTLE;
    const key = force || first || this.gop >= this.maxGop || now - this.lastKey >= MAX_GOP;
    const refine = settled && this.blurred;
    if (!(screen || camera || refine || first || force || now - this.last >= MAX_GAP)) return null;
    this.last = now;
    this.next = Math.max(this.next, now) + this.step;
    this.gop++;
    if (key) { this.lastKey = now; this.gop = 1; }
    // Every further third of a second at a limit costs one step.
    const steps = (debt, limit, most) => limit ? Math.min(most, Math.floor(Math.max(0, debt / limit - BURST) * 3)) : 0;
    const easy = steps(this.easyDebt, this.cap * this.easy, this.easySteps);
    this.film = Math.min(10, Math.max(0, this.film + (easy && easy === this.easySteps ? seconds : -3 * seconds)));
    const penalty = settled ? 0 : Math.min(this.most, steps(this.debt, this.cap, this.most) + easy + Math.floor(Math.max(0, this.film - 3) / 7 * FILM));
    const only = !screen && camera && !key && !refine;
    if (penalty) this.blurred = true; else if (!only) this.blurred = false;
    this.counted = !only;
    return { key, qp: Math.min(WORST, this.qp + this.saving + penalty + (only ? CAMERA_QP + steps(this.cameraDebt, this.cap * this.easy, this.most) : 0)) };
  }

  /** Reports the size of every encoded picture. A debt beyond the last step would keep the quality down long after the change. */
  spent(bytes, key) {
    if (key) return; // a key frame is no sign of heavy change
    const bits = bytes * 8, add = (debt, limit, steps) => Math.min(debt + bits, limit * (BURST + (steps + 1) / 3)), easy = this.cap * this.easy;
    if (!this.counted) { this.cameraDebt = add(this.cameraDebt, easy, this.most); return; }
    this.debt = add(this.debt, this.cap, this.most);
    this.easyDebt = add(this.easyDebt, easy, this.easySteps);
  }
}
