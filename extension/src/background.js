// Starts things and holds no state: Chrome may stop it at any time. What matters lives in the recorder document.
import { say } from './lib/talk.js';
import { COVER, overlay } from './lib/onpage.js';
import { SEAL } from './lib/seal.js';

const RUNNING = ['countdown', 'recording', 'paused'];
const phase = async () => (await chrome.storage.session.get('phase')).phase ?? 'idle';

let creating;
async function recorder() {
  // While it is being made it exists already, but does not listen yet.
  if (!creating && await chrome.offscreen.hasDocument()) return;
  creating ??= chrome.offscreen.createDocument({ url: 'recorder.html', reasons: ['DISPLAY_MEDIA', 'USER_MEDIA'], justification: 'Records the screen, the microphone and the camera while other pages are used.' })
    .finally(() => { creating = null; });
  await creating;
}

// The button opens the panel; during a recording it stops. The click also lets OPR reach the page it was made on, to put the recording there.
let clicked = 0;
chrome.action.onClicked.addListener(tab => {
  clicked = Date.now();
  chrome.sidePanel.open({ windowId: tab.windowId }).catch(() => chrome.tabs.create({ url: 'panel.html' }));
  phase().then(p => { if (RUNNING.includes(p)) say('recorder', { type: 'stop' }); });
  say('panel', { type: 'page' });
});

chrome.commands.onCommand.addListener(async command => {
  say('recorder', { type: command !== 'pause' ? command : (await phase()) === 'paused' ? 'resume' : 'pause' });
});

const LOOK = { countdown: ['', 'Starting. Click to cancel'], recording: ['REC', 'Recording. Click to stop'], paused: ['II', 'Paused. Click to stop'], saving: ['...', 'Saving'] };

chrome.runtime.onMessage.addListener((m, sender, answer) => {
  if (m.to !== 'background') return;
  (async () => {
    if (m.type === 'wake') await recorder();
    // Draw, hide, or neither, on the page on which Record is or was pressed.
    if (m.type === 'onpage') {
      // From the page itself (Esc) it is that page. The panel may be in a tab of its own, which is not meant.
      const tab = m.tab ?? (sender.url?.startsWith(chrome.runtime.getURL('')) ? undefined : sender.tab?.id);
      if (tab) await chrome.storage.session.set({ marked: tab });
      const done = await onPage(tab, { mode: m.mode, clear: m.clear });
      await note(tab ?? await home(), done, m.clear && 'user');
      say('panel', { type: 'onpage', mode: done ? m.mode : null, failed: !done });
    }
    // The page itself: more or less is hidden in it than before.
    if (m.type === 'hidden') { await note(sender.tab.id, m, 'page'); say('panel', { type: 'onpage' }); }
    // The recorder, before it begins. That a page lost what was hidden in it is said once.
    if (m.type === 'hidden?') {
      const tab = await home(), now = tab ? await note(tab, await onPage(tab, {})) : {};
      if (now.lost) await chrome.storage.session.remove('hidden' + tab);
      // Another tab may be chosen than this one.
      const any = Object.entries(await chrome.storage.session.get()).some(([key, of]) => key.startsWith('hidden') && of.count);
      return { ...now, any };
    }
    // The user wants the page recorded as it is now.
    if (m.type === 'uncover') { const tab = await home(); if (tab) await chrome.storage.session.remove('hidden' + tab); say('recorder', { type: 'guard', on: false }); }
    if (m.type === 'phase') {
      const [text, title] = m.still && RUNNING.includes(m.phase) ? ['!', 'The recorded picture stands still, as hidden parts would be seen. Click to stop'] : LOOK[m.phase] ?? ['', 'OPR'];
      await chrome.storage.session.set({ phase: m.phase, surface: m.surface ?? null });
      if (m.phase === 'recording') await rings(m.surface);
      // Drawing and rings stop before the recording begins and when it ends; what is hidden stays until the user shows it again.
      if (['choosing', 'countdown', 'saving', 'idle'].includes(m.phase)) {
        const { marked } = await chrome.storage.session.get('marked');
        for (const tab of new Set([marked, undefined])) await onPage(tab, { mode: null, rings: false });
        say('panel', { type: 'onpage', mode: null });
      }
      await chrome.action.setBadgeBackgroundColor({ color: '#d32a30' });
      await chrome.action.setBadgeTextColor({ color: '#ffffff' });
      await chrome.action.setBadgeText({ text: m.phase === 'countdown' && m.left ? String(m.left) : text });
      await chrome.action.setTitle({ title });
      if (m.phase === 'saving') await goHome();
      if (m.phase === 'done') {
        await chrome.storage.session.set({ fresh: m.id });
        // Stopped from Chrome's own bar with the panel closed: a panel may only be opened by a click, a page always.
        const { held } = await navigator.locks.query();
        if (Date.now() - clicked > 3000 && !held.some(l => l.name === 'panel')) await chrome.tabs.create({ url: 'panel.html#' + m.id });
      }
    }
  })().then(v => answer(v ?? true), e => answer({ error: String(e) }));
  return true;
});

const home = async () => (await chrome.storage.session.get('home')).home;

let noting = Promise.resolve();
/** Keeps how much is hidden in a tab. Hidden parts that are gone without a word of the page were lost with it; that stays so until the page vouches again or the user shows everything. */
function note(tab, now, by) {
  return noting = noting.catch(() => {}).then(async () => {
    const key = 'hidden' + tab, { [key]: was } = await chrome.storage.session.get(key), count = now?.count ?? 0;
    const next = { count, wider: !!now?.wider, lost: by !== 'user' && !now?.sealed && !!(was?.lost || now?.hold || was?.count && !count && !by) };
    await chrome.storage.session.set({ [key]: next });
    if (count) say('recorder', { type: 'watch' });
    if (tab === await home() && !next.lost && (count || by)) say('recorder', { type: 'guard', on: count > 0 });
    return next;
  });
}

/** Null where OPR may not: no click on its button there, or a page of the browser itself. Without a tab: the one on which Record was pressed. */
async function onPage(tab, want) {
  const id = tab ?? await home();
  if (!id) return null;
  const { ['hidden' + id]: was } = await chrome.storage.session.get('hidden' + id);
  want = { ...want, seal: SEAL, hold: !!(was?.lost || was?.count) };
  if (want.mode === 'hide' && !await chrome.scripting.insertCSS({ target: { tabId: id }, css: COVER, origin: 'USER' }).then(() => true, () => false)) return null;
  // Chrome leaves null out of the arguments, and "off" would arrive as "as you were".
  return chrome.scripting.executeScript({ target: { tabId: id }, func: overlay, args: [want.mode === null ? { ...want, mode: '' } : want] }).then(([r]) => r.result, () => null);
}

/** Rings where the user clicks, while their tab is recorded. */
async function rings(surface) {
  const { options } = await chrome.storage.local.get('options');
  if (surface === 'browser' && options?.rings !== false) await onPage(null, { rings: true });
}

// A page that was loaded anew has lost them.
chrome.tabs.onUpdated.addListener(async (id, change) => {
  if (change.status !== 'complete') return;
  const { home, phase, surface, marked } = await chrome.storage.session.get(['home', 'phase', 'surface', 'marked']);
  const key = 'hidden' + id, { [key]: was } = await chrome.storage.session.get(key);
  if (was?.count || was?.lost) await note(id, await onPage(id, {}));
  if (id === marked) say('panel', { type: 'onpage', mode: null });
  if (id === home && RUNNING.includes(phase)) await rings(surface);
});

/** Back to the page on which Record was pressed: that is where the recording is wanted. */
async function goHome() {
  const { home } = await chrome.storage.session.get('home'), tab = home && await chrome.tabs.get(home).catch(() => null);
  if (!tab) return;
  await chrome.tabs.update(tab.id, { active: true });
  await chrome.windows.update(tab.windowId, { focused: true });
}

// An update waits until nothing is being recorded.
chrome.runtime.onUpdateAvailable.addListener(async () => { if (!(await chrome.offscreen.hasDocument())) chrome.runtime.reload(); });

chrome.runtime.onInstalled.addListener(({ reason }) => { if (reason === 'install') chrome.tabs.create({ url: 'welcome.html' }); });

// After a crash the last phase is still on the button.
chrome.runtime.onStartup.addListener(() => chrome.action.setBadgeText({ text: '' }));
