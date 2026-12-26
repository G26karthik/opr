import { aacEntry, opusEntry } from './mp4.js';
import { RATE, Silence } from './audio.js';

const BITRATE = 96000; // the lowest rate of the Windows AAC encoder; speech and interface sounds need no more

/** Chrome on Linux has no AAC encoder; Opus takes its place there. */
export async function soundConfig(bitrate = BITRATE) {
  for (const codec of ['mp4a.40.2', 'opus']) {
    const config = { codec, sampleRate: RATE, numberOfChannels: 2, bitrate };
    if ((await AudioEncoder.isConfigSupported(config).catch(() => null))?.supported) return config;
  }
  return null;
}

const block = (left, right, us) => {
  const n = left.length, data = new Float32Array(n * 2);
  data.set(left);
  data.set(right, n);
  return new AudioData({ format: 'f32-planar', sampleRate: RATE, numberOfFrames: n, numberOfChannels: 2, timestamp: us, data });
};

/** How many samples an encoder and the browser's decoder put in front of the sound, found with a click. Platforms differ. */
export async function measurePriming(config, frame) {
  const AT = frame * 4 + 100, packets = [];
  let decoder;
  const encoder = new AudioEncoder({ error() {}, output: (c, m) => { decoder ??= m?.decoderConfig; packets.push(c); } });
  encoder.configure(config);
  for (let i = 0; i < 12; i++) {
    const pcm = new Float32Array(frame);
    if (i === 4) for (let k = 0; k < 24; k++) pcm[100 + k] = 0.8 * Math.sin(k * Math.PI / 6);
    const d = block(pcm, pcm, i * frame / RATE * 1e6);
    encoder.encode(d);
    d.close();
  }
  await encoder.flush();
  encoder.close();
  let at = 0, best = 0, peak = 0;
  const reader = new AudioDecoder({ error() {}, output: d => {
    const pcm = new Float32Array(d.numberOfFrames);
    d.copyTo(pcm, { planeIndex: 0, format: 'f32-planar' });
    pcm.forEach((x, i) => { if (Math.abs(x) > peak) { peak = Math.abs(x); best = at + i; } });
    at += d.numberOfFrames;
    d.close();
  } });
  reader.configure(decoder);
  packets.forEach(p => reader.decode(p));
  await reader.flush();
  reader.close();
  // The loudest sample of the click is its middle.
  const priming = best - AT - 9;
  return { decoder, priming: priming > 0 && priming < 4 * frame ? priming : 0 };
}

/** Encodes the mixed sound. Packets are numbered without gaps even when an encoder dies, so the sound never moves against the picture. */
export class SoundEncoder {
  sent = 0;
  got = 0;

  static async create(output, trouble) {
    const config = await soundConfig();
    if (!config) return null;
    const s = new SoundEncoder(), frame = s.frame = config.codec === 'opus' ? 960 : 1024;
    const { decoder, priming } = await measurePriming(config, frame);
    const head = decoder.description;
    Object.assign(s, { config, output, trouble, priming, silence: new Silence(priming, frame) });
    s.track = { scale: RATE, frame, skip: priming, entries: [config.codec === 'opus' ? opusEntry(head, 2, RATE) : aacEntry(head, 2, RATE)] };
    s.open();
    return s;
  }

  open() {
    const own = this.encoder = new AudioEncoder({
      error: e => { if (own === this.encoder) this.reopen(String(e)); },
      output: chunk => {
        if (own !== this.encoder) return;
        const data = new Uint8Array(chunk.byteLength);
        chunk.copyTo(data);
        this.packet(data);
      },
    });
    own.configure(this.config);
  }

  packet(data) {
    if (this.config.codec !== 'opus') data = this.silence.packet(data);
    this.output({ data, ts: this.got++ * this.frame, key: true });
  }

  reopen(why) {
    this.trouble('sound encoder restarted: ' + why);
    while (this.got < this.sent) this.packet(Uint8Array.of(0x21, 0x10, 0x04, 0x60, 0x8c, 0x1c));
    this.open();
  }

  encode(left, right) {
    this.silence.block(left, right);
    const d = block(left, right, Math.round(this.sent++ * this.frame / RATE * 1e6));
    try { this.encoder.encode(d); } catch (e) { this.reopen(String(e)); } finally { d.close(); }
  }

  async finish() {
    if (this.encoder.state === 'configured') await Promise.race([this.encoder.flush().catch(() => {}), new Promise(r => setTimeout(r, 2000))]);
    if (this.encoder.state !== 'closed') this.encoder.close();
  }
}
