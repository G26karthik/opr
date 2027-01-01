// Runs one job at a time: {id, to, start, end, spans, target} makes <to>.mp4 from <id>.mp4; {id, find} looks for the parts where nothing happens.
import { remake, splice, waiting } from './lib/remake.js';

let stop = false;
onmessage = async ({ data: { id, to, find, spans, stop: halt, ...options } }) => {
  if (halt) { stop = true; return; }
  stop = false;
  const onProgress = share => postMessage({ share }), stopped = () => stop, joined = 'x-j-' + id;
  let out, root;
  try {
    root = await navigator.storage.getDirectory();
    const read = async name => (await root.getFileHandle(name + '.mp4')).getFile();
    const write = async name => (await root.getFileHandle(name + '.mp4', { create: true })).createSyncAccessHandle();
    const t = performance.now(), done = made => postMessage({ made: { ...made, ms: performance.now() - t } });
    if (find) return done({ cuts: await waiting(await read(id), { ...options, onProgress, stopped }) });
    let file = await read(id), made;
    if (spans?.length === 1) [[options.start, options.end]] = spans;
    else if (spans) {
      // The parts are joined first. What has to fit a size is then made from the joined file, like any other.
      out = await write(options.target ? joined : to);
      made = await splice(file, out, spans);
      out.close();
      if (options.target) file = await read(joined);
      delete options.start;
      delete options.end;
    }
    if (!made || options.target) {
      out = await write(to);
      made = await remake(file, out, { ...options, onProgress, stopped });
      out.close();
    }
    if (made.tooBig) await root.removeEntry(to + '.mp4');
    done(made);
  } catch (e) {
    try { out?.close(); if (to) await root.removeEntry(to + '.mp4'); } catch {}
    postMessage({ error: e.name === 'AbortError' ? 'stopped' : String(e.message ?? e), stack: e.stack });
  } finally { await root?.removeEntry(joined + '.mp4').catch(() => {}); }
};
