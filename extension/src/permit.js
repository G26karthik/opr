// A side panel cannot show Chrome's permission question, so it is asked once on a page of its own.
import { say } from './lib/talk.js';

const q = new URL(location).searchParams, want = q.get('want'), back = Number(q.get('back'));
document.getElementById('title').textContent = want === 'camera' ? 'May OPR use your camera?' : 'May OPR use your microphone?';
async function ask() {
  document.getElementById('no').hidden = true;
  try {
    const s = await navigator.mediaDevices.getUserMedia(want === 'camera' ? { video: true } : { audio: true });
    s.getTracks().forEach(t => t.stop());
    say('panel', { type: 'permitted', want });
    if (back) await chrome.tabs.update(back, { active: true }).catch(() => {});
    window.close();
  } catch (e) {
    document.getElementById('no').hidden = false;
    if (e.name === 'NotFoundError') document.getElementById('no').textContent = 'No ' + (want === 'camera' ? 'camera' : 'microphone') + ' was found on this computer.';
  }
}
document.getElementById('ask').onclick = ask;
ask();
