// Starts things and holds no state: Chrome may stop it at any time. What matters lives in the recorder document.
import { say } from './lib/talk.js';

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

chrome.runtime.onMessage.addListener((m, _, answer) => {
  if (m.to !== 'background') return;
  (async () => {
    if (m.type === 'wake') await recorder();
    if (m.type === 'phase') {
      const [text, title] = LOOK[m.phase] ?? ['', 'OPR'];
      await chrome.storage.session.set({ phase: m.phase });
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
  })().then(() => answer(true), e => answer({ error: String(e) }));
  return true;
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
