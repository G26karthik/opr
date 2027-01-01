// The download for this computer, clips that play while they are seen, the film, and table cells that keep their names on a phone.
const $ = (s, e = document) => e.querySelector(s), $$ = (s, e = document) => [...e.querySelectorAll(s)];
(async () => {
  const button = $('#get'); if (!button) return;
  const d = navigator.userAgentData, os = (d?.platform || navigator.platform || '').toLowerCase(), phone = d?.mobile || /android|iphone|ipad/i.test(navigator.userAgent) || (os.startsWith('mac') && navigator.maxTouchPoints > 1);
  let arm = /aarch64|arm64/i.test(navigator.userAgent); try { arm = (await d.getHighEntropyValues(['architecture'])).architecture === 'arm'; } catch {}
  const key = phone ? null : os.startsWith('win') ? (arm ? 'winarm' : 'win') : os.startsWith('mac') ? 'mac' : os.includes('linux') ? (arm ? 'appimagearm' : 'appimage') : null, row = key && $('[data-file=' + key + ']');
  if (phone) { // nothing to install here: send the page on
    const say = (big, small) => { button.firstChild.textContent = big; $('small', button).textContent = small; };
    say('Send to my computer', 'Share this page, or copy its link');
    button.addEventListener('click', async e => {
      e.preventDefault(); const url = $('link[rel=canonical]').href;
      if (navigator.share) try { await navigator.share({ title: 'OPR', url }); return; } catch (err) { if (err.name === 'AbortError') return; }
      try { await navigator.clipboard.writeText(url); say('Link copied', 'Paste it on your computer'); } catch { $('#getnote').textContent = 'Open this on your computer: ' + url; }
    });
  }
  if (!row) return;
  row.closest('li').classList.add('mine'); $('details[data-os=' + key.replace('arm', '') + ']').open = true;
  button.href = row.href; button.firstChild.textContent = 'Download for ' + { win: 'Windows', winarm: 'Windows on ARM', mac: 'Mac', appimage: 'Linux', appimagearm: 'Linux on ARM' }[key]; $('small', button).textContent = row.dataset.mb + ' MB, version ' + button.dataset.version;
  $('#getnote').innerHTML = { win: 'Unzip it and double-click opr.exe. Windows will <a href="#first-start">ask you once</a> whether you trust it.', mac: 'For Apple silicon. An older Mac needs the <a href="' + $('[data-file=macintel]').href + '">Intel version</a>. macOS will <a href="#first-start">ask you once</a> whether you trust it.', appimage: 'An AppImage, ' + row.dataset.mb + ' MB: make it executable and start it.' }[key.replace('arm', '')];
})();
const calm = matchMedia('(prefers-reduced-motion: reduce)').matches;
let still = calm;
const seen = new IntersectionObserver(all => all.forEach(({ target, isIntersecting }) => { if (isIntersecting && !still) target.play().catch(() => {}); else target.pause(); }), { threshold: .4 });
const stop = $('.still'); if (stop && !calm) { stop.hidden = false; stop.addEventListener('click', () => { still = !still; stop.setAttribute('aria-pressed', still); $$('video.clip').forEach(v => { seen.unobserve(v); seen.observe(v); }); }); }
$$('video.clip').forEach(v => { if (calm && !v.matches('.hero-clip')) v.controls = true; seen.observe(v); });
$$('video[data-tall]').forEach(v => { if (matchMedia('(max-width: 600px) and (orientation: portrait)').matches) v.poster = v.dataset.tall; }); // the same query as the sources in index.html
$$('.film').forEach(film => { const v = $('video', film), start = () => { if (v.controls) return; film.classList.add('on'); v.controls = true; v.play().catch(() => {}); v.focus(); }; [v, $('.play', film)].forEach(e => e.addEventListener('click', start)); });
$$('.scroll').forEach(box => { const names = $$('thead th', box).map(h => h.textContent); $$('tbody tr', box).forEach(r => $$('td', r).forEach((c, i) => { c.dataset.h = names[i]; const all = document.createElement('span'); all.append(...c.childNodes); c.append(all); })); box.classList.add('labelled'); });
