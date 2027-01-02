// Packs src/ into dist/opr-<version>.zip for the store, the same bytes every time: node store/package.mjs
import { deflateRawSync, crc32 } from 'node:zlib';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';

const root = path.join(import.meta.dirname, '..'), from = path.join(root, 'src'), { version } = JSON.parse(fs.readFileSync(path.join(from, 'manifest.json')));
const files = fs.readdirSync(from, { recursive: true, withFileTypes: true }).filter(f => f.isFile()).map(f => path.join(f.parentPath, f.name)).map(f => [path.relative(from, f).replaceAll('\\', '/'), fs.readFileSync(f)]);
files.push(['LICENSE.txt', fs.readFileSync(path.join(root, '../LICENSE-MIT'))]);
const text = /\.(js|json|html|css|txt)$/, head = [], body = [];
let at = 0;
for (const [name, raw] of files.sort((a, b) => a[0] < b[0] ? -1 : 1)) {
  // Windows checkouts may have other line ends.
  const data = text.test(name) ? Buffer.from(raw.toString().replaceAll('\r\n', '\n')) : raw, packed = deflateRawSync(data, { level: 9 }), title = Buffer.from(name);
  const common = Buffer.alloc(26);
  [20, 0x800, 8, 0, 0x5c21].forEach((v, i) => common.writeUInt16LE(v, i * 2)); // 1 January 2026
  [crc32(data), packed.length, data.length].forEach((v, i) => common.writeUInt32LE(v, 10 + i * 4));
  common.writeUInt16LE(title.length, 22);
  body.push(Buffer.from('PK\x03\x04'), common, title, packed);
  const rest = Buffer.alloc(14);
  rest.writeUInt32LE(at, 10);
  head.push(Buffer.from('PK\x01\x02'), Buffer.from([20, 0]), common, rest, title);
  at += 30 + title.length + packed.length;
}
const list = Buffer.concat(head), end = Buffer.alloc(22);
end.write('PK\x05\x06', 'latin1');
end.writeUInt16LE(files.length, 8);
end.writeUInt16LE(files.length, 10);
end.writeUInt32LE(list.length, 12);
end.writeUInt32LE(at, 16);
const zip = Buffer.concat([...body, list, end]), to = path.join(root, 'dist', 'opr-' + version + '.zip');
fs.mkdirSync(path.dirname(to), { recursive: true });
fs.writeFileSync(to, zip);
console.log(path.relative(root, to) + ', ' + files.length + ' files, ' + zip.length + ' bytes, sha256 ' + createHash('sha256').update(zip).digest('hex'));
