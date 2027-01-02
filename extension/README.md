# OPR in the browser

Records a tab, a window or the screen, with camera, microphone and tab sound, into an MP4 small enough to go straight into the page being written.
Chrome and Edge 130 or later. No account, no server of ours, no build step.

## Try it

`chrome://extensions` → Developer mode → Load unpacked → `extension/src`. The button opens the panel, and stops a running recording.

The first start opens a page to practise on. [TRY.md](TRY.md) lists what only a person with a camera and accounts can try.

## How it is built

```text
panel.js, result.js     the side panel: choose, look, cut, send           background.js   button, badge; holds no state
recorder.js             hidden document: screen, microphone, camera; keeps the state and outlives the panel
worker.js               one recording: pictures and sound in, a file in private storage out, complete every second
editor.js               exact cuts and copies that fit a size
lib/spans               what is left when parts are cut out, and where the pauses are
lib/onpage              runs in the recorded page: rings at clicks, drawn lines, hidden parts
welcome.html            opened once: three steps and a box to practise on
lib/seal                how the recorder sees in a picture that hidden parts are still covered
lib/mp4 encoder sound audio scheduler compose timeline fit remake spans library insert places upload hear
share/                  optional server for own links: one Cloudflare Worker over one bucket
store/                  store entry: texts, pictures and the package (`npm run pictures`, `npm run package`)
                        the privacy page is part of the website: ../site/pages/extension-privacy.html
```

Rules that came from faults seen in running code:

- Only the user or the end of the picture ends a recording. Microphone, camera, encoder and network may fail and come back.
- The encoder is warm before the countdown; it is watched, and software takes over when it goes silent.
- The frame is fixed after Chrome's "sharing this tab" bar has opened; a slightly smaller tab is placed pixel by pixel, never stretched.
- Whatever reads pictures gives the others a turn after each one. An order of the user counts from the press.
- A recording with a camera begins with its first picture.
- What is cut out, at the ends or in the middle, is not in the file that is sent, picture or sound.
- A pause is cut only where nothing is heard and no picture changes outside the camera's bubble, and the user sees it before sending.
- Draw, hide and rings work only on the page on which OPR's button was clicked; nothing of it is stored or sent.
- What is hidden is painted over in one grey, not blurred. In doubt more is covered: what the page puts where a hidden part was, beside it in its likeness, or elsewhere with the same words.
- While something is hidden the page carries a seal (`lib/seal.js`), and the recorder takes only pictures of the tab that have it. Reloaded, another tab, script gone: the picture stands still and the panel says so. The user decides, never a message that may come late.
- Every source is placed on one clock; holes in the sound become silence. What comes late, because the computer was held up, is put where it was taken.
- The shared track is never copied: a second capture of the same tab can then stay without pictures.
- A recording has one destination, settled at the press and checked again when it is handed over. In doubt the user clicks it.
- A page has taken a file only when it stopped the drop *and* looked at the file.
- Text is never scaled down to fit a size. What cannot stay readable is refused, with the length that would fit.

## Tests

```text
python tools/check.py             from the root, before every push: syntax, rights, unit tests, package, two recordings and every page and panel case in a browser
python tools/check.py --full      every case in a browser, on the package as users get it
npm test                          rules and file format, in Node
npm run browser                   the cases that lose recordings elsewhere, in a real Chrome
node test/panel.mjs               the panel in Chrome's side panel, with pictures in test/out
node test/remake.mjs scroll 24    exact cuts and size targets, checked picture by picture
node test/edits.mjs               start over, parts cut out of the middle, pauses
node test/onpage.mjs              rings and lines; hidden parts through everything that pages do to them, in every picture of the recording
node test/bench.mjs               against the recorder settings of others: size, quality, sound, processor, memory
node test/insert.mjs              every way in which a page may take a file
node test/apps.mjs gitlab         a real product in Docker; meant for hosted machines
node test/again.mjs, stress.mjs, long.mjs, voice.mjs
node test/codec.mjs '{...}'       encoder settings against each other, without a recording
```

`WEAK=1` stands for a hosted Mac: no graphics card, and a hardware encoder that never answers. Try it before a push that touches the recorder (two processor threads: `start /affinity 3`, `taskset -c 0,1`).
`SLOW=1` lowers what is asked of the speed, `EXT=<folder>` tests an unpacked package.
They start a throwaway headless Chrome with synthetic pages, a synthetic camera and a synthetic voice; no device is opened. `ffmpeg` has to be on the path.
Results and limits: [docs/V2.md](../docs/V2.md).
