// Encodes a scene picture by picture with any encoder setting and compares every tenth with the original.
import { mark, scenes } from './scenes.js';
import { canvas, luma, psnr, text } from './quality.js';

/** The picture as Chrome's capture delivers it: NV12 in the colours of HD video. A picture of a canvas would be converted by each encoder in its own way. */
function asCaptured(c, timestamp) {
  const W = c.canvas.width, H = c.canvas.height, d = c.getImageData(0, 0, W, H).data, out = new Uint8Array(W * H * 1.5);
  for (let i = 0, k = 0; k < W * H; k++, i += 4) out[k] = 16.5 + 0.1826 * d[i] + 0.6142 * d[i + 1] + 0.062 * d[i + 2];
  for (let y = 0, k = W * H; y < H; y += 2) for (let x = 0; x < W; x += 2) {
    const a = (y * W + x) * 4, b = a + W * 4, r = (d[a] + d[a + 4] + d[b] + d[b + 4]) / 4, g = (d[a + 1] + d[a + 5] + d[b + 1] + d[b + 5]) / 4, u = (d[a + 2] + d[a + 6] + d[b + 2] + d[b + 6]) / 4;
    out[k++] = 128.5 - 0.1006 * r - 0.3386 * g + 0.4392 * u;
    out[k++] = 128.5 + 0.4392 * r - 0.3989 * g - 0.0403 * u;
  }
  return new VideoFrame(out, { format: 'NV12', codedWidth: W, codedHeight: H, timestamp, colorSpace: { primaries: 'bt709', transfer: 'bt709', matrix: 'bt709', fullRange: false }, transfer: [out.buffer] });
}

/** `way`: a VideoEncoderConfig; `qp`: a number, or a list that repeats. Only pictures that changed are encoded, as in a recording. */
export async function trial(scene, way, qp, count = 240, from = 0) {
  const c = canvas(), seen = canvas(), kinds = { avc1: 'avc', hvc1: 'hevc', hev1: 'hevc', av01: 'av1', vp09: 'vp9' }, kind = kinds[way.codec.slice(0, 4)];
  const config = { width: 1920, height: 1080, framerate: 30, latencyMode: 'realtime', bitrateMode: 'quantizer', hardwareAcceleration: 'prefer-hardware', ...way, ...(kind === 'avc' && { avc: { format: 'avc' } }), ...(kind === 'hevc' && { hevc: { format: 'hevc' } }) };
  const support = await VideoEncoder.isConfigSupported(config).catch(e => ({ supported: false, e: String(e) }));
  if (!support.supported) return { unsupported: true };
  let bytes = 0, keyBytes = 0, failed = null, n = 0, i = 0;
  const rows = [], waiting = [];
  const decoder = new VideoDecoder({ error: e => { failed = 'decoder ' + e; }, output: f => { const k = waiting.shift(); if (k % 10 === 5 && k > 20) { seen.drawImage(f, 0, 0); const b = luma(seen); scenes[scene].draw(c2, from + k); mark(c2, from + k); const a = luma(c2); rows.push([text(a, b), psnr(a, b)]); } f.close(); } }), c2 = canvas();
  const encoder = new VideoEncoder({ error: e => { failed = 'encoder ' + e; }, output: (chunk, meta) => { if (meta?.decoderConfig) decoder.configure({ ...meta.decoderConfig, optimizeForLatency: true }); if (chunk.type === 'key') keyBytes += chunk.byteLength; bytes += chunk.byteLength; decoder.decode(chunk); } });
  encoder.configure(config);
  for (; n < count && !failed; n++) {
    if (n && !scenes[scene].changed(from + n)) continue;
    scenes[scene].draw(c, from + n);
    mark(c, from + n);
    const f = asCaptured(c, Math.round(n * 1e6 / 30)), q = Array.isArray(qp) ? qp[i % qp.length] : qp;
    waiting.push(n);
    encoder.encode(f, { keyFrame: !n, ...(config.bitrateMode === 'quantizer' && { [kind]: { quantizer: q } }) });
    f.close();
    i++;
    while (encoder.encodeQueueSize > 2 || waiting.length > 12) { await new Promise(r => setTimeout(r, 1)); if (failed) break; }
  }
  await encoder.flush().catch(e => { failed ??= String(e); });
  await decoder.flush().catch(e => { failed ??= String(e); });
  const mean = k => +(rows.reduce((s, r) => s + r[k], 0) / rows.length).toFixed(k ? 2 : 4);
  return { kbps: Math.round(bytes * 8 / (count / 30) / 1000), first: Math.round(keyBytes / 1000), text: mean(0), worst: +Math.min(...rows.map(r => r[0])).toFixed(4), psnr: mean(1), pictures: i, failed };
}
