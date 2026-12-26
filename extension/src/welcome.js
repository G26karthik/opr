// Opened once after the installation: three steps, and a box to practise on.
import { channel } from './lib/talk.js';
import { size } from './lib/ui.js';

const box = document.getElementById('box');
function show(file) {
  const video = document.createElement('video'), done = document.createElement('p');
  Object.assign(video, { controls: true, playsInline: true, src: URL.createObjectURL(file) });
  done.textContent = size(file.size) + '. That is all there is to it. On the page you are writing on it works the same way.';
  box.replaceChildren(video, done);
  box.classList.add('full');
}
channel.addEventListener('message', ({ data }) => { if (data.to === 'welcome') show(data.file); });
box.ondragover = e => e.preventDefault();
box.ondrop = e => { e.preventDefault(); const [f] = e.dataTransfer.files; if (f?.type.startsWith('video/')) show(f); };
chrome.action.getUserSettings().then(({ isOnToolbar }) => { document.getElementById('pin').hidden = isOnToolbar; });
