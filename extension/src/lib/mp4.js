// MP4 that can be played at every moment. While recording, the file grows by fragments; a killed browser leaves a playable file.
// finish() appends one ordinary index and turns everything before it into a single mdat, so players see a plain MP4.
// The layout is the same as in OPR for the desktop (crates/engine/src/mp4).

const text = new TextEncoder();
const bytes = (...a) => Uint8Array.from(a);
const u16 = n => bytes(n >> 8, n);
const u32 = n => bytes(n >>> 24, n >>> 16, n >>> 8, n);
const u64 = n => concat(u32(Math.floor(n / 2 ** 32)), u32(n >>> 0));
const zero = n => new Uint8Array(n);

export function concat(...parts) {
  parts = parts.flat(9);
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let at = 0;
  for (const p of parts) { out.set(p, at); at += p.length; }
  return out;
}

/** Numbers as one big-endian table: the index of an hour has several hundred thousand of them. */
function table(numbers) {
  const out = new Uint8Array(numbers.length * 4), view = new DataView(out.buffer);
  numbers.forEach((n, i) => view.setUint32(i * 4, n));
  return out;
}

const box = (type, ...parts) => { const body = concat(parts); return concat(u32(body.length + 8), text.encode(type), body); };
const full = (type, version, flags, ...parts) => box(type, u32(version << 24 | flags), parts);
const matrix = concat(u32(0x10000), zero(12), u32(0x10000), zero(12), u32(0x40000000));

const MOVIE = 1000; // units per second of the movie header
const ROOM = 16; // space for a 64-bit mdat header in front of the fragments
const KEY = 0x02000000, DELTA = 0x01010000;

/**
 * Tracks: {video, scale, w, h, entries} or {scale, frame, entries, skip}; `entries` are sample descriptions, `skip` is how many
 * units of the track lie before its start (encoder delay, or the packets a cut has to keep).
 * Samples: {data, ts, key, entry, own}, ts in units of the track; `own`: when a picture was taken by the clock of its source, if `finish` is to place it by that.
 */
export class Mp4Writer {
  constructor(write, tracks, plain = false) {
    this.write = write;
    this.plain = plain;
    this.pos = this.sequence = 0;
    this.tracks = tracks.map((t, i) => ({ skip: 0, ...t, id: i + 1, chunks: [], pending: [] }));
    this.put(box('ftyp', text.encode('isom'), u32(512), text.encode('isomiso6mp41')));
    this.body = this.pos;
    this.put(box('free', zero(ROOM - 8)));
    this.put(this.moov(false));
  }

  /** Goes on with the file that `readMp4` found unfinished. */
  static resume(write, movie) {
    const w = Object.create(Mp4Writer.prototype);
    return Object.assign(w, { write, pos: movie.end, body: movie.body, sequence: 0, tracks: movie.tracks.map(t => ({ ...t, pending: [] })) });
  }

  put(b) {
    const written = this.write(b, this.pos);
    if (written !== undefined && written !== b.length) throw new Error('The disk is full.');
    this.pos += b.length;
  }

  add(track, sample) { this.tracks[track].pending.push(sample); }

  /** Writes what has been added. The newest sample of a track waits for its successor, which says how long it lasts, unless `end` (s) is given:
   *  then it lasts until there for now, and until its successor once there is one.
   *  A `plain` writer leaves out the fragments' own tables: smaller, but only playable once it is finished. */
  fragment(end) {
    const parts = [];
    for (const t of this.tracks) {
      const run = t.pending.splice(0, end === undefined ? t.pending.length - 1 : t.pending.length);
      if (t.tail && (run.length || end !== undefined)) t.tail.dur = Math.max(1, (run[0]?.ts ?? Math.round(end * t.scale)) - t.tail.ts);
      run.forEach((s, i) => {
        const next = run[i + 1] ?? t.pending[0];
        s.dur = t.frame ?? Math.max(1, (next ? next.ts : Math.round(end * t.scale)) - s.ts);
      });
      // One part per sample description.
      for (let i = 0; i < run.length;) {
        let j = i + 1;
        while (j < run.length && (run[j].entry ?? 0) === (run[i].entry ?? 0)) j++;
        parts.push([t, run.slice(i, j)]);
        i = j;
      }
    }
    if (!parts.length) return;
    this.sequence++;
    const moof = base => {
      let at = base;
      return box('moof', full('mfhd', 0, 0, u32(this.sequence)), parts.map(([t, run]) => {
        const start = at, entry = u32((run[0].entry ?? 0) + 1);
        for (const s of run) at += s.data.length;
        return box('traf',
          t.frame ? full('tfhd', 0, 0x2002a, u32(t.id), entry, u32(t.frame), u32(KEY)) : full('tfhd', 0, 0x20002, u32(t.id), entry),
          full('tfdt', 1, 0, u64(run[0].ts)),
          full('trun', 0, t.frame ? 0x201 : 0x701, u32(run.length), u32(start),
            table(t.frame ? run.map(s => s.data.length) : run.flatMap(s => [s.dur, s.data.length, s.key ? KEY : DELTA]))));
      }));
    };
    const head = this.plain ? new Uint8Array(0) : moof(moof(0).length + 8);
    const size = parts.reduce((n, [, run]) => n + run.reduce((m, s) => m + s.data.length, 0), 0);
    let at = this.pos + (this.plain ? 0 : head.length + 8);
    const data = parts.map(([, run]) => run.map(s => s.data));
    this.put(this.plain ? concat(data) : concat(head, u32(size + 8), text.encode('mdat'), data));
    // Only now: what a full disk refused must not be in the index.
    for (const [t, run] of parts) {
      t.chunks.push({ at, entry: run[0].entry ?? 0, samples: run.map(s => ({ ts: s.ts, dur: s.dur, size: s.data.length, key: s.key, own: s.own })) });
      for (const s of run) at += s.data.length;
      if (!t.frame) t.tail = t.chunks.at(-1).samples.at(-1);
    }
  }

  /** Pictures go from where they were put at first to their own time, where the clock of their source is `clock` behind. None gets before another. */
  settle(track, clock) {
    const all = this.tracks[track].chunks.flatMap(c => c.samples);
    for (let i = 1; i < all.length; i++) {
      const s = all[i], before = all[i - 1];
      if (s.own === undefined) continue;
      const ts = Math.max(before.ts + 1, Math.min(s.ts, Math.round(s.own + clock)));
      s.dur += s.ts - ts;
      before.dur = ts - before.ts;
      s.ts = ts;
    }
  }

  /** Ends the file; the last picture is shown until `end` (s). `clock`: see `settle`. */
  finish(end, clock) {
    this.fragment(end);
    if (clock !== undefined) this.settle(0, clock);
    const data = this.pos;
    this.put(this.moov(true));
    this.write(concat(u32(1), text.encode('mdat'), u64(data - this.body)), this.body);
    return this.pos;
  }

  moov(index) {
    let longest = 0;
    const traks = this.tracks.map(t => {
      const samples = index ? t.chunks.flatMap(c => c.samples) : [];
      const length = samples.reduce((n, s) => n + s.dur, 0);
      const shown = Math.round(Math.max(0, length - t.skip) / t.scale * MOVIE);
      longest = Math.max(longest, shown);
      const edits = t.skip ? box('edts', full('elst', 0, 0, u32(1), u32(shown), u32(t.skip), u32(0x10000))) : [];
      return box('trak',
        full('tkhd', 0, 3, zero(8), u32(t.id), u32(0), u32(shown), zero(12), u16(t.video ? 0 : 256), u16(0), matrix, u32((t.w ?? 0) * 65536), u32((t.h ?? 0) * 65536)),
        edits,
        box('mdia',
          full('mdhd', 0, 0, zero(8), u32(t.scale), u32(length), u16(0x55c4), u16(0)),
          full('hdlr', 0, 0, u32(0), text.encode(t.video ? 'vide' : 'soun'), zero(12), bytes(0)),
          box('minf',
            t.video ? full('vmhd', 0, 1, zero(8)) : full('smhd', 0, 0, zero(4)),
            box('dinf', full('dref', 0, 0, u32(1), full('url ', 0, 1))),
            box('stbl', full('stsd', 0, 0, u32(t.entries.length), t.entries), this.tables(t, samples)))));
    });
    return box('moov',
      full('mvhd', 0, 0, zero(8), u32(MOVIE), u32(longest), u32(0x10000), u16(256), zero(10), matrix, zero(24), u32(this.tracks.length + 1)),
      traks,
      index ? [] : box('mvex', this.tracks.map(t => full('trex', 0, 0, u32(t.id), u32(1), zero(12)))));
  }

  tables(t, samples) {
    const times = [], runs = [];
    for (const s of samples) {
      if (times.at(-1) === s.dur) times[times.length - 2]++;
      else times.push(1, s.dur);
    }
    t.chunks.forEach((c, i) => {
      if (runs.at(-2) !== c.samples.length || runs.at(-1) !== c.entry + 1) runs.push(i + 1, c.samples.length, c.entry + 1);
    });
    const keys = samples.flatMap((s, i) => s.key ? [i + 1] : []);
    const wide = this.pos > 0xf0000000;
    return [
      full('stts', 0, 0, u32(times.length / 2), table(times)),
      t.video && samples.length ? full('stss', 0, 0, u32(keys.length), table(keys)) : [],
      full('stsc', 0, 0, u32(runs.length / 3), table(runs)),
      full('stsz', 0, 0, u32(0), u32(samples.length), table(samples.map(s => s.size))),
      full(wide ? 'co64' : 'stco', 0, 0, u32(t.chunks.length), wide ? t.chunks.map(c => u64(c.at)) : table(t.chunks.map(c => c.at))),
    ];
  }
}

const COLOURS = { bt709: 1, bt470bg: 5, smpte170m: 6, 'iec61966-2-1': 13, rgb: 0 };

/** Sample description of H.264; `config` is the decoder configuration an encoder reported. */
export function videoEntry(config, w, h) {
  const c = config.colorSpace ?? {}, code = v => COLOURS[v] ?? 1;
  return box('avc1', zero(6), u16(1), zero(16), u16(w), u16(h), u32(0x480000), u32(0x480000), u32(0), u16(1), zero(32), u16(24), u16(0xffff),
    box('avcC', view(config.description)),
    box('colr', text.encode('nclx'), u16(code(c.primaries)), u16(code(c.transfer)), u16(code(c.matrix)), bytes(c.fullRange ? 128 : 0)));
}

const sound = (type, channels, rate, config) => box(type, zero(6), u16(1), zero(8), u16(channels), u16(16), zero(4), u32(rate * 65536), config);

export function aacEntry(config, channels, rate) {
  const part = (tag, ...body) => { const b = concat(body); return concat(bytes(tag, b.length), b); };
  return sound('mp4a', channels, rate, full('esds', 0, 0,
    part(3, u16(1), bytes(0), part(4, bytes(0x40, 0x15, 0, 0, 0), u32(128000), u32(128000), part(5, view(config))), part(6, bytes(2)))));
}

/** `head` is the Opus identification header, whose integers are little-endian; in MP4 they are big-endian. */
export function opusEntry(head, channels, rate) {
  const h = view(head), v = new DataView(h.buffer, h.byteOffset, h.length);
  return sound('Opus', channels, rate, box('dOps', bytes(0, channels), u16(v.getUint16(10, true)), u32(v.getUint32(12, true)), bytes(0, 0, 0)));
}

export const view = b => b instanceof Uint8Array ? b : ArrayBuffer.isView(b) ? new Uint8Array(b.buffer, b.byteOffset, b.byteLength) : new Uint8Array(b);

// Reading. Only files of this writer have to be understood; everything is checked against the size of the file.

const kids = b => {
  const out = [], v = new DataView(b.buffer, b.byteOffset, b.length);
  for (let at = 0; at + 8 <= b.length;) {
    const size = v.getUint32(at);
    if (size < 8 || at + size > b.length) break;
    out.push([String.fromCharCode(...b.subarray(at + 4, at + 8)), b.subarray(at + 8, at + size), b.subarray(at, at + size)]);
    at += size;
  }
  return out;
};
const child = (b, ...path) => path.reduce((x, type) => x && kids(x).find(k => k[0] === type)?.[1], b);
const at32 = (b, at) => new DataView(b.buffer, b.byteOffset, b.length).getUint32(at);
const at64 = (b, at) => at32(b, at) * 2 ** 32 + at32(b, at + 4);
const list = (b, from, n) => { const v = new DataView(b.buffer, b.byteOffset, b.length); return Array.from({ length: n }, (_, i) => v.getUint32(from + i * 4)); };

function readTrack(trak) {
  const mdia = child(trak, 'mdia'), stbl = child(mdia, 'minf', 'stbl'), tkhd = child(trak, 'tkhd'), elst = child(trak, 'edts', 'elst');
  const entries = kids(child(stbl, 'stsd').subarray(8)).map(k => k[2]), type = String.fromCharCode(...entries[0].subarray(4, 8));
  const video = type === 'avc1';
  const t = { id: at32(tkhd, 12), scale: at32(child(mdia, 'mdhd'), 12), skip: elst ? at32(elst, 12) : 0, entries, chunks: [], video };
  if (video) return { ...t, w: at32(tkhd, 76) >> 16, h: at32(tkhd, 80) >> 16 };
  return { ...t, frame: type === 'Opus' ? 960 : 1024 };
}

function readIndex(t, stbl) {
  const table = type => child(stbl, type), stsz = table('stsz'), count = at32(stsz, 8), sizes = list(stsz, 12, count);
  const stts = table('stts'), durations = [];
  for (let i = 0; i < at32(stts, 4); i++) for (let n = at32(stts, 8 + i * 8); n > 0; n--) durations.push(at32(stts, 12 + i * 8));
  const stss = table('stss'), keys = new Set(stss ? list(stss, 8, at32(stss, 4)) : []);
  const wide = table('co64'), co = wide ?? table('stco'), stsc = table('stsc'), runs = at32(stsc, 4);
  let n = 0, ts = 0, run = 0;
  for (let c = 0; c < at32(co, 4); c++) {
    while (run + 1 < runs && at32(stsc, 8 + (run + 1) * 12) <= c + 1) run++;
    const chunk = { at: wide ? at64(co, 8 + c * 8) : at32(co, 8 + c * 4), entry: at32(stsc, 16 + run * 12) - 1, samples: [] };
    for (let k = at32(stsc, 12 + run * 12); k > 0 && n < count; k--, n++) {
      chunk.samples.push({ ts, dur: durations[n], size: sizes[n], key: !t.video || keys.has(n + 1) });
      ts += durations[n];
    }
    t.chunks.push(chunk);
  }
}

/** One fragment, whose moof starts at `base`. False when its data reaches beyond `limit`, where the file was cut off. */
function readFragment(tracks, moof, base, limit) {
  const found = [];
  for (const [type, traf] of kids(moof)) {
    if (type !== 'traf') continue;
    const tfhd = child(traf, 'tfhd'), trun = child(traf, 'trun'), t = tracks.find(t => t.id === at32(tfhd, 4)), n = at32(trun, 4);
    let ts = at64(child(traf, 'tfdt'), 4), end = base + at32(trun, 8);
    // The header of an unfinished file only knows the first encoder; the key frames of a later one carry their own parameters.
    const chunk = { at: end, entry: Math.min(at32(tfhd, 8), t.entries.length) - 1, samples: [] };
    for (let i = 0; i < n; i++) {
      const s = t.frame ? { ts, dur: t.frame, size: at32(trun, 12 + i * 4), key: true }
        : { ts, dur: at32(trun, 12 + i * 12), size: at32(trun, 16 + i * 12), key: at32(trun, 20 + i * 12) === KEY };
      chunk.samples.push(s);
      ts += s.dur;
      end += s.size;
    }
    if (end > limit) return false;
    found.push([t, chunk]);
  }
  for (const [t, chunk] of found) {
    // The last picture of the fragment before was only given a length for the case that nothing follows.
    const tail = t.chunks.at(-1)?.samples.at(-1);
    if (tail && !t.frame) tail.dur = Math.max(1, chunk.samples[0].ts - tail.ts);
    t.chunks.push(chunk);
  }
  return true;
}

/**
 * Reads the index of a recording: {finished, tracks, body, end, seconds}; the tracks can be given back to the writer.
 * An unfinished file is read up to its last complete fragment. Null when it holds no picture.
 */
export async function readMp4(file) {
  const WINDOW = 1 << 20;
  let window = zero(0), from = 0;
  const read = async (at, n) => {
    if (at < from || at + n > from + window.length) {
      from = at;
      window = new Uint8Array(await file.slice(at, at + Math.max(n, WINDOW)).arrayBuffer());
    }
    return window.subarray(at - from, at - from + n);
  };
  let tracks = null, finished = false, body = 0, end = 0;
  for (let at = 0; at + 8 <= file.size;) {
    const head = await read(at, 16), type = String.fromCharCode(...head.subarray(4, 8));
    let size = at32(head, 0);
    if (size === 1 && head.length === 16) size = at64(head, 8);
    if (size < 8 || at + size > file.size) break;
    if (type === 'ftyp') body = size;
    if (type === 'mdat' && at === body) finished = true;
    if (type === 'moov' && !tracks) { // a second one comes from a crash while finishing
      const moov = (await read(at, size)).slice(8);
      const traks = kids(moov).filter(k => k[0] === 'trak').map(k => k[1]);
      tracks = traks.map(readTrack);
      if (finished) tracks.forEach((t, i) => readIndex(t, child(traks[i], 'mdia', 'minf', 'stbl')));
    }
    if (type === 'moof') {
      const data = at + size, moof = (await read(at, size)).slice(8), next = await read(data, 8);
      if (next.length < 8 || !readFragment(tracks, moof, at, Math.min(file.size, data + at32(next, 0)))) break;
    }
    at += size;
    if (type !== 'moof') end = at;
  }
  const video = tracks?.find(t => t.video);
  if (!video?.chunks.length) return null;
  return { finished, tracks, body, end, seconds: Math.max(...tracks.map(lengthOf)) };
}

/** Seconds from the start of a track to its end. */
export function lengthOf(t) {
  const last = t.chunks.at(-1)?.samples.at(-1);
  return last ? (last.ts + last.dur - t.skip) / t.scale : 0;
}

/** All samples of a track with their places in the file. */
export function* samplesOf(t) {
  for (const c of t.chunks) {
    let at = c.at;
    for (const s of c.samples) {
      yield { ...s, at, entry: c.entry };
      at += s.size;
    }
  }
}

/** The decoder configuration of a video sample description. */
export function decoderConfig(entry, w, h) {
  const boxes = entry.subarray(86), avcC = child(boxes, 'avcC'), colr = child(boxes, 'colr');
  const name = code => Object.keys(COLOURS).find(k => COLOURS[k] === code);
  const at16 = at => colr[at] << 8 | colr[at + 1];
  return {
    codec: 'avc1.' + [...avcC.subarray(1, 4)].map(b => b.toString(16).padStart(2, '0')).join(''), codedWidth: w, codedHeight: h, description: avcC,
    ...(colr && { colorSpace: { primaries: name(at16(4)), transfer: name(at16(6)), matrix: name(at16(8)), fullRange: colr[10] > 127 } }),
  };
}
