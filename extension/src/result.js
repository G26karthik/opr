// A finished recording: look at it, cut off its ends, send it on. Nothing here changes the recording; a cut or smaller copy is made when it is sent.
import { el, icon, size, time } from './lib/ui.js';
import { fileName, removeCopy, removeTake, takeFile, updateTake } from './lib/library.js';
import { aim, askBox, giveUp, insert, leave, lendToButton } from './lib/insert.js';
import { removeLink, uploadFile } from './lib/upload.js';
import { say } from './lib/talk.js';
import { between, kept, total } from './lib/spans.js';
import { here, keep, options, show, sizeChoice, target, tell } from './panel.js';

let editor, drop = () => {};
/** Runs one job of the editor worker; `share` gets the progress. A job that is still running is stopped, and fails without a word. */
function edit(job, share) {
  editor?.terminate();
  drop();
  editor = new Worker('editor.js', { type: 'module' });
  editor.postMessage(job);
  return new Promise((yes, no) => {
    drop = () => no(null);
    editor.onmessage = ({ data }) => { if (data.made) yes(data.made); else if (data.error) no(new Error(data.error)); else share(data.share); };
    editor.onerror = e => no(new Error(e.message ?? 'The copy could not be made.'));
  });
}

const NO_PAGE = "Go to the page that should get the video and click OPR's button in the toolbar there.";
class TooBig extends Error { constructor(made) { super('too big'); this.fits = made.fits; } }

export function result(take, why) {
  const range = { start: 0, end: take.seconds }, url = { now: null }, whole = [[0, take.seconds]];
  let cuts = []; // parts taken out of the middle
  /** What is sent: what lies between the ends, without what was cut out. */
  const parts = () => kept(range.start, range.end, cuts);
  const seconds = () => total(parts());
  const isWhole = spans => spans.length === 1 && spans[0][0] < 0.01 && spans[0][1] > take.seconds - 0.01;
  const video = el('video.film', { playsInline: true, preload: 'auto' }), stage = el('div.stage', {}, video);
  const name = el('input.name', { value: take.title, 'aria-label': 'Title', spellcheck: false, onchange: () => { take.title = name.value.trim() || take.title; name.value = take.title; updateTake(take.id, { title: take.title }); } });
  const facts = el('p.soft.grow'), places = el('p.soft'), note = el('div', { hidden: true }), progress = el('progress', { max: 1, value: 0, hidden: true });
  const play = el('button.pill.icon', { onclick: () => { if (video.paused) { if (video.currentTime < range.start || video.currentTime >= range.end - 0.05) video.currentTime = range.start; video.play(); } else video.pause(); } });
  const playing = () => { play.replaceChildren(icon(video.paused ? 'play' : 'pause')); play.setAttribute('aria-label', video.paused ? 'Play' : 'Pause'); };
  video.onplay = video.onpause = playing;
  video.onclick = () => play.click();
  playing();
  takeFile(take.id).then(f => { video.src = url.now = URL.createObjectURL(f); }, () => tell('The file of this recording is gone.'));

  // The ends can be dragged, or moved with the arrow keys by a tenth of a second, with Shift by a whole one. So can the ends of a part that is cut out.
  const inside = el('i.kept'), needle = el('i.head'), rail = el('div.rail', {}, inside), trim = el('div.trim', {}, rail, needle);
  const hint = el('p.soft.small', {}, 'Drag the ends to cut the recording.'), title = el('p.soft.small.cut'), whither = el('p.soft.small');
  /** About how many bytes the part that is sent has. */
  const length = () => take.bytes * seconds() / take.seconds;
  /** The copy that was made last, or is being made: {key, file, bytes}. */
  let made = {};
  const keyOf = (spans, limit) => JSON.stringify([spans, limit]);
  /** What the page beside the panel has taken, so that nobody puts it there twice without knowing. */
  let given = null;
  /** Says before the press what it does: a smaller copy, and who gets it. After it, who has it. */
  const drawWhere = () => {
    const page = here(), limit = target(), had = given && given.tab === page?.id && given.host === page?.host;
    title.textContent = page?.own ? '' : page?.title ?? '';
    send.lastChild.textContent = page?.host ? 'Put into ' + page.name + (had ? ' again' : '') : 'Put into a page';
    const at = limit && length() > limit && made.key === keyOf(parts(), limit) ? made : {};
    const copy = !limit || length() <= limit || at.tooBig ? '' : at.bytes ? 'A copy of ' + size(at.bytes) + ' is ready. ' : 'OPR makes a copy that fits ' + size(limit) + '. ';
    whither.textContent = had ? given.text : copy + (page?.own ? 'For practice: nothing leaves this computer.' : page?.host ? 'This hands the video to ' + page.name + ', which uploads it as if you had attached it yourself.' : NO_PAGE);
  };
  let waits;
  /** What is too large is made to fit at once: Put then does not wait, and what cannot fit is said before the press. */
  function soon() {
    clearTimeout(waits);
    waits = setTimeout(() => {
      const limit = target(), key = keyOf(parts(), limit);
      if (working || given || !here()?.host || !limit || length() <= limit || made.key === key) return;
      const meant = () => key === keyOf(parts(), target()) && !working;
      prepare(limit).then(() => { if (meant()) drawWhere(); }, e => { if (e instanceof TooBig && meant()) offer(e.fits); });
    }, 800);
  }
  const pct = t => t / take.seconds * 100 + '%';
  const place = (g, t) => { g.style.left = pct(t); g.setAttribute('aria-valuenow', t.toFixed(1)); g.setAttribute('aria-valuetext', time(t)); };
  const undo = el('button.pill', { onclick: () => { cuts = []; drawCuts(); tell('Nothing is cut out of the middle now'); addCut.focus(); } });
  /** The marks and handles of what is cut out. Made anew only when their number changes, so that a drag and the keyboard stay. */
  function drawCuts() {
    for (const old of trim.querySelectorAll('.grip.inner')) old.remove();
    rail.replaceChildren(inside, ...cuts.map(() => el('i.gone')));
    cuts.forEach((cut, i) => {
      for (const [k, label] of [[0, 'Start'], [1, 'End']]) {
        const g = grip(label + ' of cut part ' + (i + 1) + '. Delete removes it.', t => {
          const was = cut[k];
          cut[k] = k ? Math.max(Math.min(take.seconds, t), cut[0] + 0.1) : Math.min(Math.max(0, t), cut[1] - 0.1);
          if (seconds() < 0.2) cut[k] = was;
          moved(cut[k]);
        }, () => cut[k]);
        g.classList.add('inner');
        g.addEventListener('keydown', e => { if (e.key === 'Delete' || e.key === 'Backspace') { e.preventDefault(); cuts.splice(i, 1); drawCuts(); addCut.focus(); } });
        g.dataset.cut = i;
        g.dataset.side = k;
        trim.insertBefore(g, to);
      }
    });
    note.hidden = true;
    drawTrim();
  }
  const drawTrim = () => {
    inside.style.left = pct(range.start);
    inside.style.right = 100 - range.end / take.seconds * 100 + '%';
    place(from, range.start);
    place(to, range.end);
    rail.querySelectorAll('.gone').forEach((m, i) => { m.style.left = pct(cuts[i][0]); m.style.width = pct(cuts[i][1] - cuts[i][0]); });
    for (const g of trim.querySelectorAll('.grip.inner')) place(g, cuts[g.dataset.cut][g.dataset.side]);
    const shorter = seconds() < take.seconds - 0.01;
    // A cut copy is not made yet: its size is a guess, and said as one.
    facts.textContent = time(seconds()) + (shorter ? ' of ' + time(take.seconds) + ', about ' : ', ') + size(length()) + ', ' + take.w + ' x ' + take.h;
    hint.hidden = shorter;
    undo.hidden = !cuts.length;
    undo.textContent = 'Undo ' + (cuts.length === 1 ? 'the cut part' : cuts.length + ' cut parts');
    given = null;
    drawWhere();
    soon();
  };
  /** After a handle has moved: show the picture at that place. */
  const moved = t => {
    video.pause();
    video.currentTime = Math.min(t, take.seconds - 0.05);
    note.hidden = true;
    drawTrim();
  };
  const set = (k, t) => {
    const was = range[k];
    range[k] = k === 'start' ? Math.min(Math.max(0, t), range.end - 0.2) : Math.max(Math.min(take.seconds, t), range.start + 0.2);
    if (seconds() < 0.2) range[k] = was;
    moved(range[k]);
  };
  const timeAt = e => { const r = trim.getBoundingClientRect(); return (e.clientX - r.x) / r.width * take.seconds; };
  function grip(label, change, exact) {
    return el('button.grip', { role: 'slider', 'aria-label': label, 'aria-valuemin': 0, 'aria-valuemax': take.seconds.toFixed(1),
      onpointerdown: e => { e.stopPropagation(); e.target.setPointerCapture(e.pointerId); e.target.onpointermove = m => change(timeAt(m)); e.target.onpointerup = () => { e.target.onpointermove = null; }; },
      onkeydown: e => {
        const now = exact(), step = e.shiftKey ? 1 : 0.1, next = { ArrowLeft: now - step, ArrowDown: now - step, ArrowRight: now + step, ArrowUp: now + step, Home: 0, End: take.seconds }[e.key];
        if (next !== undefined) { e.preventDefault(); change(next); }
      } });
  }
  const from = grip('Start of the recording', t => set('start', t), () => range.start), to = grip('End of the recording', t => set('end', t), () => range.end);
  trim.append(from, to);
  trim.onpointerdown = e => { video.currentTime = Math.min(range.end, Math.max(range.start, timeAt(e))); };
  const addCut = el('button.pill', { onclick: () => {
    const long = Math.min(2, seconds() / 4);
    if (long < 0.2) return tell('Too short to cut a part out of it');
    let at = video.currentTime;
    if (at < range.start + 0.2 || at > range.end - long - 0.2) at = (range.start + range.end - long) / 2;
    cuts.push([at, at + long]);
    drawCuts();
    moved(at);
    trim.querySelector('.grip.inner[data-cut="' + (cuts.length - 1) + '"]').focus();
    tell('Drag its two handles over what should go');
  } }, 'Cut out a part');
  const pauses = el('button.pill', { onclick: () => act(findPauses)() }, 'Cut out pauses');
  async function findPauses() {
    progress.hidden = false;
    progress.value = 0;
    const { cuts: found } = await edit({ id: take.id, find: true, covered: take.covered }, share => { progress.value = share; }).finally(() => { progress.hidden = true; });
    const fresh = found.filter(([a, b]) => b > range.start && a < range.end && !cuts.some(([c, d]) => c < b && d > a));
    if (!fresh.length) return tell('No pauses found: something is heard or moves all the time');
    const before = seconds(), was = cuts;
    cuts = [...cuts, ...fresh];
    if (seconds() < 0.2) { cuts = was; return tell('Nothing would be left'); }
    drawCuts();
    tell(time(before - seconds()) + ' of waiting cut out. Check it, then send.');
  }
  let beat;
  const tick = () => {
    needle.style.left = video.currentTime / take.seconds * 100 + '%';
    if (!video.paused && video.currentTime >= range.end) { video.pause(); video.currentTime = range.end; }
    const skip = !video.paused && cuts.find(([a, b]) => video.currentTime >= a && video.currentTime < b - 0.05);
    if (skip && !video.seeking) video.currentTime = Math.min(skip[1], range.end);
    beat = requestAnimationFrame(tick);
  };
  tick();

  // Where copies of this recording are, so that nobody has to guess what has left the computer.
  const drawPlaces = () => { places.textContent = take.sent?.length ? 'On this computer, and given to ' + take.sent.join(', ') : 'Only on this computer'; };
  const gone = where => { take.sent = [...new Set([...(take.sent ?? []), where])]; updateTake(take.id, { sent: take.sent, links: take.links, link: take.link }).catch(() => {}); drawPlaces(); };
  if (take.link) take.sent = [...new Set([...(take.sent ?? []), new URL(take.link).host])];
  drawPlaces();

  /** The file that is sent: the recording itself where possible, otherwise a cut or smaller copy, which is kept until something changes. */
  async function prepare(limit, spans = parts()) {
    if (isWhole(spans) && (!limit || take.bytes <= limit)) return takeFile(take.id, take.title);
    const key = keyOf(spans, limit);
    let mine = made;
    if (mine.key !== key) {
      mine = made = { key };
      // That it cannot fit is kept too, and said again without another try.
      mine.file = copyOf(limit, spans).then(f => { mine.bytes = f.size; return f; }, e => { if (e instanceof TooBig) mine.tooBig = true; else if (made === mine) made = {}; throw e; });
    }
    return new File([await mine.file], fileName(take.title), { type: 'video/mp4' });
  }
  async function copyOf(limit, spans) {
    progress.value = 0;
    progress.hidden = false;
    // Unhidden with every step: the end of a job that was stopped may come after the next one has begun.
    const m = await edit({ id: take.id, to: 'x-' + take.id, spans, target: limit || undefined }, share => { progress.hidden = false; progress.value = share; }).finally(() => { progress.hidden = true; });
    if (m.tooBig) throw new TooBig(m);
    // Kept in memory: the next copy is written to the same place.
    const file = new Blob([await (await takeFile('x-' + take.id)).arrayBuffer()]);
    await removeTake('x-' + take.id);
    return file;
  }

  let working = false;
  const busy = on => { for (const b of [addCut, pauses, undo, ...buttons]) b.disabled = on; send.disabled ||= !here()?.host; };
  const act = work => async () => {
    busy(working = true);
    note.hidden = true;
    try { await work(); } catch (e) {
      if (e instanceof TooBig) offer(e.fits);
      else if (e) { note.replaceChildren(el('p.note', {}, e.message)); note.hidden = false; }
    } finally { busy(working = false); drawWhere(); if (note.hidden) soon(); }
  };
  /** Keeps what the page has just taken under the button. */
  const taken = (page, what) => { if (!page.own) given = { tab: page.id, host: page.host, text: page.name + ' has taken ' + what + '. Look at it there before you post.' }; };

  /** It would only fit blurred. Rather than do that, say what does work. */
  function offer(fits) {
    const limit = target(), count = Math.max(2, Math.ceil(seconds() / fits));
    note.replaceChildren(el('div.note', { style: { display: 'grid', gap: '10px' } },
      el('p', {}, 'At ' + size(limit) + ' text would no longer be readable. About ' + time(fits) + ' fit.'),
      el('div.pair', {}, el('button.pill', { onclick: () => { set('end', between(parts(), 0, fits).at(-1)[1]); tell('Now ' + time(fits) + ' long'); } }, 'Shorten it'), el('button.pill', { onclick: act(() => sendParts(count)) }, 'Send ' + count + ' parts'))));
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
      const all = parts(), files = [], split = ([from, to], n) => Array.from({ length: n }, (_, i) => [from + (to - from) * i / n, from + (to - from) * (i + 1) / n]);
      const left = split([0, total(all)], count);
      // What happens in a recording is not spread evenly: only the part that is too big is split again, and the others stay as they are.
      while (left.length) {
        const part = left.shift();
        try { files.push(await prepare(limit, between(all, ...part))); } catch (e) {
          if (!(e instanceof TooBig)) throw e;
          left.unshift(...split(part, Math.max(2, Math.ceil((part[1] - part[0]) / e.fits * 1.05))));
          if (files.length + left.length > 12) throw new Error('Even in parts it does not fit ' + size(limit) + '. Save the file, or choose a place that takes more.');
        }
      }
      count = files.length;
      return files.map((f, i) => new File([f], fileName(take.title + ' (' + (i + 1) + ' of ' + count + ')'), { type: f.type }));
    });
    taken(page, count + ' parts');
    tell(count + ' parts given to ' + page.name);
  }

  const send = el('button.pill.main.wide', { onclick: act(async () => { let file; const page = await give(async () => [file = await prepare(target())]); taken(page, size(file.size)); tell(size(file.size) + ' given to ' + page.name); }) }, icon('put'), el('span.cut'));
  async function saveFile() {
    const file = await prepare(options.target === 'auto' ? 0 : target()), href = URL.createObjectURL(file);
    el('a', { href, download: file.name }).click();
    setTimeout(() => URL.revokeObjectURL(href), 60000);
    tell(size(file.size) + ' saved');
  }
  const save = el('button', { onclick: act(saveFile) }, icon('save'), 'Save MP4');
  const copy = async url => { try { await navigator.clipboard.writeText(url); tell('Link copied'); } catch { tell('The link is ready. Press the button once more to copy it.'); } };
  // The upload that ran while recording belongs to the whole recording; a cut one gets a link of its own.
  let shared = take.link && { key: JSON.stringify(whole), url: take.link };
  /** Before the first upload to a place: what that means. Resolves when it is wanted, and rejects with null when it is not. */
  const agreed = async (where, text) => {
    if (options.agreed?.includes(where)) return;
    await new Promise((yes, no) => {
      note.replaceChildren(el('div.note', { role: 'alert', style: { display: 'grid', gap: '10px' } }, el('p', {}, text),
        el('div.pair', {}, el('button.pill', { onclick: () => yes() }, 'Upload'), el('button.pill', { onclick: () => no(null) }, 'Cancel'))));
      note.hidden = false;
    }).finally(() => { note.hidden = true; });
    keep({ agreed: [...(options.agreed ?? []), where] });
  };
  const link = el('button', { hidden: !options.server, onclick: act(async () => {
    const where = new URL(options.server.url).host, spans = parts(), key = JSON.stringify(spans);
    if (shared?.key !== key) {
      await agreed(where, 'This uploads the recording to ' + where + '. Everybody who has the link can then watch it.');
      const file = await prepare(0, spans);
      progress.hidden = false;
      progress.removeAttribute('value'); // how far it is, is not known
      const url = await uploadFile(options.server, file, take.title).finally(() => { progress.hidden = true; });
      shared = { key, url };
      take.links = [...(take.links ?? []), url];
      if (isWhole(spans)) take.link = url;
      gone(new URL(url).host);
    }
    await copy(shared.url);
  }) }, icon('link'), 'Upload, copy link');
  let sure;
  const bin = el('button.danger', { onclick: async () => { if (!sure) { sure = true; bin.lastChild.textContent = 'Really?'; setTimeout(() => { sure = false; bin.lastChild.textContent = 'Delete'; }, 3000); return; } for (const l of new Set([take.link, ...(take.links ?? [])])) if (l && options.server && l.startsWith(options.server.url)) await removeLink(options.server, l).catch(() => tell('The copy on your server could not be removed.')); await removeTake(take.id); show('home'); } }, icon('bin'), 'Delete');
  const buttons = [send, save, link, bin], chosen = sizeChoice(() => { note.hidden = true; given = null; drawWhere(); soon(); });
  if (why) { note.replaceChildren(el('p.note', {}, why)); note.hidden = false; }
  drawTrim();

  return {
    root: [el('div', {}, name, el('div.row', {}, facts, el('button.pill.icon', { 'aria-label': 'All recordings', title: 'All recordings', onclick: () => show('list') }, icon('list'))), places), stage,
      el('div.row', {}, play, el('div.grow', {}, trim, hint)), el('div.cuts', {}, addCut, pauses, undo), chosen.field,
      // In sight however low the panel is: the button, and what OPR asks or says about it.
      el('div.dock', {}, note, progress, send, title, whither), el('div.actions', {}, save, link, bin), el('button.pill.wide', { onclick: () => show('home') }, 'New recording')],
    first: play,
    page() { chosen.name(); drawWhere(); busy(working); soon(); },
    link({ id, url, error }) {
      if (id !== take.id) return;
      if (url) { take.link = url; shared = { key: JSON.stringify(whole), url }; gone(new URL(url).host); copy(url); } else { note.replaceChildren(el('p.note', {}, 'No link yet: ' + error + '. The recording is safe on this computer.')); note.hidden = false; }
    },
    leave() { clearTimeout(waits); unwait?.(); cancelAnimationFrame(beat); if (editor) { editor.terminate(); editor = null; removeCopy(take.id); } video.removeAttribute('src'); if (url.now) URL.revokeObjectURL(url.now); },
  };
}
