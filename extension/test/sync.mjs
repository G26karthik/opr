// Sound against picture: the scene shows a white square and starts a tone at every full second. Positive: the sound is late.
import { execFileSync } from 'node:child_process';
/** When tones begin and when the square turns white, in seconds of the file. */
// `only` listens to the scene's own 1 kHz tone, for takes in which a microphone beeps too.
export function marks(file, only = false) {
  const raw = (...a) => execFileSync('ffmpeg', ['-v', 'error', '-i', file, ...a, '-'], { maxBuffer: 1 << 30, stdio: ['ignore', 'pipe', 'ignore'] });
  const pcm = raw('-map', '0:a', '-ac', '1', '-ar', '48000', '-af', 'aresample=async=1:first_pts=0' + (only ? ',highpass=f=850:p=2,highpass=f=850:p=2,lowpass=f=1200:p=2,lowpass=f=1200:p=2' : ''), '-f', 's16le'), on = [];
  for (let i = 1, quiet = 1e9; i < pcm.length / 2; i++) { if (Math.abs(pcm.readInt16LE(i * 2)) > 600) { if (quiet > 12000) on.push(i / 48000); quiet = 0; } else quiet++; }
  const times = JSON.parse(execFileSync('ffprobe', ['-v', 'error', '-select_streams', 'v', '-show_entries', 'frame=pts_time', '-of', 'json', file], { maxBuffer: 1 << 28 })).frames.map(f => +f.pts_time);
  const px = raw('-map', '0:v', '-vf', 'crop=iw/60:ih/40:iw/80:ih/60,scale=1:1,format=gray', '-fps_mode', 'passthrough', '-f', 'rawvideo'), white = [];
  for (let i = 1; i < px.length; i++) if (px[i] > 128 && px[i - 1] <= 128) white.push(times[i]);
  return { tones: on, flashes: white };
}
/** `joins`: where parts were put together. A square that is white there did not turn white in that moment. */
export function sync(file, only = false, joins = []) {
  const { tones: on, flashes } = marks(file, only), white = flashes.filter(w => !joins.some(j => Math.abs(w - j) < 0.02));
  return white.map(w => { const a = on.reduce((b, t) => Math.abs(t - w) < Math.abs(b - w) ? t : b, 1e9); return Math.round((a - w) * 1000); }).filter(d => Math.abs(d) < 480);
}
if (process.argv[1].endsWith('sync.mjs')) console.log('sound late by (ms):', sync(process.argv[2], !!process.argv[3]).join(' '));
