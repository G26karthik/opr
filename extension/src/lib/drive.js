// A link through the user's own Google Drive: no server, no account with us. OPR can only see the files it has put there (scope drive.file).
// It needs a client number that Google gives to the owner of OPR; without one this way is not offered.
export const CLIENT = '';
const SCOPE = 'https://www.googleapis.com/auth/drive.file', API = 'https://www.googleapis.com';
const STEP = 16 * 262144; // parts have to be multiples of 256 KiB

async function token(client) {
  const { drive } = await chrome.storage.session.get('drive');
  if (drive?.until > Date.now()) return drive.token;
  const ask = async interactive => {
    const state = crypto.randomUUID(), url = 'https://accounts.google.com/o/oauth2/v2/auth?' + new URLSearchParams({ client_id: client, response_type: 'token', scope: SCOPE, redirect_uri: chrome.identity.getRedirectURL(), state, ...(interactive ? {} : { prompt: 'none' }) });
    const answer = new URLSearchParams(new URL(await chrome.identity.launchWebAuthFlow({ url, interactive })).hash.slice(1));
    if (answer.get('state') !== state || !answer.get('access_token')) throw new Error('Google did not allow it.');
    return { token: answer.get('access_token'), until: Date.now() + (Number(answer.get('expires_in')) - 120) * 1000 };
  };
  const got = await ask(false).catch(() => ask(true));
  await chrome.storage.session.set({ drive: got });
  return got.token;
}

const failed = r => Object.assign(new Error('Google Drive answered ' + r.status), { status: r.status });

/** Uploads `file`, lets everyone with the link see it, and resolves to the link. */
export async function toDrive(file, onProgress = () => {}, client = CLIENT) {
  const headers = { authorization: 'Bearer ' + await token(client) }, json = { ...headers, 'content-type': 'application/json' };
  const opened = await fetch(API + '/upload/drive/v3/files?uploadType=resumable&fields=id,webViewLink', { method: 'POST', headers: { ...json, 'x-upload-content-type': 'video/mp4', 'x-upload-content-length': String(file.size) }, body: JSON.stringify({ name: file.name, mimeType: 'video/mp4' }) });
  if (opened.status === 401) await chrome.storage.session.remove('drive');
  if (!opened.ok) throw failed(opened);
  const place = opened.headers.get('location');
  let made, tries = 0;
  for (let at = 0; !made;) {
    // After a broken connection Google is asked how much has arrived.
    const lost = tries > 0, end = Math.min(file.size, at + STEP);
    const r = await fetch(place, { method: 'PUT', headers: { 'content-range': lost ? 'bytes */' + file.size : 'bytes ' + at + '-' + (end - 1) + '/' + file.size }, body: lost ? undefined : file.slice(at, end) }).catch(() => null);
    if (r?.ok) made = await r.json();
    else if (r?.status === 308) {
      const range = /-(\d+)$/.exec(r.headers.get('range') ?? '');
      at = range ? Number(range[1]) + 1 : 0;
      tries = 0;
    } else {
      if (r && r.status < 500 && r.status !== 429 || ++tries > 8) throw r ? failed(r) : new Error('Google Drive could not be reached.');
      await new Promise(z => setTimeout(z, Math.min(8000, 500 * 2 ** tries)));
    }
    onProgress(at / file.size);
  }
  const open = await fetch(API + '/drive/v3/files/' + made.id + '/permissions', { method: 'POST', headers: json, body: JSON.stringify({ role: 'reader', type: 'anyone' }) });
  if (!open.ok) throw new Error('The recording is in your Drive, but its link could not be opened for others (' + open.status + ').');
  return made.webViewLink;
}
