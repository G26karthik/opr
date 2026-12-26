# OPR in the browser

Records a tab, a window or the screen, with camera, microphone and tab sound, into an MP4 small enough to go straight into the page being written.
Chrome and Edge 130 or later. No account, no server of ours, no build step.

## Try it

`chrome://extensions` → Developer mode → Load unpacked → `extension/src`. The button opens the panel, and stops a running recording.

## How it is built

```text
panel.js, result.js     the side panel: choose, look, cut, send           background.js   button, badge; holds no state
recorder.js             hidden document: screen, microphone, camera; keeps the state and outlives the panel
worker.js               one recording: pictures and sound in, a file in private storage out, complete every second
editor.js               exact cuts and copies that fit a size
lib/mp4 encoder sound audio scheduler compose timeline fit remake library insert places upload drive
share/                  optional server for own links: one Cloudflare Worker over one bucket
```

Rules that came from faults seen in running code:

- Only the user or the end of the picture ends a recording. Microphone, camera, encoder and network may fail and come back.
- The encoder is warm before the countdown; it is watched, and software takes over when it goes silent.
- The frame is fixed after Chrome's "sharing this tab" bar has opened; a slightly smaller tab is placed pixel by pixel, never stretched.
- Every source is placed on one clock; holes in the sound become silence.
- Text is never scaled down to fit a size. What cannot stay readable is refused, with the length that would fit.

## Tests

```text
npm test                          rules and file format, in Node
npm run browser                   the cases that lose recordings elsewhere, in a real Chrome
node test/panel.mjs               the panel in Chrome's side panel, with pictures in test/out
node test/remake.mjs scroll 24    exact cuts and size targets, checked picture by picture
node test/bench.mjs               against the recorder settings of others: size, quality, sound, processor, memory
node test/voice.mjs, long.mjs, stress.mjs, probe-camera.mjs
```

They start a throwaway headless Chrome with synthetic pages, a synthetic camera and a synthetic voice; no device is opened. `ffmpeg` has to be on the path.
Results and limits: [docs/V2.md](../docs/V2.md).
