const PATHS = {
  camera: 'M3 7.5A1.5 1.5 0 0 1 4.500 6h9A1.5 1.5 0 0 1 15 7.5v9a1.5 1.5 0 0 1-1.500 1.500h-9A1.5 1.5 0 0 1 3 16.500zM15 10.500l5-3v9l-5-3',
  mic: 'M12 3a3 3 0 0 0-3 3v5a3 3 0 0 0 6 0V6a3 3 0 0 0-3-3zM5.500 11a6.500 6.500 0 0 0 13 0M12 17.500V21',
  off: 'M4 4l16 16', more: 'M7 10l5 5 5-5', gear: 'M4 7h10M18 7h2M4 17h2M10 17h10M16 4.500v5M8 14.500v5', list: 'M4 6h16M4 12h16M4 18h16', back: 'M14.500 6l-6 6 6 6',
  pause: 'M9 6v12M15 6v12', play: 'M8 5.500v13l10.500-6.500z', save: 'M12 4v11M7.500 11l4.500 4.500 4.500-4.500M5 19.500h14', bin: 'M5 7h14M9.500 7V4.500h5V7M7 7l1 12.500h8L17 7',
  link: 'M10 14a4 4 0 0 0 6 .4l2.500-2.500a4 4 0 0 0-5.700-5.700L11.500 7.500M14 10a4 4 0 0 0-6-.4L5.500 12.100a4 4 0 0 0 5.700 5.700l1.300-1.300', put: 'M4 14v4.500h16V14M12 3v11M8 10l4 4 4-4',
};
export function icon(name, off) {
  const s = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  s.setAttribute('viewBox', '0 0 24 24');
  s.setAttribute('aria-hidden', 'true');
  for (const d of [PATHS[name], off && PATHS.off]) if (d) s.appendChild(document.createElementNS(s.namespaceURI, 'path')).setAttribute('d', d);
  return s;
}

/** el('button.pill.main', {onclick, 'aria-label': ...}, ...children) */
export function el(what, props = {}, ...children) {
  const [tag, ...classes] = what.split('.'), e = document.createElement(tag);
  e.className = classes.join(' ');
  if (tag === 'button') e.type = 'button';
  for (const [k, v] of Object.entries(props)) {
    if (v === undefined || v === null || v === false && !k.startsWith('aria')) continue;
    if (k === 'style') Object.assign(e.style, v);
    else if (k in e && !k.startsWith('aria')) e[k] = v;
    else e.setAttribute(k, v);
  }
  e.append(...children.flat().filter(c => c !== null && c !== undefined && c !== false));
  return e;
}

export const time = s => { s = Math.max(0, Math.floor(s + 0.05)); const h = Math.floor(s / 3600), m = Math.floor(s / 60) % 60, p = n => String(n).padStart(2, '0'); return (h ? h + ':' + p(m) : m) + ':' + p(s % 60); };
export const size = b => b < 1e6 ? Math.max(1, Math.round(b / 1000)) + ' KB' : b < 1e7 ? (b / 1e6).toFixed(1) + ' MB' : Math.round(b / 1e6) + ' MB';
