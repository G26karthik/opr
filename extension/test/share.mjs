// The share server in Node, with a stand-in for R2 in memory and an uplink of a chosen speed.
import http from 'node:http';
import { Readable } from 'node:stream';
import worker from '../share/worker.js';

export function share({ mbit = 0, token = 'test', broken = () => false } = {}) {
  const store = new Map(), log = [], bytes = async v => typeof v === 'string' ? Buffer.from(v) : Buffer.from(await new Response(v).arrayBuffer());
  const BUCKET = {
    put: async (k, v) => { store.set(k, await bytes(v)); },
    get: async (k, o) => { let b = store.get(k); if (!b) return null; if (o?.range) b = b.subarray(o.range.offset, o.range.offset + o.range.length); return { text: async () => b.toString(), arrayBuffer: async () => new Uint8Array(b).buffer }; },
    list: async ({ prefix, cursor }) => { const all = [...store.keys()].filter(k => k.startsWith(prefix)); return { objects: all.slice(0, 1000).map(key => ({ key })), truncated: all.length > 1000, cursor }; },
    delete: async keys => { for (const k of keys) store.delete(k); },
  };
  let line = Promise.resolve();
  return new Promise(ready => {
    const server = http.createServer(async (q, a) => {
      const parts = [];
      for await (const c of q) parts.push(c);
      const body = Buffer.concat(parts);
      if (mbit && body.length) { line = line.then(() => new Promise(r => setTimeout(r, body.length * 8 / mbit / 1000))); await line; }
      if (broken(q)) { a.destroy(); return; }
      const r = await worker.fetch(new Request('http://127.0.0.1:' + server.address().port + q.url, { method: q.method, headers: { ...q.headers, ...(body.length ? { 'content-length': String(body.length) } : {}) }, ...(body.length ? { body } : {}) }), { BUCKET, TOKEN: token });
      log.push([q.method, q.url, r.status]);
      a.writeHead(r.status, Object.fromEntries(r.headers));
      r.body ? Readable.fromWeb(r.body).on('error', () => a.destroy()).pipe(a) : a.end();
    });
    server.listen(0, '127.0.0.1', () => ready({ url: 'http://127.0.0.1:' + server.address().port, token, store, log, close: () => server.close() }));
  });
}
