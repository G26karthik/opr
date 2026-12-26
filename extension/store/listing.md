# Store entry

Everything to paste into the Chrome Web Store dashboard. Microsoft's store (free account) takes the same package and texts.
Not submitted. The account costs 5 dollars once, needs two-step sign-in, and is opened by the owner.

## Listing

**Name:** OPR: screen recorder
**Summary** (from the manifest, 132 characters at most): Record a tab, a window or the screen, and put the small MP4 straight into the page you are writing on. No account, no cloud.
**Category:** Workflow and planning. **Language:** English.
**Pictures:** `store/pictures/1` to `5` (1280 x 800), `tile-440x280`, `tile-1400x560`; icon from the package. `npm run pictures` makes them again from the real extension.

**Description:**

> Record it. Put it where you are writing.
>
> You are filing a bug, answering a mail or explaining something in a chat, and showing would be quicker than typing. Click OPR, record, and put the video straight into the page you are writing on. It arrives like a file you attached yourself.
>
> SMALL ENOUGH TO BE TAKEN
> Many places refuse files over 10 MB. OPR watches the size while you record and shows how many minutes are left. If a recording is too long, OPR makes it fit; if the text in it would become unreadable, it says so and offers a shorter cut or several parts.
>
> RECORD WHAT YOU NEED
> A browser tab, a window, the whole screen, or only yourself. Camera in a circle, a square or wide, placed, sized and framed as you like, also while recording. Microphone and the sound of the tab. Pause, mute, shortcuts.
>
> NOTHING GETS LOST
> The file is complete every second while you record. If the browser crashes, the recording is there when you come back.
>
> YOURS
> Recordings stay on your computer until you put them somewhere. No account, no mark in the picture, no limit of minutes or videos. OPR sees a page only after you clicked its button there. Open source.
>
> GOOD TO KNOW
> Needs Chrome 130 or later. Very few pages let no extension in; there you save the file and drag it in. For links instead of files you can connect storage of your own.

Do not add lists of site names or the names of other recorders: the store counts that as keyword spam.

## Privacy tab

**Single purpose:** Records a tab, a window, the screen or the camera, and hands the finished video to the page the user is writing on.

| Permission | Why |
|---|---|
| `activeTab`, `scripting` | After the user clicks OPR's button on a page and presses "Put into", the finished recording is handed to that page's own text box or attachment field, as if it had been dropped there. Only the page on which the button was clicked can be reached. |
| `offscreen` | The recording runs in a hidden document, because a service worker can record neither screen nor sound, and the panel may be closed. |
| `sidePanel` | The whole interface is in the side panel, so that it stays beside the page and is not in the picture. |
| `storage` | Remembers the user's choices, such as countdown, size limit and place of the camera. |
| `unlimitedStorage` | Recordings are kept in the browser's private storage on the computer. Without this, long ones would be cut off or deleted. |
| `identity` (optional) | Only asked for when the user uploads to their own Google Drive for the first time. Not used in a version without that button. |
| `https://*/*`, `http://localhost/*` (optional) | Never asked for as a whole. A user who runs a share server of their own enters its address, and OPR then asks for this one address; the same for `www.googleapis.com` when Google Drive is used. |

**Remote code:** none. All code is in the package.
**Data usage:** the pages of the store say that data counts even if it never leaves the computer. So declare *website content* (the recorded picture and sound) and *authentication information* (the password of a share server of the user's own, kept on the computer). Nothing is sent to the makers of OPR, sold, or used for anything else, so all certifications can be given.
**Privacy policy:** `store/privacy.md`, once it is on the website.

## Test instructions for the reviewer

> No account is needed. After the installation a page with a practice box opens. Click OPR's button there, press Record, choose any tab, press Stop, then "Put into the practice page".

## Order of steps

1. Owner: open the developer account, pay the 5 dollars, switch on two-step sign-in.
2. Put the privacy text on the website (a push to gh-pages: needs the owner's yes).
3. `npm run package`, upload `dist/opr-2.0.0.zip` as a draft, fill in the texts above. The entry has an ID from then on; Google Drive needs it (`google-drive.md`).
4. Distribution first *private*, for named testers. Submit only with the owner's yes, with publishing deferred.
