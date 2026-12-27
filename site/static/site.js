// The download for this computer, clips that play while they are seen, and the counter beside the tall block.
const $ = (s, e = document) => e.querySelector(s), $$ = (s, e = document) => [...e.querySelectorAll(s)];
(async () => {
  const button = $('#get'); if (!button) return;
  const d = navigator.userAgentData, os = (d?.platform || navigator.platform || '').toLowerCase(), phone = d?.mobile || /android|iphone|ipad/i.test(navigator.userAgent) || (os.startsWith('mac') && navigator.maxTouchPoints > 1);
  let arm = /aarch64|arm64/i.test(navigator.userAgent); try { arm = (await d.getHighEntropyValues(['architecture'])).architecture === 'arm'; } catch {}
  const key = phone ? null : os.startsWith('win') ? (arm ? 'winarm' : 'win') : os.startsWith('mac') ? 'mac' : os.includes('linux') ? (arm ? 'appimagearm' : 'appimage') : null, row = key && $('[data-file=' + key + ']');
  if (!row) { if (phone) $('#getnote').textContent = 'OPR runs on computers. Send yourself this page for later.'; return; }
  button.href = row.href; button.firstChild.textContent = 'Download for ' + { win: 'Windows', winarm: 'Windows on ARM', mac: 'Mac', appimage: 'Linux', appimagearm: 'Linux on ARM' }[key]; $('small', button).textContent = row.dataset.mb + ' MB, version ' + button.dataset.version;
  $('#getnote').innerHTML = { win: 'Unzip it and double-click opr.exe. Windows will <a href="#first-start">ask you once</a> whether you trust it.', mac: 'For Apple silicon. An older Mac needs the <a href="' + $('[data-file=macintel]').href + '">Intel version</a>. macOS will <a href="#first-start">ask you once</a> whether you trust it.', appimage: 'An AppImage: make it executable and start it.' }[key.replace('arm', '')];
})();
const calm = matchMedia('(prefers-reduced-motion: reduce)').matches;
const seen = new IntersectionObserver(all => all.forEach(({ target, isIntersecting }) => { if (isIntersecting && !calm) target.play().catch(() => {}); else target.pause(); }), { threshold: .4 });
$$('video.clip').forEach(v => { if (calm) v.controls = true; seen.observe(v); });
const film = $('#film'); if (film) $('button', film).addEventListener('click', () => { const v = $('video', film); film.classList.add('on'); v.controls = true; v.play(); v.focus(); });
const hour = $('.hour .obs'), count = $('#count');
if (hour) { const tell = () => { const r = hour.getBoundingClientRect(), mb = Math.max(0, Math.min(r.height, innerHeight * .62 - r.top)); count.textContent = Math.round(mb).toLocaleString('en-US'); }; addEventListener('scroll', () => requestAnimationFrame(tell), { passive: true }); tell(); }
