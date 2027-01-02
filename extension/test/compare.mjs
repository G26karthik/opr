// Reads the picture numbers a scene writes into its bottom left corner.
import { execFileSync } from 'node:child_process';
import { ffprobe } from './chrome.mjs';

/** [{at, n}] for every picture of a 1920 x 1080 recording. */
export function numbers(file) {
  const px = execFileSync('ffmpeg', ['-v', 'error', '-i', file, '-map', '0:v', '-vf', 'scale=1920:1080,crop=192:16:0:1064,scale=12:1:flags=area,format=gray', '-fps_mode', 'passthrough', '-enc_time_base', 'demux', '-f', 'rawvideo', '-'], { maxBuffer: 1 << 28 });
  return ffprobe(file, '-select_streams', 'v', '-show_entries', 'frame=pts_time').frames.map((f, i) => ({ at: +f.pts_time, n: Array.from({ length: 12 }, (_, k) => px[i * 12 + k] > 128 ? 1 << k : 0).reduce((a, b) => a + b) }));
}
