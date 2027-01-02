# Store entries: Chrome Web Store and Microsoft Edge Add-ons

Everything to paste. One package serves both stores: `dist/opr-2.0.0.zip`, made by `npm run package`. **Nothing is submitted, and nothing is without the owner's yes.**
What the stores ask for was read on 27 December 2026 on [developer.chrome.com](https://developer.chrome.com/docs/webstore/publish) and [learn.microsoft.com](https://learn.microsoft.com/en-us/microsoft-edge/extensions/publish/publish-extension).

## For both stores

**Name** and **short description** come from the manifest: "OPR: screen recorder" and "Record a tab, a window, the screen or yourself, make it fit, and put the MP4 directly into the page you are writing on. No account."
**Language:** English. **Website:** `https://github.com/G26karthik/opr`. **Support:** `https://github.com/G26karthik/opr/issues`.
**Privacy policy:** `https://g26karthik.github.io/opr/extension/privacy/` (text: `site/pages/extension-privacy.html`, see *Privacy page*).

**Description:**

> Record something. Make it fit. Put it directly where you need it.
>
> You are filing a bug, answering a mail or explaining something in a chat, and showing it would be quicker than typing. Click OPR, record, and hand the video to the page you are writing on. It arrives like a file you attached yourself.
>
> RECORD SOMETHING
> A browser tab, a window, the whole screen, or only yourself. Add your camera as a circle, a square or wide, and place, size and frame it as you like, also while recording. Microphone, sound of the tab, pause, mute, start over and shortcuts. In a recorded tab, your clicks show as rings, you can draw on the page, and you can cover parts of it, before or while you record. Covers stay when the page redraws those parts; if the page is loaded anew, the picture waits for you. Watch a video before you send it: OPR cannot know if a page shows the same thing elsewhere in another form.
>
> MAKE IT FIT
> Many places refuse files over 10 MB. OPR shows how large the recording is while you make it. Cut the ends or any part in the middle, or let OPR cut out the pauses in which nothing happens, and OPR makes a copy that fits, starting while you still look at the recording. If text would no longer be readable, it tells you, and offers a shorter cut or several parts.
>
> PUT IT DIRECTLY WHERE YOU NEED IT
> One press puts the video into the text box you are writing in. If several could be meant, OPR asks you to click the right one. If a page does not take the video this way, click its own attach button and OPR supplies the file. Or save the MP4.
>
> PRIVATE
> Recordings stay on your computer until you give them to a website. No account, no advertising, no statistics sent to us. OPR reads a page only after you clicked its button there. The source is open.
>
> GOOD TO KNOW
> The browser does not let extensions work on its own pages or in its store. Some websites convert or refuse videos. If the browser closes during a recording, OPR keeps what was already written and shows it the next time. Links instead of files are possible for people who run a share server of their own; this is off unless you connect one.

Do not add lists of site names or names of other recorders: Chrome's store counts that as keyword spam. Measurements are in [docs/EXTENSION-BENCHMARKS.md](../../docs/EXTENSION-BENCHMARKS.md), with their conditions; the entry makes no comparison.

**Single purpose:** Records a tab, a window, the screen or the camera, and hands the finished video to the page on which the user is writing.

| Permission | Why |
|---|---|
| `activeTab` | The recording is handed only to a page on which the user clicked OPR's button. It also shows a small picture and the name of that page in the panel. No access to any other site is asked for, now or later. |
| `scripting` | Puts the finished video into that page's text box or attachment field when the user presses "Put into", as if the file had been dropped there. On the same page, at the user's word, it also draws lines, covers clicked parts, keeps them covered when the page changes, and shows a ring at each click, so that these are in the recording. |
| `offscreen` | A service worker cannot record. The recording runs in a hidden document, so that it goes on when the panel is closed. |
| `sidePanel` | The whole interface is in the side panel, beside the page and outside a recording of the tab. |
| `storage` | Keeps the user's choices: countdown, size, devices, place of the camera, and a share server if the user connects one. |
| `unlimitedStorage` | Recordings are kept in the browser's private storage on the computer. Without this, long ones could fail or be removed by the browser. |

**Host permissions:** none, neither required nor optional. **Remote code:** no. All code is in the package.

**Data usage.** Both stores want data declared that never leaves the computer. Tick:

| Tick | Because |
|---|---|
| Website content | The recorded picture and sound, and the title of the page beside the panel. |
| Web history | The names or addresses of sites a recording was given to are kept with that recording. It is not a list of visited pages. |
| Authentication information | The password of a share server of the user's own, if one is connected. |

Leave the others empty; what people show or say in a recording counts as website content here. All three certifications can be given: nothing is sold, nothing is used for another purpose, nothing decides about credit.

**Instructions for the reviewer** (Chrome: *Test instructions*; Edge: *Notes for certification*):

> No account or password is needed. No website has to be signed in to.
> 1. After the installation a welcome page with a practice box opens. Click OPR's button in the toolbar there. The side panel opens.
> 2. Press Record. In the browser's window choose the tab "Welcome to OPR" (or any other) and confirm. Wait for the countdown; the badge says REC.
> 3. Press Stop, at the top of the panel. Drag an end of the bar below the video to cut it.
> 4. Press "Put into the practice page". The video appears in the box. Nothing is uploaded.
> 5. To see it on a website, open any page with a text box that takes files, click into the box, click OPR's button and press "Put into". If two text boxes could be meant, OPR outlines them and asks for a click.
> 6. "Hide parts of this page", below Record, shows what the `scripting` permission is for besides handing over: click something on the page, press Esc, and record that tab.
> Camera and microphone are off until switched on in the panel; the browser then asks once, on a page of OPR's own.
> "Links from your own server" in the settings is for people who run a server of their own. Without one the extension makes no network requests.

## Only Chrome

| Field | Value |
|---|---|
| Category | Workflow and planning |
| Screenshots, 1280 x 800 | `store/pictures/1` to `5` |
| Small tile, 440 x 280 | `tile-440x280.png` |
| Marquee, 1400 x 560 (optional) | `tile-1400x560.png` |
| Icon | in the package |
| Distribution | first *Private* for named testers, then *Public*; free; all regions |
| Mature content | no |

## Only Edge

| Field | Value |
|---|---|
| Category | Productivity |
| Logo, 300 x 300 | `logo-300.png` |
| Tiles and screenshots | the same files as for Chrome |
| Visibility | first *Hidden* (only by link), then *Public* |
| Search terms (7 at most, 21 words) | screen recorder; record tab; record screen; bug report video; camera recording; attach video; mp4 |

## Privacy page

One source: `site/pages/extension-privacy.html`. Every build of the website has it (`python site/build.py` to look, `sh site/publish.sh` to publish). On 2 January 2027 the address
served the wording of 27 December. The wording of 2 January (drawing and covering) waits for the owner's yes: publishing the website from a tree that has it is publishing it.

## Checklist

1. **Try it** with real devices: [TRY.md](../TRY.md).
2. **Chrome account** (owner): [chrome.google.com/webstore/devconsole](https://chrome.google.com/webstore/devconsole). Two-step sign-in on, one-time fee of 5 dollars, publisher name, a confirmed contact address, trader or non-trader. The contact address is public, and so is what a trader enters: use an address made for this. The account's address cannot be changed later.
3. **Edge account** (owner): [partner.microsoft.com](https://partner.microsoft.com/dashboard/microsoftedge) with a Microsoft or GitHub sign-in. Free. Type *Individual*; country and type cannot be changed later.
4. Privacy page in the wording of 2 January approved by the owner, online and readable without a sign-in.
5. The package of the last green run of *Extension* on GitHub (artifact `package`: the zip and `BUILD.json` with its commit and sha256). `python tools/check.py --only extension-package`
   builds the same bytes from that commit, and `python tools/check.py --release ext-v2.0.0` says whether the versions agree.
6. Upload to both as a draft, paste the texts above, add the pictures.
7. **Owner's yes for submitting.** In Chrome, switch off publishing by itself after the review.
8. Install it from the store as a named tester, once on Chrome and once on Edge.
9. **Owner's yes for publishing.**

Google Drive is not in 2.0. It waits for 2.1 on the branch `v2.1-google-drive`, with the steps that need the owner.
