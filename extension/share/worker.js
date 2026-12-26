// The whole share server: a Cloudflare Worker over one R2 bucket. A recording is stored as numbered blocks that are sent while it grows;
// block 0 is the small file header, which is replaced at the end. Nothing but video goes in, and nobody gets a list of what is there.
export const HEAD = 4096;
const MOST = 8 << 20; // bytes of one block
const ID = /^[\w-]{22}$/;
const json = (value, status = 200) => new Response(JSON.stringify(value), { status, headers: { 'content-type': 'application/json' } });
const safe = s => String(s).replace(/[&<>"']/g, c => '&#' + c.charCodeAt(0) + ';');
// '*' does not cover Authorization, so it is named.
const CORS = { 'access-control-allow-origin': '*', 'access-control-allow-headers': 'authorization', 'access-control-allow-methods': 'GET,PUT,POST,DELETE', 'access-control-max-age': '86400' };

export default {
  async fetch(request, env) {
    const url = new URL(request.url), [, area, id, rest] = url.pathname.split('/');
    if (area === 'v' && ID.test(id ?? '')) return view(request, env, url, id, rest);
    if (area !== 'api') return new Response('Not found', { status: 404 });
    if (request.method === 'OPTIONS') return new Response(null, { status: 204, headers: CORS });
    const answer = await api(request, env, url, id, rest);
    for (const k in CORS) answer.headers.set(k, CORS[k]);
    return answer;
  },
};

/** Compares without telling by its duration how much was right. */
async function same(a, b) {
  const hash = s => crypto.subtle.digest('SHA-256', new TextEncoder().encode(s)), [x, y] = (await Promise.all([hash(a), hash(b)])).map(h => new Uint8Array(h));
  return x.reduce((d, v, i) => d | v ^ y[i], 0) === 0;
}

async function api(request, env, url, id, rest) {
  if (!env.TOKEN || !(await same(request.headers.get('authorization') ?? '', 'Bearer ' + env.TOKEN))) return json({ error: 'The password is not right' }, 401);
  if (id === 'check') return json({ opr: 1 });
  if (!ID.test(id ?? '')) return json({ error: 'No such recording' }, 400);
  if (request.method === 'PUT' && /^\d{1,6}$/.test(rest)) {
    const size = Number(request.headers.get('content-length'));
    if (!size || size > MOST) return json({ error: 'A block has at most 8 MB' }, 413);
    // Only what OPR writes: the first block has to be the start of an MP4.
    if (rest === '0') {
      const head = await request.arrayBuffer(), type = String.fromCharCode(...new Uint8Array(head).slice(4, 8));
      if (type !== 'ftyp') return json({ error: 'Only video is stored here' }, 415);
      await env.BUCKET.put(id + '/0', head);
    } else await env.BUCKET.put(id + '/' + rest, request.body);
    return json({ ok: true });
  }
  if (request.method === 'POST' && rest === 'done') {
    const { size, block, title } = await request.json();
    if (!(size > 0 && block > 0 && block <= MOST)) return json({ error: 'Sizes are missing' }, 400);
    await env.BUCKET.put(id + '/meta', JSON.stringify({ size, block, title: String(title ?? 'Recording').slice(0, 200), at: Date.now() }));
    return json({ url: url.origin + '/v/' + id });
  }
  if (request.method === 'DELETE') {
    let gone = 0;
    for (let cursor, more = true; more;) {
      const list = await env.BUCKET.list({ prefix: id + '/', cursor });
      if (list.objects.length) await env.BUCKET.delete(list.objects.map(o => o.key));
      gone += list.objects.length;
      more = list.truncated;
      cursor = list.cursor;
    }
    return json({ deleted: gone });
  }
  return json({ error: 'Not possible' }, 405);
}

const PAGE = `body{margin:0;background:#14171c;color:#efebe3;font:500 16px/1.5 system-ui;min-height:100vh;display:grid;grid-template-rows:auto 1fr}header{padding:16px 24px;display:flex;gap:16px;justify-content:space-between}main{display:grid;place-items:center;padding:0 24px 24px}video{max-width:100%;max-height:calc(100vh - 90px);border-radius:6px;background:#000}a{color:inherit}`;

async function view(request, env, url, id, rest) {
  const stored = await env.BUCKET.get(id + '/meta'), meta = stored && JSON.parse(await stored.text());
  if (rest === 'video.mp4') return meta ? video(request, env, id, meta) : new Response('Not ready', { status: 404, headers: { 'retry-after': '2' } });
  if (rest) return new Response('Not found', { status: 404 });
  const title = safe(meta?.title ?? 'Recording'), file = url.origin + '/v/' + id + '/video.mp4';
  const html = `<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width"><meta name="robots" content="noindex"><title>${title}</title><meta property="og:title" content="${title}"><meta property="og:type" content="video.other"><meta property="og:video" content="${file}"><meta property="og:video:type" content="video/mp4"><style>${PAGE}</style>` + (meta
    ? `<header><span>${title}</span><a href="${file}" download="${title}.mp4">Download</a></header><main><video controls autoplay playsinline src="${file}"></video></main>`
    : `<meta http-equiv="refresh" content="1"><main><p>This recording is still arriving.</p></main>`);
  return new Response(html, { headers: { 'content-type': 'text/html; charset=utf-8', 'content-security-policy': "default-src 'none'; media-src 'self'; style-src 'unsafe-inline'", 'referrer-policy': 'no-referrer', 'x-content-type-options': 'nosniff', 'cache-control': 'no-store' } });
}

function video(request, env, id, { size, block }) {
  const range = /^bytes=(\d*)-(\d*)$/.exec(request.headers.get('range') ?? '');
  let from = 0, to = size - 1;
  if (range && (range[1] || range[2])) {
    if (range[1]) { from = Number(range[1]); if (range[2]) to = Math.min(to, Number(range[2])); } else from = Math.max(0, size - Number(range[2]));
    if (from > to) return new Response(null, { status: 416, headers: { 'content-range': 'bytes */' + size } });
  }
  const blockAt = at => at < HEAD ? 0 : 1 + Math.floor((at - HEAD) / block), startOf = n => n ? HEAD + (n - 1) * block : 0;
  let n = blockAt(from);
  const body = new ReadableStream({
    async pull(control) {
      if (n > blockAt(to)) return control.close();
      const start = startOf(n), offset = Math.max(0, from - start), end = Math.min(to + 1, startOf(n + 1)) - start;
      const part = await env.BUCKET.get(id + '/' + n, { range: { offset, length: end - offset } });
      if (!part) return control.error(new Error('block ' + n + ' is missing'));
      n++;
      control.enqueue(new Uint8Array(await part.arrayBuffer()));
    },
  });
  return new Response(request.method === 'HEAD' ? null : body, { status: range ? 206 : 200, headers: { 'content-type': 'video/mp4', 'accept-ranges': 'bytes', 'content-length': String(to - from + 1), 'x-content-type-options': 'nosniff', 'cache-control': 'public, max-age=31536000, immutable',
    ...(range && { 'content-range': 'bytes ' + from + '-' + to + '/' + size }) } });
}
