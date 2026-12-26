// Runs one job at a time: {id, to, start, end, target} makes <to>.mp4 from <id>.mp4.
import { remake } from './lib/remake.js';

let stop = false;
onmessage = async ({ data: { id, to, stop: halt, ...options } }) => {
  if (halt) { stop = true; return; }
  stop = false;
  let out;
  try {
    const root = await navigator.storage.getDirectory(), file = await (await root.getFileHandle(id + '.mp4')).getFile();
    out = await (await root.getFileHandle(to + '.mp4', { create: true })).createSyncAccessHandle();
    const t = performance.now(), made = await remake(file, out, { ...options, onProgress: share => postMessage({ share }), stopped: () => stop });
    out.close();
    if (made.tooBig) await root.removeEntry(to + '.mp4');
    postMessage({ made: { ...made, ms: performance.now() - t } });
  } catch (e) {
    try { out?.close(); await (await navigator.storage.getDirectory()).removeEntry(to + '.mp4'); } catch {}
    postMessage({ error: e.name === 'AbortError' ? 'stopped' : String(e.message ?? e), stack: e.stack });
  }
};
