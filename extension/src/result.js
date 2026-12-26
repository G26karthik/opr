// A finished recording: look at it, cut off its ends, send it on. Nothing here changes the recording; a cut or smaller copy is made when it is sent.
import { el, icon, size, time } from './lib/ui.js';
import { fileName, removeCopy, removeTake, takeFile, updateTake } from './lib/library.js';
import { aim, askBox, giveUp, insert, leave, lendToButton } from './lib/insert.js';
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

const NO_PAGE = "Go to the page that should get the video and click OPR's button in the toolbar there.";
class TooBig extends Error { constructor(made) { super('too big'); this.fits = made.fits; } }

export function result(take, why) {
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
  const hint = el('p.soft.small', {}, 'Drag the ends to cut the recording.'), title = el('p.soft.small.cut'), whither = el('p.soft.small');
  /** About how many bytes the part between the ends has. */
  const length = () => take.bytes * (range.end - range.start) / take.seconds;
  /** Says before the press what it does: a smaller copy, and who gets it. */
  const drawWhere = () => {
    const page = here(), limit = target();
    title.textContent = page?.own ? '' : page?.title ?? '';
    whither.textContent = (limit && length() > limit ? 'OPR makes a copy that fits ' + size(limit) + '. ' : '') + (page?.own ? 'For practice: nothing leaves this computer.' : page?.host ? 'This hands the video to ' + page.name + ', which uploads it as if you had attached it yourself.' : NO_PAGE);
  };
  const drawTrim = () => {
    const pct = t => t / take.seconds * 100 + '%';
    kept.style.left = pct(range.start);
    kept.style.right = 100 - range.end / take.seconds * 100 + '%';
    for (const [g, k] of [[from, 'start'], [to, 'end']]) { g.style.left = pct(range[k]); g.setAttribute('aria-valuenow', range[k].toFixed(1)); g.setAttribute('aria-valuetext', time(range[k])); }
    const cut = range.start > 0.01 || range.end < take.seconds - 0.01;
    facts.textContent = time(range.end - range.start) + (cut ? ' of ' + time(take.seconds) : '') + ', ' + size(length()) + ', ' + take.w + ' x ' + take.h;
    hint.hidden = cut;
    drawWhere();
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
  const gone = where => { take.sent = [...new Set([...(take.sent ?? []), where])]; updateTake(take.id, { sent: take.sent, links: take.links, link: take.link }).catch(() => {}); drawPlaces(); };
  if (take.link) take.sent = [...new Set([...(take.sent ?? []), new URL(take.link).host])];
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

  let working = false;
  const busy = on => { for (const b of buttons) b.disabled = on; send.disabled ||= !here()?.host; };
  const act = work => async () => {
    busy(working = true);
    note.hidden = true;
    try { await work(); } catch (e) {
      if (e instanceof TooBig) offer(e.fits);
      else if (e) { note.replaceChildren(el('p.note', {}, e.message)); note.hidden = false; }
    } finally { busy(working = false); }
  };

  /** It would only fit blurred. Rather than do that, say what does work. */
  function offer(fits) {
    const limit = target(), parts = Math.max(2, Math.ceil((range.end - range.start) / fits));
    note.replaceChildren(el('div.note', { style: { display: 'grid', gap: '10px' } },
      el('p', {}, 'At ' + size(limit) + ' text would no longer be readable. About ' + time(fits) + ' fit.'),
      el('div.pair', {}, el('button.pill', { onclick: () => { set('end', range.start + fits); tell('Now ' + time(fits) + ' long'); } }, 'Shorten it'), el('button.pill', { onclick: act(() => sendParts(parts)) }, 'Send ' + parts + ' parts'))));
    note.hidden = false;
  }

  /** Makes the files with `make` and gives them to the page that is beside the panel now, to the place in it that is meant now. */
  async function give(make) {
    const page = here();
    if (!page?.host) throw new Error(NO_PAGE);
    if (page.own) { for (const file of await make()) say('welcome', { type: 'put', file }); return page; }
    if (!(await aim(page.id).catch(() => { throw new Error('This page lets no extension in. Save the file, then drag it into the page.'); }))) await choose(page, page.name + ' has more than one place to write. Click into the text box that should get the video.');
    try {
      const files = await make();
      for (const [i, file] of files.entries()) {
        if (i) await new Promise(r => setTimeout(r, 1200)); // some pages lose the second of two that come at once
        await put(file, page);
      }
    } finally { leave(page.id); }
    return page;
  }
  async function put(file, page) {
    for (;;) {
      progress.hidden = false;
      const how = await insert(page.id, file, share => { progress.value = share; }).catch(() => { throw new Error('The page is no longer there, so it did not get the video. Go to the page you want, click OPR\'s button there and try again.'); }).finally(() => { progress.hidden = true; });
      if (how === null) await wait(page, "Now click the page's own attach or upload button. " + page.name + ' then gets the video, without a file window.', lendToButton, "The page's attach button was not used. Try again, or save the file and drag it in.");
      if (how !== 'changed') return gone(page.name);
      await choose(page, page.name + ' changed while the video was made ready, so nothing was handed over. Click into the text box that should get it.');
    }
  }
  const choose = (page, text) => wait(page, text, askBox, 'No text box was clicked, so nothing was handed over.');
  /** Says what to click in the page and waits for it. */
  let unwait = null;
  async function wait(page, text, work, missed) {
    let instead;
    const stop = what => { instead = what; giveUp(page.id); };
    unwait = () => stop('nothing');
    note.replaceChildren(el('div.note', { role: 'alert', style: { display: 'grid', gap: '10px' } }, el('p', {}, text),
      el('div.pair', {}, el('button.pill', { onclick: () => stop('save') }, 'Save a file'), el('button.pill', { onclick: () => stop('nothing') }, 'Cancel'))));
    note.hidden = false;
    const how = await work(page.id).catch(() => null);
    unwait = null;
    note.hidden = true;
    if (how && !instead) return;
    leave(page.id);
    if (instead === 'save') { await saveFile(); throw new Error("The file is saved. Drag it into the page from the browser's download button."); }
    throw instead ? null : new Error(missed);
  }
  async function sendParts(count) {
    const limit = target(), page = await give(async () => {
      for (let tries = 0; tries < 4 && count <= 12; tries++) try {
        const step = (range.end - range.start) / count, files = [];
        for (let i = 0; i < count; i++) files.push(await prepare(limit, { start: range.start + i * step, end: i === count - 1 ? range.end : range.start + (i + 1) * step }, ' (' + (i + 1) + ' of ' + count + ')'));
        return files;
      } catch (e) {
        if (!(e instanceof TooBig)) throw e;
        count = Math.max(count + 1, Math.ceil((range.end - range.start) / e.fits * 1.05));
      }
      throw new Error('Even in parts it does not fit ' + size(limit) + '. Save the file, or choose a place that takes more.');
    });
    tell(count + ' parts given to ' + page.name);
  }

  const send = el('button.pill.main.wide', { onclick: act(async () => { let file; const page = await give(async () => [file = await prepare(target())]); tell(size(file.size) + ' given to ' + page.name); }) }, icon('put'), el('span.cut'));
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
    const where = options.server ? new URL(options.server.url).host : 'your Google Drive', key = [range.start, range.end].join();
    if (shared?.key !== key) {
      await agreed(where, 'This uploads the recording to ' + where + '. Everybody who has the link can then watch it.');
      const file = await prepare(0);
      progress.hidden = false;
      progress.removeAttribute('value'); // how far it is, is not known
      const url = await (options.server ? uploadFile(options.server, file, take.title) : toDrive(file, share => { progress.value = share; })).finally(() => { progress.hidden = true; });
      shared = { key, url };
      take.links = [...(take.links ?? []), url];
      if (range.start < 0.01 && range.end > take.seconds - 0.01) take.link = url;
      gone(options.server ? new URL(url).host : 'Google Drive');
    }
    await copy(shared.url);
  }) }, icon('link'), options.server ? 'Upload, copy link' : 'Upload to Drive');
  let sure;
  const bin = el('button.danger', { onclick: async () => { if (!sure) { sure = true; bin.lastChild.textContent = 'Really?'; setTimeout(() => { sure = false; bin.lastChild.textContent = 'Delete'; }, 3000); return; } for (const l of new Set([take.link, ...(take.links ?? [])])) if (l && options.server && l.startsWith(options.server.url)) await removeLink(options.server, l).catch(() => tell('The copy on your server could not be removed.')); await removeTake(take.id); show('home'); } }, icon('bin'), 'Delete');
  const buttons = [send, save, link, bin], chosen = sizeChoice(() => { note.hidden = true; drawWhere(); });
  if (why) { note.replaceChildren(el('p.note', {}, why)); note.hidden = false; }

  return {
    root: [el('div', {}, name, el('div.row', {}, facts, el('button.pill.icon', { 'aria-label': 'All recordings', title: 'All recordings', onclick: () => show('list') }, icon('list'))), places), stage,
      el('div.row', {}, play, el('div.grow', {}, trim, hint)), chosen.field, note, progress, send, title, whither, el('div.actions', {}, save, link, bin), el('button.pill.wide', { onclick: () => show('home') }, 'New recording')],
    page(p) { send.lastChild.textContent = p?.host ? 'Put into ' + p.name : 'Put into a page'; chosen.name(); drawWhere(); busy(working); },
    link({ id, url, error }) {
      if (id !== take.id) return;
      if (url) { take.link = url; shared = { key: [0, take.seconds].join(), url }; gone(new URL(url).host); copy(url); } else { note.replaceChildren(el('p.note', {}, 'No link yet: ' + error + '. The recording is safe on this computer.')); note.hidden = false; }
    },
    leave() { unwait?.(); cancelAnimationFrame(beat); if (editor) { editor.terminate(); editor = null; removeCopy(take.id); } video.removeAttribute('src'); if (url.now) URL.revokeObjectURL(url.now); },
  };
}
