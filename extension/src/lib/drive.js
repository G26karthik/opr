// A link through the user's own Google Drive: no server, no account with us. OPR can only see the files it has put there (scope drive.file).
// It is offered once the manifest names the client that Google gives to the owner of OPR (store/google-drive.md), and only in Chrome itself:
// other browsers do not have Google's sign-in for extensions.
const API = 'https://www.googleapis.com', STEP = 16 * 262144; // parts have to be multiples of 256 KiB
export const hasDrive = !!chrome.runtime.getManifest().oauth2 && !!navigator.userAgentData?.brands.some(b => b.brand === 'Google Chrome');

/** The rights are asked for when somebody uses this for the first time, from a click. */
export const allowDrive = () => chrome.permissions.request({ permissions: ['identity'], origins: [API + '/*'] });

const failed = r => Object.assign(new Error('Google Drive answered ' + r.status), { status: r.status });

/** Uploads `file`, lets everyone with the link see it, and resolves to the link. */
export async function toDrive(file, onProgress = () => {}, again = true) {
  const { token } = await chrome.identity.getAuthToken({ interactive: true }), headers = { authorization: 'Bearer ' + token }, json = { ...headers, 'content-type': 'application/json' };
  const opened = await fetch(API + '/upload/drive/v3/files?uploadType=resumable&fields=id,webViewLink', { method: 'POST', headers: { ...json, 'x-upload-content-type': 'video/mp4', 'x-upload-content-length': String(file.size) }, body: JSON.stringify({ name: file.name, mimeType: 'video/mp4' }) });
  // A token that Google has taken back is still remembered by Chrome.
  if (opened.status === 401 && again) { await chrome.identity.removeCachedAuthToken({ token }); return toDrive(file, onProgress, false); }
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
