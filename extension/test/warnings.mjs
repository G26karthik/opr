// What Chrome would warn about at install, asked from Chrome itself: node test/warnings.mjs
import { browser, here } from './chrome.mjs';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
const manifest = JSON.parse(fs.readFileSync(path.join(here, '../src/manifest.json'))), ext = fs.mkdtempSync(path.join(os.tmpdir(), 'opr-ext-'));
fs.writeFileSync(path.join(ext, 'manifest.json'), JSON.stringify({ manifest_version: 3, name: 'asks', version: '1', permissions: ['management'] }));
fs.writeFileSync(path.join(ext, 'p.html'), '<title>p</title>');
const b = await browser({ ext }), p = await b.open(b.url('p.html'), 400, 300), ask = m => p.run(`return chrome.management.getPermissionWarningsByManifest(${JSON.stringify(JSON.stringify(m))})`);
console.log('as it ships:', await ask(manifest));
console.log('with Google Drive:', await ask({ ...manifest, permissions: [...manifest.permissions, 'identity'] }));
console.log('for comparison, access to all sites:', await ask({ ...manifest, host_permissions: ['<all_urls>'] }));
await b.close();
fs.rmSync(ext, { recursive: true, force: true });
process.exit(0);
