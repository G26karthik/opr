// A finished recording: look at it, cut off its ends, send it on. Nothing here changes the recording; a cut or smaller copy is made when it is sent.
import { el, icon, size, time } from './lib/ui.js';
import { fileName, removeCopy, removeTake, takeFile, updateTake } from './lib/library.js';
import { insert, lendNoMore, lendToButton } from './lib/insert.js';
import { removeLink, uploadFile } from './lib/upload.js';
import { allowDrive, hasDrive, toDrive } from './lib/drive.js';
import { say } from './lib/talk.js';
import { here, keep, options, show, sizeChoice, target, tell } from './panel.js';

let editor;
/** Runs one job of the editor worker; `share` gets the progress. */
function edit(job, share) {
  editor?.terminate();
  editor = new Worker('editor.js', { type: 'module' });
  editor.postMessage(job);
  return new Promise((yes, no) => {
    editor.onmessage = ({ data }) => { if (data.made) yes(data.made); else if (data.error) no(new Error(data.error)); else share(data.share); };
    editor.onerror = e => no(new Error(e.message ?? 'The copy could not be made.'));
  });
}

class TooBig extends Error { constructor(made) { super('too big'); this.fits = made.fits; } }

export function result(take) {
  const range = { start: 0, end: take.seconds }, url = { now: null };
  const video = el('video.film', { playsInline: true, preload: 'auto' }), stage = el('div.stage', {}, video);
  const name = el('input.name', { value: take.title, 'aria-label': 'Title', spellcheck: false, onchange: () => { take.title = name.value.trim() || take.title; name.value = take.title; updateTake(take.id, { title: take.title }); } });
  const facts = el('p.soft.grow'), places = el('p.soft'), note = el('div', { hidden: true }), progress = el('progress', { max: 1, value: 0, hidden: true });
  const play = el('button.pill.icon', { onclick: () => { if (video.paused) { if (video.currentTime < range.start || video.currentTime >= range.end - 0.05) video.currentTime = range.start; video.play(); } else video.pause(); } });
  const playing = () => { play.replaceChildren(icon(video.paused ? 'play' : 'pause')); play.setAttribute('aria-label', video.paused ? 'Play' : 'Pause'); };
  video.onplay = video.onpause = playing;
  video.onclick = () => play.click();
  playing();
  takeFile(take.id).then(f => { video.src = url.now = URL.createObjectURL(f); }, () => tell('The file of this recording is gone.'));

  // The ends can be dragged, or moved with the arrow keys by a tenth of a second, with Shift by a whole one.
  const kept = el('i.kept'), needle = el('i.head'), rail = el('div.rail', {}, kept), trim = el('div.trim', {}, rail, needle);
  const drawTrim = () => {
    const pct = t => t / take.seconds * 100 + '%';
    kept.style.left = pct(range.start);
    kept.style.right = 100 - range.end / take.seconds * 100 + '%';
    for (const [g, k] of [[from, 'start'], [to, 'end']]) { g.style.left = pct(range[k]); g.setAttribute('aria-valuenow', range[k].toFixed(1)); g.setAttribute('aria-valuetext', time(range[k])); }
    const cut = range.start > 0.01 || range.end < take.seconds - 0.01;
    facts.textContent = time(range.end - range.start) + (cut ? ' of ' + time(take.seconds) : '') + ', ' + size(take.bytes * (range.end - range.start) / take.seconds) + ', ' + take.w + ' x ' + take.h;
  };
  const set = (k, t) => {
    range[k] = k === 'start' ? Math.min(Math.max(0, t), range.end - 0.2) : Math.max(Math.min(take.seconds, t), range.start + 0.2);
    video.pause();
    video.currentTime = Math.min(range[k], take.seconds - 0.05);
    note.hidden = true;
    drawTrim();
  };
  const timeAt = e => { const r = trim.getBoundingClientRect(); return (e.clientX - r.x) / r.width * take.seconds; };
  const grip = (k, label) => el('button.grip', { role: 'slider', 'aria-label': label, 'aria-valuemin': 0, 'aria-valuemax': take.seconds.toFixed(1),
    onpointerdown: e => { e.stopPropagation(); e.target.setPointerCapture(e.pointerId); e.target.onpointermove = m => set(k, timeAt(m)); e.target.onpointerup = () => { e.target.onpointermove = null; }; },
    onkeydown: e => { const d = { ArrowLeft: -1, ArrowRight: 1 }[e.key]; if (d) { e.preventDefault(); set(k, range[k] + d * (e.shiftKey ? 1 : 0.1)); } } });
  const from = grip('start', 'Start of the recording'), to = grip('end', 'End of the recording');
  trim.append(from, to);
  trim.onpointerdown = e => { video.currentTime = Math.min(range.end, Math.max(range.start, timeAt(e))); };
  let beat;
  const tick = () => {
    needle.style.left = video.currentTime / take.seconds * 100 + '%';
    if (!video.paused && video.currentTime >= range.end) { video.pause(); video.currentTime = range.end; }
    beat = requestAnimationFrame(tick);
  };
  tick();
  drawTrim();

  // Where copies of this recording are, so that nobody has to guess what has left the computer.
  const drawPlaces = () => { places.textContent = take.sent?.length ? 'On this computer, and given to ' + take.sent.join(', ') : 'Only on this computer'; };
  const gone = where => { take.sent = [...new Set([...(take.sent ?? []), where])]; updateTake(take.id, { sent: take.sent }); drawPlaces(); };
  if (take.link) take.sent ??= [new URL(take.link).host];
  drawPlaces();

  /** The file that is sent: the recording itself where possible, otherwise a cut or smaller copy, which is kept until something changes. */
  let made = { key: null, file: null };
  async function prepare(limit, { start, end } = range, label = '') {
    const whole = start < 0.01 && end > take.seconds - 0.01, title = take.title + label;
    if (whole && (!limit || take.bytes <= limit)) return takeFile(take.id, title);
    const key = [start, end, limit].join();
    if (made.key !== key) {
      progress.hidden = false;
      progress.value = 0;
      try {
        const m = await edit({ id: take.id, to: 'x-' + take.id, start, end, target: limit || undefined }, share => { progress.value = share; });
        if (m.tooBig) throw new TooBig(m);
        // Kept in memory: the next copy is written to the same place.
        made = { key, file: new Blob([await (await takeFile('x-' + take.id)).arrayBuffer()]), how: m };
        await removeTake('x-' + take.id);
      } finally { progress.hidden = true; }
    }
    return new File([made.file], fileName(title), { type: 'video/mp4' });
  }

  const busy = on => { for (const b of buttons) b.disabled = on; };
  const act = work => async () => {
    busy(true);
    note.hidden = true;
    try { await work(); } catch (e) {
      if (e instanceof TooBig) offer(e.fits);
      else if (e) { note.replaceChildren(el('p.note', {}, e.message)); note.hidden = false; }
    } finally { busy(false); }
  };

  /** It would only fit blurred. Rather than do that, say what does work. */
  function offer(fits) {
    const limit = target(), parts = Math.max(2, Math.ceil((range.end - range.start) / fits));
    note.replaceChildren(el('div.note', { style: { display: 'grid', gap: '10px' } },
      el('p', {}, 'At ' + size(limit) + ' text would no longer be readable. About ' + time(fits) + ' fit.'),
      el('div.pair', {}, el('button.pill', { onclick: () => { set('end', range.start + fits); tell('Now ' + time(fits) + ' long'); } }, 'Shorten it'), el('button.pill', { onclick: act(() => sendParts(parts)) }, 'Send ' + parts + ' parts'))));
    note.hidden = false;
  }

  /** `page`: the one that was beside the panel when the button was pressed. While a copy is made, another may have come up. */
  async function put(file, page) {
    if (!page?.host) throw new Error("Click OPR's button in the toolbar on the page you are writing on. That lets OPR reach this one page.");
    if (page.own) { say('welcome', { type: 'put', file }); return page; }
    progress.hidden = false;
    const how = await insert(page.id, file, share => { progress.value = share; }).catch(() => { throw new Error('Chrome lets no extension into this page. Save the file, then drag it in from the download button of Chrome.'); }).finally(() => { progress.hidden = true; });
    if (!how) await lend(page);
    gone(page.name);
    return page;
  }
  /** Nothing in the page took the file by itself. Its own attach button always does. */
  let unlend = null;
  async function lend(page) {
    let instead;
    const stop = what => { instead = what; lendNoMore(page.id); };
    unlend = () => stop('nothing');
    note.replaceChildren(el('div.note', { role: 'alert', style: { display: 'grid', gap: '10px' } },
      el('p', {}, "Now click the page's own attach or upload button. " + page.name + ' gets the video at once, without a file window.'),
      el('div.pair', {}, el('button.pill', { onclick: () => stop('save') }, 'Save a file'), el('button.pill', { onclick: () => stop('nothing') }, 'Cancel'))));
    note.hidden = false;
    const how = await lendToButton(page.id).catch(() => null);
    unlend = null;
    note.hidden = true;
    if (how) return;
    if (instead === 'save') { await saveFile(); throw new Error('The file is saved. Drag it into the page from the download button of Chrome.'); }
    if (instead) throw null;
    throw new Error("The page's attach button was not used. Try again, or save the file and drag it in.");
  }
  async function sendParts(count) {
    const limit = target(), page = here();
    for (let tries = 0; tries < 4 && count <= 12; tries++) try {
      const step = (range.end - range.start) / count, files = [];
      for (let i = 0; i < count; i++) files.push(await prepare(limit, { start: range.start + i * step, end: i === count - 1 ? range.end : range.start + (i + 1) * step }, ' (' + (i + 1) + ' of ' + count + ')'));
      for (const f of files) { await put(f, page); await new Promise(r => setTimeout(r, 1200)); }
      return tell(count + ' parts given to ' + page.name);
    } catch (e) {
      if (!(e instanceof TooBig)) throw e;
      count = Math.max(count + 1, Math.ceil((range.end - range.start) / e.fits * 1.05));
    }
    throw new Error('Even in parts it does not fit ' + size(limit) + '. Save the file, or choose a place that takes more.');
  }

  const send = el('button.pill.main.wide', { onclick: act(async () => { const page = here(), file = await prepare(target()); await put(file, page); tell(size(file.size) + ' given to ' + page.name); }) }, icon('put'), el('span.cut'));
  async function saveFile() {
    const file = await prepare(options.target === 'auto' ? 0 : target()), href = URL.createObjectURL(file);
    el('a', { href, download: file.name }).click();
    setTimeout(() => URL.revokeObjectURL(href), 60000);
    tell(size(file.size) + ' saved');
  }
  const save = el('button', { onclick: act(saveFile) }, icon('save'), 'Save MP4');
  const copy = async url => { try { await navigator.clipboard.writeText(url); tell('Link copied'); } catch { tell('The link is ready. Press the button once more to copy it.'); } };
  // The upload that ran while recording belongs to the whole recording; a cut one gets a link of its own.
  let shared = take.link && { key: [0, take.seconds].join(), url: take.link };
  /** Before the first upload to a place: what that means. Resolves when it is wanted, and rejects with null when it is not. */
  const agreed = async (where, text) => {
    if (options.agreed?.includes(where)) return;
    await new Promise((yes, no) => {
      note.replaceChildren(el('div.note', { role: 'alert', style: { display: 'grid', gap: '10px' } }, el('p', {}, text),
        el('div.pair', {}, el('button.pill', { onclick: () => yes() }, 'Upload'), el('button.pill', { onclick: () => no(null) }, 'Cancel'))));
      note.hidden = false;
    }).finally(() => { note.hidden = true; });
    if (!options.server && !(await allowDrive())) throw null;
    keep({ agreed: [...(options.agreed ?? []), where] });
  };
  const link = el('button', { hidden: !options.server && !hasDrive, onclick: act(async () => {
    const where = options.server ? new URL(options.server.url).host : 'your Google Drive';
    if (!take.link) await agreed(where, 'This uploads the recording to ' + where + '. Everybody who has the link can then watch it.');
    const key = [range.start, range.end].join();
    if (shared?.key !== key) {
      const file = await prepare(0);
      progress.hidden = false;
      const url = await (options.server ? uploadFile(options.server, file, take.title) : toDrive(file, share => { progress.value = share; })).finally(() => { progress.hidden = true; });
      shared = { key, url };
      gone(options.server ? new URL(url).host : 'Google Drive');
      if (range.start < 0.01 && range.end > take.seconds - 0.01) { take.link = url; updateTake(take.id, { link: url }); }
    }
    await copy(shared.url);
  }) }, icon('link'), options.server ? 'Upload, copy link' : 'Upload to Drive');
  let sure;
  const bin = el('button.danger', { onclick: async () => { if (!sure) { sure = true; bin.lastChild.textContent = 'Really?'; setTimeout(() => { sure = false; bin.lastChild.textContent = 'Delete'; }, 3000); return; } if (take.link && options.server && take.link.startsWith(options.server.url)) await removeLink(options.server, take.link).catch(() => tell('The copy on your server could not be removed.')); await removeTake(take.id); show('home'); } }, icon('bin'), 'Delete');
  const whither = el('p.soft.small');
  const buttons = [send, save, link, bin], chosen = sizeChoice(() => { note.hidden = true; });

  return {
    root: [el('div', {}, name, el('div.row', {}, facts, el('button.pill.icon', { 'aria-label': 'All recordings', title: 'All recordings', onclick: () => show('list') }, icon('list'))), places), stage,
      el('div.row', {}, play, el('div.grow', {}, trim)), note, progress, send, whither, chosen.field, el('div.actions', {}, save, link, bin), el('button.pill.wide', { onclick: () => show('home') }, 'New recording')],
    page(p) { send.lastChild.textContent = p?.host ? 'Put into ' + p.name : 'Put into this page'; send.title = p?.title ?? ''; whither.textContent = p?.own ? 'For practice: nothing leaves this computer.' : 'This hands the video to ' + (p?.host ? p.name : 'the page') + ', which uploads it as if you had attached it yourself.'; chosen.name(); },
    link({ id, url, error }) {
      if (id !== take.id) return;
      if (url) { take.link = url; shared = { key: [0, take.seconds].join(), url }; gone(new URL(url).host); copy(url); } else { note.replaceChildren(el('p.note', {}, 'No link yet: ' + error + '. The recording is safe on this computer.')); note.hidden = false; }
    },
    leave() { unlend?.(); cancelAnimationFrame(beat); if (editor) { editor.terminate(); editor = null; removeCopy(take.id); } video.removeAttribute('src'); if (url.now) URL.revokeObjectURL(url.now); },
  };
}
