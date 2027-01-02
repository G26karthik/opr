// Which encoders and which graphics this browser offers: node test/ways.mjs
import { browser } from './chrome.mjs';
const b = await browser();
try {
  const p = await b.open(b.url('panel.html'), 420, 900);
  console.log((await b.send('Browser.getVersion')).product, process.platform, process.arch);
  console.log(JSON.stringify(await p.run(`const { encoders } = await import('./lib/encoder.js'), { SoundEncoder } = await import('./lib/sound.js'), g = new OffscreenCanvas(8, 8).getContext('webgl2'), x = g?.getExtension('WEBGL_debug_renderer_info');
    return { pictures: (await encoders(1920, 1080, 30)).map(w => w.hardwareAcceleration + ' ' + w.bitrateMode), sound: (await SoundEncoder.create(() => {}, () => {}))?.config.codec, graphics: g && g.getParameter(x ? x.UNMASKED_RENDERER_WEBGL : g.RENDERER) };`), null, 1));
} finally { await b.close(); process.exit(0); }
