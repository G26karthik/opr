// Recordings live in the extension's private storage: <id>.mp4 and what is known about it in <id>.json.
import { Mp4Writer, readMp4 } from './mp4.js';

const root = () => navigator.storage.getDirectory();
const text = async name => (await (await root()).getFileHandle(name)).getFile().then(f => f.text());

export async function takeFile(id, title) {
  const f = await (await (await root()).getFileHandle(id + '.mp4')).getFile();
  return title ? new File([f], fileName(title), { type: 'video/mp4' }) : f;
}

export const fileName = title => title.replace(/[\\/:*?"<>|\p{Cc}]+/gu, ' ').trim().slice(0, 120) + '.mp4';

export async function saveTake(take) {
  const { id, title, created, seconds, bytes, w, h, link, links, sent, covered } = take; // sent: names of the places it was given to
  const out = await (await (await root()).getFileHandle(id + '.json', { create: true })).createWritable();
  await out.write(JSON.stringify({ id, title, created, seconds, bytes, w, h, link, links, sent, covered }));
  await out.close();
}

/** Changes what is known about a recording, and only that. */
export async function updateTake(id, change) { await saveTake({ ...JSON.parse(await text(id + '.json')), ...change }); }

export async function removeTake(id) {
  const dir = await root();
  for (const name of [id + '.mp4', id + '.json', 'x-' + id + '.mp4', 'x-j-' + id + '.mp4']) await dir.removeEntry(name).catch(() => {});
}

/** Removes a copy that was being made; its worker lets go of it a moment after it has been stopped. */
export const removeCopy = id => setTimeout(async () => { const dir = await root(); for (const name of ['x-' + id, 'x-j-' + id]) await dir.removeEntry(name + '.mp4').catch(() => {}); }, 500);

/** All finished recordings, newest first. Unfinished ones, left by a crash, are repaired on the way unless they are being written. */
export async function listTakes(busy = null) {
  const names = [];
  for await (const name of (await root()).keys()) if (!name.startsWith('x-')) names.push(name); // x-: copies that are being made
  const takes = [];
  for (const name of names.filter(n => n.endsWith('.mp4'))) {
    const id = name.slice(0, -4);
    if (id === busy) continue;
    const known = names.includes(id + '.json') && await text(id + '.json').then(JSON.parse).catch(() => null); // a full disk leaves empty notes
    if (known) { takes.push(known); continue; }
    // Two panels may look at the same moment: they take turns, and the second finds what the first has repaired.
    const take = await navigator.locks.request('repair', async () => await text(id + '.json').then(JSON.parse).catch(() => null) ?? await repair(id)).catch(e => { console.warn('not repaired', id, e); return null; });
    if (take) takes.push(take);
  }
  return takes.sort((a, b) => b.created - a.created);
}

/** Gives a recording that was cut off its index. Null while another part of OPR has it open, or when it holds no picture. */
export async function repair(id) {
  const handle = await (await root()).getFileHandle(id + '.mp4'), file = await handle.getFile(), movie = await readMp4(file);
  if (!movie) {
    // Nothing was recorded. A file that is just being started looks the same for a moment, so only old ones go.
    if (Date.now() - file.lastModified > 60000) await removeTake(id);
    return null;
  }
  let bytes = file.size;
  if (!movie.finished) {
    const out = await handle.createWritable({ keepExistingData: true }).catch(() => null);
    if (!out) return null;
    try {
      const parts = [], writer = Mp4Writer.resume((data, position) => { parts.push({ type: 'write', data, position }); }, movie);
      bytes = writer.finish(movie.seconds);
      for (const p of parts) await out.write(p);
      await out.truncate(bytes);
      await out.close();
    } catch (e) { await out.abort().catch(() => {}); throw e; } // the file stays as it was
  }
  const d = id.match(/^(\d{4})(\d\d)(\d\d)-(\d\d)(\d\d)(\d\d)/)?.slice(1).map(Number), video = movie.tracks.find(t => t.video);
  const created = d ? new Date(d[0], d[1] - 1, d[2], d[3], d[4], d[5]) : new Date(file.lastModified), pad = n => String(n).padStart(2, '0');
  const title = 'Recording ' + created.getFullYear() + '-' + pad(created.getMonth() + 1) + '-' + pad(created.getDate()) + ' ' + pad(created.getHours()) + '.' + pad(created.getMinutes());
  const take = { id, title, created: +created, seconds: movie.seconds, bytes, w: video.w, h: video.h };
  await saveTake(take);
  return { ...take, rescued: !movie.finished };
}
