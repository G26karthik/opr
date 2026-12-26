# Google Drive: what the owner has to do

The code is finished and tested against a stand-in, and the button stays hidden until the manifest names a client of Google's. It is planned for 2.1 and lives on the branch `v2.1-google-drive`; 2.0 has none of it.
Before it ships, add to the privacy page and both store entries: `identity` and `www.googleapis.com` (asked for at the first use), the upload into the user's own Drive, and that the file is opened for everybody with the link.
It works in Chrome only; Edge and others have no Google sign-in for extensions, and OPR hides the button there.

OPR asks for one right, `drive.file`: the files it has made itself. Google calls that right non-sensitive, so no security assessment is needed. No fee is mentioned on Google's pages.

About 30 minutes, once, after the extension has an entry in the store (a draft is enough, because Google wants the ID):

1. **Copy the extension's ID** from the store dashboard: 32 letters.
2. **console.cloud.google.com** → new project "OPR" → APIs & Services → Library → *Google Drive API* → Enable.
3. **Google Auth Platform** → Branding: name "OPR", your support address (every user can see it: better not your private one), home page `https://g26karthik.github.io/opr/`, privacy page (`store/privacy.md`, once it is online). Audience: *External*. Data access: add `.../auth/drive.file`, nothing else.
4. **Clients** → Create → type **Chrome Extension** → paste the ID. Google shows a client number that ends in `.apps.googleusercontent.com`. It is no secret.
5. **Give that number to the next working session.** It goes into `src/manifest.json`:
   `"oauth2": { "client_id": "<number>", "scopes": ["https://www.googleapis.com/auth/drive.file"] }`
6. Test with your own account while the status is *Testing* (up to 100 named users; the permission ends after 7 days there). Then press *Publish app*.

Not certain, and only visible when you do it: whether Google accepts a github.io address when it checks name and logo. It asks for a domain that you have confirmed in Search Console. Without that check people see the address instead of the name, and the sign-in should still work.
