// While parts of a page are hidden, OPR's script in that page shows a small seal in the corner. The recorder takes only pictures that carry it.
// A page that was loaded anew, another tab, a page that took OPR's script away: in all of these it is missing from the very first picture, and no message can come too late.
const BARS = '101100011010', BAR = 0.004, HIGH = 0.006; // in parts of the width, so it does not matter at which size the page is recorded
const NEAR = 16; // a seal that is being faded into something else is none

/** For the page: a CSS background. */
export const SEAL = `linear-gradient(90deg,${[...BARS].map((b, i) => `${b === '1' ? '#fff' : '#000'} ${i * BAR * 100}vw ${(i + 1) * BAR * 100}vw`)}) 0 0/${BARS.length * BAR * 100}vw ${HIGH * 100}vw no-repeat`;

const small = new OffscreenCanvas(BARS.length, 1).getContext('2d', { willReadFrequently: true });
small.imageSmoothingEnabled = false;
let whole;

/** The picture with the seal painted over, or null when it has none. The given one stays open. */
export function unseal(frame) {
  const { displayWidth: w, displayHeight: h } = frame, wide = Math.ceil(w * BAR * BARS.length) + 1, high = Math.ceil(w * HIGH) + 1;
  // Only the corner is read back: the whole picture takes milliseconds. Colour is stored for two by two pixels, so its sizes are even.
  const { x, y, width } = frame.visibleRect, even = n => 2 * Math.ceil(n / 2);
  const corner = new VideoFrame(frame, { visibleRect: { x, y, width: even(width * BAR * BARS.length), height: even(width * HIGH) } });
  small.drawImage(corner, 0, width * HIGH / 2, width * BAR * BARS.length, 1, 0, 0, BARS.length, 1);
  corner.close();
  const { data } = small.getImageData(0, 0, BARS.length, 1);
  for (let i = 0; i < data.length; i++) if (i % 4 < 3 && Math.abs(data[i] - (BARS[i >> 2] === '1' ? 255 : 0)) > NEAR) return null;
  if (whole?.canvas.width !== w || whole.canvas.height !== h) whole = new OffscreenCanvas(w, h).getContext('2d', { alpha: false });
  whole.drawImage(frame, 0, 0);
  // The line of the page just below it, drawn up over it.
  whole.drawImage(frame, 0, high, wide, 1, 0, 0, wide, high);
  return new VideoFrame(whole.canvas, { timestamp: frame.timestamp });
}
