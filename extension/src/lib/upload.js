// Sends a file in fixed blocks, if need be while it grows. Block 0 holds only the header, so replacing it at the end costs 4 KB.
const HEAD = 4096;
const BLOCK = 1 << 20;

/** 128 random bits: whoever does not have the link cannot find the recording. */
export const newId = () => btoa(String.fromCharCode(...crypto.getRandomValues(new Uint8Array(16)))).replaceAll('+', '-').replaceAll('/', '_').slice(0, 22);

export class Uploader {
  next = 1;
  sent = 0;
  #line = Promise.resolve();

  /** `share`: {url, token, id, title}; `read(at, size)` gives bytes of the file, now or later. */
  constructor(share, read) { Object.assign(this, share, { read }); }

  async #call(path, method, body) {
    const r = await fetch(this.url + '/api/' + this.id + '/' + path, { method, body, headers: { authorization: 'Bearer ' + this.token } });
    if (!r.ok) throw Object.assign(new Error('The share server answered ' + r.status), { final: r.status >= 400 && r.status < 500 && r.status !== 408 && r.status !== 429 });
    return r.json();
  }

  async #retry(work) {
    for (let tries = 0; ; tries++) {
      try { return await work(); } catch (e) {
        if (e.final || tries >= 12) throw e;
        await new Promise(r => setTimeout(r, Math.min(8000, 250 * 2 ** tries)));
      }
    }
  }

  #send(block, at, size) {
    const data = this.read(at, size); // now: the file may be closed later
    this.#line = this.#line.then(async () => { const body = await data; await this.#retry(() => this.#call(block, 'PUT', body)); this.sent += size; });
    this.#line.catch(() => {}); // finish() tells
  }

  push(size) { while (HEAD + this.next * BLOCK <= size) { this.#send(this.next, HEAD + (this.next - 1) * BLOCK, BLOCK); this.next++; } }

  /** Sends what is left; resolves to {url}. */
  async finish(size) {
    this.push(size);
    const at = HEAD + (this.next - 1) * BLOCK;
    if (size > at) this.#send(this.next, at, size - at);
    this.#send(0, 0, Math.min(size, HEAD));
    await this.#line;
    return this.#retry(() => this.#call('done', 'POST', JSON.stringify({ size, block: BLOCK, title: this.title })));
  }
}

export async function uploadFile(server, file, title) {
  const up = new Uploader({ ...server, id: newId(), title }, (at, size) => file.slice(at, at + size));
  return (await up.finish(file.size)).url;
}

/** Takes a recording off the server that made its link. */
export const removeLink = (server, link) => fetch(server.url + '/api/' + link.split('/').at(-1) + '/all', { method: 'DELETE', headers: { authorization: 'Bearer ' + server.token } }).then(r => { if (!r.ok) throw new Error('The share server answered ' + r.status); });
