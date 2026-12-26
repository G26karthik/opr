// OPR against real products that run on this computer, in Docker, with invented users: node test/apps.mjs gitea|mattermost|rocketchat|gitlab|webmail
// Meant for hosted machines (.github/workflows/extension-apps.yml). Nothing is sent to anybody.
import { allowed, browser, out, serve, sleep } from './chrome.mjs';
import { execFileSync, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

const NAME = process.argv[2], USER = 'tester', SECRET = 'Synthetic-' + 4711 + '-user', MAIL = USER + '@example.test';
const docker = (...args) => execFileSync('docker', args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'] }).trim();
const up = async (url, minutes = 8, good = r => r.status < 400) => { for (const end = Date.now() + minutes * 6e4; Date.now() < end; await sleep(2000)) if (await fetch(url, { redirect: 'manual' }).then(good, () => false)) return; throw new Error('never came up: ' + url); };
const json = async (url, body, headers = {}) => { const r = await fetch(url, { method: 'POST', headers: { 'content-type': 'application/json', ...headers }, body: JSON.stringify(body) }), t = await r.text(); if (!r.ok) throw new Error(url + ' ' + r.status + ' ' + t.slice(0, 300)); return { ...JSON.parse(t || '{}'), headers: r.headers }; };
const fill = (page, fields, button) => page.run(`for (const [s, v] of ${JSON.stringify(Object.entries(fields))}) { const e = document.querySelector(s); if (!e) throw new Error('no ' + s); e.focus(); Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(e, v); for (const t of ['input', 'change']) e.dispatchEvent(new Event(t, { bubbles: true })); } await new Promise(r => setTimeout(r, 300)); document.querySelector(${JSON.stringify(button)}).click();`);

const APPS = {
  gitea: {
    async start() {
      docker('run', '-d', '--name', 'app', '-p', '3000:3000', '-e', 'GITEA__security__INSTALL_LOCK=true', '-e', 'GITEA__server__ROOT_URL=http://localhost:3000/', 'gitea/gitea:latest');
      await up('http://localhost:3000/api/healthz');
      docker('exec', '-u', 'git', 'app', 'gitea', 'admin', 'user', 'create', '--admin', '--username', USER, '--password', SECRET, '--email', MAIL, '--must-change-password=false');
      await json('http://localhost:3000/api/v1/user/repos', { name: 'project', auto_init: true }, { authorization: 'Basic ' + Buffer.from(USER + ':' + SECRET).toString('base64') });
    },
    login: 'http://localhost:3000/user/login', enter: page => fill(page, { '#user_name': USER, '#password': SECRET }, 'form button.primary, form .ui.primary.button'),
    page: 'http://localhost:3000/tester/project/issues/new', ready: "document.querySelector('textarea')",
    done: "[...document.querySelectorAll('textarea')].some(t => /attachments\\//.test(t.value)) || document.querySelector('.dz-success')",
  },
  mattermost: {
    async start() {
      docker('run', '-d', '--name', 'app', '-p', '8065:8065', 'mattermost/mattermost-preview:latest');
      const at = 'http://localhost:8065/api/v4';
      await up(at + '/system/ping');
      await json(at + '/users', { email: MAIL, username: USER, password: SECRET });
      const { headers } = await json(at + '/users/login', { login_id: USER, password: SECRET });
      await json(at + '/teams', { name: 'team', display_name: 'Team', type: 'O' }, { authorization: 'Bearer ' + headers.get('token') });
    },
    login: 'http://localhost:8065/login', enter: page => page.run(`localStorage.setItem('__landingPageSeen__', 'true'); const r = await fetch('/api/v4/users/login', { method: 'POST', headers: { 'content-type': 'application/json', 'x-requested-with': 'XMLHttpRequest' }, body: JSON.stringify({ login_id: '${USER}', password: '${SECRET}' }) }); if (!r.ok) throw new Error('login ' + r.status);`),
    page: 'http://localhost:8065/team/channels/town-square', ready: "document.querySelector('#post_textbox')", first: "[...document.querySelectorAll('button, a, span')].find(b => /figure it out myself/.test(b.innerText))",
    done: "document.querySelector('.file-preview .post-image__name, .file-preview__container .post-image__name') && !document.querySelector('.file-preview__container .progress-bar, .file-preview .post-image__uploadingTxt')",
  },
  rocketchat: {
    async start() {
      docker('network', 'create', 'n');
      docker('run', '-d', '--name', 'mongo', '--network', 'n', 'mongo:8.0', 'mongod', '--replSet', 'rs0', '--bind_ip_all');
      await sleep(8000);
      docker('exec', 'mongo', 'mongosh', '--quiet', '--eval', "rs.initiate({_id:'rs0',members:[{_id:0,host:'mongo:27017'}]})");
      await sleep(6000);
      docker('run', '-d', '--name', 'app', '--network', 'n', '-p', '3000:3000', '-e', 'ROOT_URL=http://localhost:3000', '-e', 'MONGO_URL=mongodb://mongo:27017/rocketchat?replicaSet=rs0', '-e', 'MONGO_OPLOG_URL=mongodb://mongo:27017/local?replicaSet=rs0',
        '-e', 'ADMIN_USERNAME=' + USER, '-e', 'ADMIN_PASS=' + SECRET, '-e', 'ADMIN_EMAIL=' + MAIL, '-e', 'ADMIN_NAME=Tester', '-e', 'OVERWRITE_SETTING_Show_Setup_Wizard=completed', '-e', 'OVERWRITE_SETTING_Accounts_TwoFactorAuthentication_Enabled=false', 'rocketchat/rocket.chat:latest');
      await up('http://localhost:3000/api/info', 10);
    },
    login: 'http://localhost:3000/home', wait: "document.querySelector('input[name=usernameOrEmail]')", enter: page => fill(page, { 'input[name=usernameOrEmail]': USER, 'input[name=password]': SECRET }, 'button[type=submit]'),
    page: 'http://localhost:3000/channel/general', ready: "document.querySelector('textarea[name=msg]')", first: "[...document.querySelectorAll('button')].find(b => b.innerText === 'Join')",
    done: "[...document.querySelectorAll('[role=dialog], dialog, [aria-label*=pload], [class*=omposer]')].some(e => /clip/.test(e.innerText) || [...e.querySelectorAll('input')].some(i => /clip/.test(i.value)))",
  },
  gitlab: {
    async start() {
      docker('run', '-d', '--name', 'app', '--shm-size', '256m', '-p', '8090:8090', '-e', "GITLAB_OMNIBUS_CONFIG=external_url 'http://localhost:8090'; puma['worker_processes'] = 0; prometheus_monitoring['enable'] = false", '-e', 'GITLAB_ROOT_PASSWORD=' + SECRET, 'gitlab/gitlab-ce:latest');
      await up('http://localhost:8090/users/sign_in', 14, r => r.status === 200);
      docker('exec', 'app', 'gitlab-rails', 'runner', "t = User.find_by_username('root').personal_access_tokens.create!(scopes: [:api], name: 'test', expires_at: 5.days.from_now); t.set_token('synthetic-token-4711'); t.save!");
      await json('http://localhost:8090/api/v4/projects', { name: 'project', initialize_with_readme: true }, { 'private-token': 'synthetic-token-4711' });
    },
    login: 'http://localhost:8090/users/sign_in', enter: page => fill(page, { '#user_login': 'root', '#user_password': SECRET }, 'button[type=submit]'),
    page: 'http://localhost:8090/root/project/-/issues/new', ready: "document.querySelector('textarea, [contenteditable=true]')",
    done: "[...document.querySelectorAll('textarea')].some(t => /\\/uploads\\//.test(t.value)) || document.querySelector('[contenteditable=true] video')",
  },
  webmail: {
    async start() {
      docker('network', 'create', 'n');
      docker('run', '-d', '--name', 'mail', '--network', 'n', '-e', 'GREENMAIL_OPTS=-Dgreenmail.setup.test.all -Dgreenmail.hostname=0.0.0.0 -Dgreenmail.auth.disabled', 'greenmail/standalone:latest');
      docker('run', '-d', '--name', 'app', '--network', 'n', '-p', '8081:80', '-e', 'ROUNDCUBEMAIL_DEFAULT_HOST=mail', '-e', 'ROUNDCUBEMAIL_DEFAULT_PORT=3143', '-e', 'ROUNDCUBEMAIL_SMTP_SERVER=mail', '-e', 'ROUNDCUBEMAIL_SMTP_PORT=3025', '-e', 'ROUNDCUBEMAIL_UPLOAD_MAX_FILESIZE=25M', 'roundcube/roundcubemail:latest');
      await up('http://localhost:8081/');
    },
    login: 'http://localhost:8081/', enter: page => fill(page, { '#rcmloginuser': MAIL, '#rcmloginpwd': SECRET }, '#rcmloginsubmit'),
    page: 'http://localhost:8081/?_task=mail&_action=compose', ready: "document.querySelector('#composebody')",
    done: "[...document.querySelectorAll('#attachment-list li')].some(l => /clip/.test(l.innerText) && !l.classList.contains('uploading'))",
  },
};

const app = APPS[NAME], s = await serve(), ext = allowed(), picture = async (page, name) => fs.writeFileSync(path.join(out, NAME + '-' + name + '.png'), Buffer.from((await page.send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
let b, failed = false;
try {
  const t = Date.now();
  await app.start();
  console.log(NAME + ' is up after ' + Math.round((Date.now() - t) / 1000) + ' s');
  spawnSync('ffmpeg', ['-v', 'error', '-y', '-f', 'lavfi', '-i', 'testsrc2=size=1280x720:rate=30:duration=4', '-c:v', 'libx264', '-pix_fmt', 'yuv420p', '-movflags', '+faststart', path.join(out, 'clip.mp4')]);
  b = await browser({ ext: ext.path });
  const page = await b.open(app.login, 1400, 1000), until = async (what, ms = 60000) => { for (const end = Date.now() + ms; ;) { if (await page.run('return !!(' + what + ')').catch(() => false)) return true; if (Date.now() > end) return false; await sleep(300); } };
  await sleep(4000);
  if (app.wait) await until(app.wait);
  await app.enter(page);
  await sleep(5000);
  await page.send('Page.navigate', { url: app.page });
  if (!(await until(app.ready))) { await picture(page, 'not-ready'); throw new Error('the page for writing never came'); }
  await sleep(3000);
  if (app.first && await until(app.first, 8000)) await page.run('const e = ' + app.first + '; e.click(); await new Promise(r => setTimeout(r, 1500));');
  await picture(page, 'before');
  const focus = await page.run("const e = document.activeElement; return e.tagName + ' ' + (e.name || e.id || e.className)"), own = await b.open(b.url('panel.html'), 420, 900);
  await page.send('Page.bringToFront');
  const before = Date.now(), how = await own.run(`const { aim, insert, leave } = await import('./lib/insert.js'), t = (await chrome.tabs.query({})).find(t => t.url?.startsWith(${JSON.stringify(new URL(app.page).origin)})), f = await (await fetch('${s.url}/out/clip.mp4')).blob(); const sure = await aim(t.id), how = sure && await insert(t.id, new File([f], 'clip.mp4', { type: 'video/mp4' })); await leave(t.id); return sure ? how : 'a question first';`);
  const ok = !!how && how !== 'a question first' && await until(app.done, 30000);
  await sleep(1500);
  await picture(page, 'after');
  console.log((ok ? 'ok   ' : 'FAIL ') + NAME + ' took the recording by ' + how + ' in ' + (Date.now() - before) + ' ms; the cursor was in ' + focus);
  failed = !ok;
} catch (e) { failed = true; console.log('FAIL ' + NAME + ' ' + e.stack); spawnSync('docker', ['logs', '--tail', '40', 'app'], { stdio: 'inherit' }); } finally { await b?.close(); s.close(); ext.remove(); process.exit(failed ? 1 : 0); }
