// Makes a new file from a recording: an exact cut, a copy that fits a size, or both. The recording itself is only read.
import { Mp4Writer, decoderConfig, readMp4, samplesOf, videoEntry } from './mp4.js';
import { SILENT } from './audio.js';
import { encoders, rateFor } from './encoder.js';
import { BASE, COARSE, HALVES, READABLE, Rate, SMOOTH, coarser, detail, fitting, keep, plan, quietPackets } from './fit.js';
import { silence, waits } from './spans.js';

const CUT_QP = 21; // the few pictures between a cut and the next key frame are encoded again, a little finer than they were

/** What lies between `start` and `end` (s): the pictures and sound packets to keep and their sizes. */
export async function open(file, start = 0, end = Infinity) {
  const movie = await readMp4(file);
  if (!movie) throw new Error('This recording holds no picture.');
  const [v, a] = [movie.tracks.find(t => t.video), movie.tracks.find(t => !t.video)];
  end = Math.min(end, movie.seconds);
  start = Math.min(Math.max(0, start), end - 0.05);
  const all = [...samplesOf(v)], from = start * v.scale, to = end * v.scale;
  const first = Math.max(0, all.findLastIndex(s => s.ts <= from)), pictures = all.slice(first).filter(s => s.ts < to);
  // The sound of a cut starts with the first packet that lies wholly behind it, so nothing from before the cut is in the file.
  const origin = a ? start * a.scale + a.skip : 0, head = a ? (start > 0 ? Math.ceil(origin / a.frame) : 0) : 0;
  const packets = a ? [...samplesOf(a)].slice(head, Math.ceil((end * a.scale + a.skip) / a.frame)) : [];
  const total = list => list.reduce((n, s) => n + s.size, 0);
  // A cut between two key frames needs a whole picture of its own at its start; the last one before it says how large that is.
  const whole = all[first].key ? 0 : all.slice(0, first).findLast(s => s.key).size;
  return {
    file, movie, v, a, all, first, pictures, packets, start, end, from,
    head, skip: a ? (start > 0 ? Math.round(a.frame - (head * a.frame - origin)) : a.skip) : 0,
    probe: { bytes: file.size, videoBytes: total(pictures) + whole, soundBytes: total(packets), pictures: pictures.length, packets: packets.length, seconds: end - start },
  };
}

/** Reads sample data in large steps: a file handle is slow for thousands of small ones. */
function reader(file) {
  let window = new Uint8Array(0), from = 0;
  return async (at, size) => {
    if (at < from || at + size > from + window.length) {
      from = at;
      window = new Uint8Array(await file.slice(at, at + Math.max(size, 4 << 20)).arrayBuffer());
    }
    return window.slice(at - from, at - from + size);
  };
}

/** Waits for events instead of timers, which browsers slow down to 4 ms and more. */
class Bell {
  #ring;
  ring = () => { this.#ring?.(); this.#ring = null; };
  async until(ready) { while (!ready()) await new Promise(r => { this.#ring = r; }); }
}

/** How loud every sound packet is (RMS), or null when that cannot be told. */
async function loudness({ a, packets, file }) {
  if (!a || !packets.length) return null;
  let config = { codec: 'opus', sampleRate: a.scale, numberOfChannels: 2 };
  if (a.frame === 1024) {
    // The decoder's configuration is the last but one part of the sample description.
    const e = a.entries[0], long = [2, 5].find(n => e[e.length - 3 - n - 1] === n && e[e.length - 3 - n - 2] === 5);
    if (!long) return null;
    config = { ...config, codec: 'mp4a.40.2', description: e.slice(e.length - 3 - long, e.length - 3) };
  }
  const levels = new Float32Array(packets.length), read = reader(file), bell = new Bell();
  let failed;
  const decoder = new AudioDecoder({
    error: x => { failed = x; bell.ring(); },
    output: d => {
      const pcm = new Float32Array(d.numberOfFrames), i = Math.round(d.timestamp / 1e6 * a.scale / a.frame);
      for (let c = 0; c < d.numberOfChannels; c++) { d.copyTo(pcm, { planeIndex: c, format: 'f32-planar' }); levels[i] = Math.max(levels[i], Math.sqrt(pcm.reduce((s, x) => s + x * x, 0) / pcm.length)); }
      d.close();
    },
  });
  decoder.ondequeue = bell.ring;
  decoder.configure(config);
  for (const [i, p] of packets.entries()) {
    await bell.until(() => decoder.decodeQueueSize < 64 || failed);
    if (failed) return null;
    decoder.decode(new EncodedAudioChunk({ type: 'key', timestamp: Math.round(i * a.frame / a.scale * 1e6), data: await read(p.at, p.size) }));
  }
  await decoder.flush().catch(x => { failed = x; });
  if (failed) return null;
  decoder.close();
  return levels;
}

/**
 * Quiet stretches between sentences become true silence, which costs 6 bytes a packet instead of 256. Only for copies that have to shrink;
 * the rest of the sound stays bit for bit what it was, so the voice does not suffer.
 */
async function hush(source) {
  const { a, packets, probe } = source;
  if (!a || a.frame !== 1024 || packets.length < 50) return;
  const levels = await loudness(source);
  if (!levels) return;
  const quiet = quietPackets(levels);
  source.packets = packets.map((p, i) => quiet[i] ? { ...p, size: SILENT[a.frame].length, silent: true } : p);
  probe.soundBytes = source.packets.reduce((n, p) => n + p.size, 0);
}

const EYE = [480, 270]; // pictures are compared at this size
const MOVED = 24; // more pixels than this have changed: a typed word, a pointer. A blinking text cursor is less.

/**
 * Where nothing is said and nothing moves, as parts that could be cut out. `covered`: where the camera's bubble was, as [x, y, width, height] in shares
 * of the picture; a face that moves there is not something that happens.
 */
export async function waiting(file, { covered = [], onProgress = () => {}, stopped = () => false } = {}) {
  const source = await open(file), { v, a, all, packets } = source;
  const levels = await loudness(source);
  let quiet = null;
  if (levels) {
    const most = silence(levels);
    const time = i => (i * a.frame - a.skip) / a.scale;
    quiet = [];
    for (let i = 0, from = null; i <= packets.length; i++) {
      if (i < packets.length && levels[i] < most) from ??= i;
      else if (from !== null) { quiet.push([time(from), time(i)]); from = null; }
    }
  }
  const eye = new OffscreenCanvas(...EYE).getContext('2d', { alpha: false, willReadFrequently: true });
  const still = [];
  let since = 0, seen = null;
  await decode(source, 0, all.length - 1, reader(file), (frame, s, i) => {
    if (stopped()) throw new DOMException('stopped', 'AbortError');
    eye.drawImage(frame, 0, 0, ...EYE);
    for (const [x, y, w, h] of covered) eye.fillRect(x * EYE[0] - 2, y * EYE[1] - 2, w * EYE[0] + 4, h * EYE[1] + 4); // black, the canvas's first colour
    const now = eye.getImageData(0, 0, ...EYE).data;
    let moved = !seen;
    for (let k = 1, n = 0; !moved && k < now.length; k += 4) if (Math.abs(now[k] - seen[k]) > 32) moved = ++n > MOVED;
    if (moved) {
      if (seen) still.push([since, s.ts / v.scale]);
      since = s.ts / v.scale;
      seen = now;
    }
    if (i % 30 === 0) onProgress(i / all.length);
  });
  still.push([since, source.end]);
  return waits(quiet, still);
}

/** Decodes the pictures from `first` to `last` (indices into `all`) and lends each one, in order, to `take`. */
async function decode({ v, all }, first, last, read, take) {
  const bell = new Bell(), frames = [], waiting = [];
  let failed, index = first;
  while (!all[index].key) index--;
  const decoder = new VideoDecoder({ error: e => { failed = e; bell.ring(); }, output: frame => { frames.push([frame, waiting.shift()]); bell.ring(); } });
  const consume = async enough => {
    while (waiting.length + frames.length > enough) {
      await bell.until(() => frames.length || failed);
      if (failed) throw failed;
      const [frame, i] = frames.shift();
      try { if (i >= first) await take(frame, all[i], i); } finally { frame.close(); }
    }
  };
  try {
    for (let entry = -1; index <= last; index++) {
      const s = all[index];
      if (s.entry !== entry) {
        if (entry >= 0) { const end = decoder.flush(); end.catch(() => {}); await consume(0); await end; }
        decoder.configure({ ...decoderConfig(v.entries[entry = s.entry], v.w, v.h), optimizeForLatency: true });
      }
      waiting.push(index);
      decoder.decode(new EncodedVideoChunk({ type: s.key ? 'key' : 'delta', timestamp: Math.round(s.ts / 0.09), data: await read(s.at, s.size) }));
      await consume(6);
    }
    const end = decoder.flush();
    end.catch(() => {});
    await consume(0);
    await end;
  } finally {
    frames.forEach(([f]) => f.close());
    if (decoder.state !== 'closed') decoder.close();
  }
}

/** One encoder for a whole pass; `output` gets {data, us, key}. */
async function encoder(w, h, fps, output) {
  const [way] = await encoders(w, h, fps), bell = new Bell(), rated = way?.bitrateMode === 'variable';
  if (!way) throw new Error('No H.264 encoder works in this browser.');
  let now;
  const e = { failed: null, entry: null };
  const encoder = new VideoEncoder({
    error: x => { e.failed = x; bell.ring(); },
    output: (chunk, meta) => {
      if (meta?.decoderConfig) e.entry = videoEntry(meta.decoderConfig, w, h);
      const data = new Uint8Array(chunk.byteLength);
      chunk.copyTo(data);
      output({ data, us: chunk.timestamp, key: chunk.type === 'key' });
      bell.ring();
    },
  });
  encoder.ondequeue = bell.ring;
  encoder.configure(way);
  e.encode = async (frame, us, key, quantizer) => {
    await bell.until(() => encoder.encodeQueueSize < 4 || e.failed);
    if (e.failed) throw e.failed;
    // A rate instead of a quality: it is only changed in steps that matter.
    if (rated && !(Math.abs(quantizer - now) < 2)) { now = quantizer; encoder.configure({ ...way, bitrate: rateFor(now, w, h) }); }
    const own = new VideoFrame(frame, { timestamp: us });
    encoder.encode(own, { keyFrame: key, ...(!rated && { avc: { quantizer } }) });
    own.close();
  };
  e.finish = async () => { await encoder.flush(); encoder.close(); if (e.failed) throw e.failed; };
  e.close = () => { if (encoder.state !== 'closed') encoder.close(); };
  return e;
}

/**
 * Writes the part of `file` between `start` and `end` to `out` (a sync access handle), in at most `target` bytes if given.
 * Returns {bytes, seconds, w, h, qp, how}, or {tooBig: true, fits} when it could not stay readable: `fits` seconds would.
 */
export async function remake(file, out, { start, end, target, readable = READABLE, onProgress = () => {}, stopped = () => false }) {
  const source = await open(file, start, end), { probe } = source;
  let steps = target ? plan(probe, target) : { copy: true }, lanesAllowed, best;
  const tooBig = made => ({ tooBig: true, qp: made?.qp, fits: Math.min(probe.seconds * 0.95, fitting(probe, target, made?.factor)) });
  if (!steps?.copy) { await hush(source); steps = plan(probe, target); }
  if (!steps) return tooBig();
  if (steps.copy) {
    const made = await copy([source], out);
    if (!target || made.bytes <= target) return made;
    steps = plan(probe, target, false);
    if (!steps) return tooBig();
  }
  // A pass that misses the budget has learned how the picture behaves; the next one starts from there.
  for (let pass = 0; pass < 5; pass++) {
    let made;
    try { made = await shrink(source, out, steps, onProgress, stopped, { limit: readable, lanesAllowed }); } catch (e) {
      // Graphics drivers limit how many encoders may run at once.
      if (e.name === 'AbortError' || lanesAllowed === 1) throw e;
      lanesAllowed = 1;
      continue;
    }
    best = made;
    if (made.coarse || made.qp > (made.smooth ? COARSE : readable) + 0.5) {
      const smaller = coarser(steps, made.qp, made.smooth);
      if (smaller) { steps = smaller; continue; }
      if (made.coarse || made.qp > readable + 0.5) return tooBig(made);
    }
    if (made.bytes <= target) return made;
    steps = { ...steps, videoBytes: Math.floor(steps.videoBytes * target / made.bytes * 0.99), factor: made.factor };
  }
  return tooBig(best);
}

/** The place of a sample description among those there are; a new one is added. */
function entryOf(entries, e) {
  const same = entries.findIndex(x => x.length === e.length && x.every((b, i) => b === e[i]));
  return same < 0 ? entries.push(e) - 1 : same;
}

function begin(source, out, entries) {
  out.truncate(0);
  const { v, a, skip } = source;
  return new Mp4Writer((b, at) => out.write(b, { at }), [{ video: true, scale: v.scale, w: v.w, h: v.h, entries }, ...(a ? [{ scale: a.scale, frame: a.frame, skip, entries: a.entries }] : [])], true);
}

/**
 * Adds the sound up to `seconds` of the new file, so that sound and picture lie side by side. `sources`: the parts that follow each other.
 * Before a cut the sound ends where the picture does, and goes on with the packet that belongs to that moment.
 */
function soundTrack(sources, writer, read) {
  const [{ a, start, skip }] = sources;
  let n = 0, next = 0, k = 0, before = 0;
  const add = async p => writer.add(1, { data: p && !p.silent ? await read(p.at, p.size) : SILENT[a.frame], ts: n++ * a.frame, key: true });
  const first = a && start > 0 ? add() : null;
  return async seconds => {
    await first;
    for (; a;) {
      const { packets } = sources[k], last = k === sources.length - 1, end = before + sources[k].end - sources[k].start;
      const until = last ? seconds : Math.min(seconds, end), lag = last ? 0 : skip;
      while (next < packets.length && (n * a.frame - lag) / a.scale < until) await add(packets[next++]);
      if (last || seconds < end) return;
      while ((n * a.frame - skip) / a.scale < end) await add(); // sound that ended early
      before = end;
      const part = sources[++k], into = (n * a.frame - skip) / a.scale - before;
      for (next = Math.round(((part.start + into) * a.scale + a.skip) / a.frame) - part.head; next < 0; next++) await add();
    }
  };
}

const done = (source, writer, out, more) => {
  const seconds = source.end - source.start;
  writer.finish(seconds);
  out.truncate(writer.pos);
  out.flush();
  return { bytes: writer.pos, seconds, w: source.v.w, h: source.v.h, ...more };
};

/** An exact cut. Only the pictures between a cut and the next key frame are encoded again; the rest is copied bit by bit. */
async function copy(sources, out) {
  const [{ v, file }] = sources, entries = [...v.entries], writer = begin(sources[0], out, entries);
  const read = reader(file), sound = soundTrack(sources, writer, reader(file));
  let before = 0, mark = 1;
  for (const source of sources) {
    const { all, first, pictures, from } = source, last = first + pictures.length - 1, base = Math.round(before * v.scale);
    let index = first;
    if (!all[first].key || all[first].ts < from - 1) {
      let next = first + 1;
      while (next <= last && !all[next].key) next++;
      const made = [], e = await encoder(v.w, v.h, 30, s => made.push(s));
      let n = 0;
      await decode(source, first, next - 1, read, (frame, s) => e.encode(frame, Math.max(0, Math.round((s.ts - from) / 0.09)), n++ === 0, CUT_QP));
      await e.finish();
      const entry = entryOf(entries, e.entry);
      for (const s of made) writer.add(0, { data: s.data, ts: base + Math.round(s.us * 0.09), key: s.key, entry });
      index = next;
    }
    for (; index <= last; index++) {
      const s = all[index], ts = base + Math.max(0, Math.round(s.ts - from));
      writer.add(0, { data: await read(s.at, s.size), ts, key: s.key, entry: s.entry });
      if (ts / v.scale >= mark) { await sound(mark); writer.fragment(); mark = Math.floor(ts / v.scale) + 1; }
    }
    before += source.end - source.start;
  }
  await sound(Infinity);
  return done({ ...sources[0], start: 0, end: before }, writer, out, { how: 'copy' });
}

/** The parts of `file` given as [[from, to], ...] in seconds, one after the other, in `out`. Nothing of what lies between is in it. */
export async function splice(file, out, spans) {
  const sources = [];
  for (const [from, to] of spans) sources.push(await open(file, from, to));
  return copy(sources, out);
}

const GOOD = 31; // the quantiser aimed at when choosing how much has to be encoded again
const LANES = 3; // hardware encoders side by side: 89 pictures a second with one, 152 with two, 193 with three

/** Encodes everything again, steered to `videoBytes`. Stretches between key frames are done side by side and share one budget. */
export async function shrink(source, out, { videoBytes, scale = 1, factor, fps }, onProgress, stopped, { limit = Infinity, lanesAllowed = LANES } = {}) {
  const { all, first, from } = source, side = n => Math.round(n * scale / 2) * 2, v = { ...source.v, w: side(source.v.w), h: side(source.v.h) };
  const last = first + source.pictures.length - 1, kept = keep(source.pictures, v.scale, fps);
  const stretches = [];
  for (let i = first; i <= last; i++) {
    const open = stretches.at(-1);
    if (!open || all[i].key && (i - open.first >= 290 || all[i].ts - all[open.first].ts >= 25 * v.scale)) stretches.push({ first: i, last: i, made: [], bytes: all[i].size });
    else { open.last = i; open.bytes += all[i].size; }
  }
  // Only as many stretches as needed are encoded again, the most expensive ones first. The others stay bit for bit what they are.
  let work = stretches, budget = videoBytes;
  if (scale === 1) {
    const saves = 1 - (factor ?? 1.1) / 2 ** ((GOOD - BASE) / HALVES), cost = s => s.bytes / (s.last - s.first + 1), cut = !all[first].key || all[first].ts < from - 1;
    let over = stretches.reduce((n, s) => n + s.bytes, 0) - videoBytes;
    const chosen = new Set(cut ? [stretches[0]] : []);
    for (const s of [...stretches].sort((a, b) => cost(b) - cost(a))) { if (over <= 0) break; chosen.add(s); over -= s.bytes * saves; }
    work = stretches.filter(s => chosen.has(s));
    budget -= stretches.reduce((n, s) => n + (chosen.has(s) ? 0 : s.bytes), 0);
  }
  const pictures = work.flatMap(s => source.pictures.slice(s.first - first, s.last - first + 1).filter((_, i) => kept[s.first - first + i]));
  const rate = new Rate(budget, pictures.map(s => s.size), factor);
  const look = new OffscreenCanvas(320, 180).getContext('2d', { willReadFrequently: true });
  let next = 0, taken = 0, looks = 0, lost = 0, coarse = false;

  const lane = async () => {
    const small = scale < 1 && new OffscreenCanvas(v.w, v.h), brush = small && Object.assign(small.getContext('2d', { alpha: false }), { imageSmoothingQuality: 'high' }), read = reader(source.file), sent = [];
    const e = await encoder(v.w, v.h, 30, s => { const [stretch, share, exact] = sent.shift(); rate.packet(s.data.length, share, exact); stretch.made.push(s); });
    try {
      for (let stretch; !coarse && (stretch = work[next++]);) {
        await decode(source, stretch.first, stretch.last, read, async (frame, s, i) => {
          if (stopped()) throw new DOMException('stopped', 'AbortError');
          if (coarse) throw new DOMException('coarse', 'DataError');
          if (!kept[i - first] && i !== stretch.first) return;
          const us = Math.max(0, Math.round((s.ts - from) / 0.09)), key = i === stretch.first, qp = rate.qp(s.dur / v.scale, key);
          if (small) brush.drawImage(frame, 0, 0, v.w, v.h);
          const picture = small ? new VideoFrame(small, { timestamp: us }) : frame;
          sent.push([stretch, s.size, rate.exact]);
          await e.encode(picture, us, key, qp);
          if (small) picture.close();
          if (taken++ % 15) return;
          onProgress(taken / pictures.length);
          look.drawImage(frame, (source.v.w - 320) / 2, (source.v.h - 180) / 2, 320, 180, 0, 0, 320, 180);
          lost += detail(look.getImageData(0, 0, 320, 180).data, 320, 180);
          looks++;
          // Once the rate has settled, what is left of the budget says whether this can still end well.
          if (taken > Math.max(90, pictures.length / 12) && rate.hopeless(lost / looks < SMOOTH ? COARSE : limit)) coarse = true;
        });
      }
      await e.finish();
      return e.entry;
    } finally { e.close(); }
  };
  const lanes = Array.from({ length: Math.min(lanesAllowed, work.length) }, lane), ends = await Promise.allSettled(lanes);
  const how = () => ({ qp: rate.mean, factor: rate.all[1] ? rate.all[0] / rate.all[1] : factor, smooth: lost / looks < SMOOTH, scale, fps, how: 'shrink' });
  if (coarse) return { ...how(), coarse };
  const failed = ends.find(e => e.status === 'rejected');
  if (failed) throw failed.reason;

  const copies = work.length < stretches.length, entries = copies ? [...v.entries] : [], entry = entryOf(entries, ends[0].value);
  const writer = begin({ ...source, v }, out, entries), sound = soundTrack([source], writer, reader(source.file)), read = reader(source.file);
  async function* samples() {
    for (const x of stretches) {
      if (work.includes(x)) for (const s of x.made) yield { data: s.data, ts: Math.round(s.us * 0.09), key: s.key, entry };
      else for (const s of all.slice(x.first, x.last + 1)) yield { data: await read(s.at, s.size), ts: Math.round(s.ts - from), key: s.key, entry: s.entry };
    }
  }
  let mark = 1;
  for await (const s of samples()) {
    const { ts } = s;
    writer.add(0, s);
    if (ts / v.scale >= mark) { await sound(mark); writer.fragment(); mark = Math.floor(ts / v.scale) + 1; }
  }
  await sound(Infinity);
  return done({ ...source, v }, writer, out, how());
}
