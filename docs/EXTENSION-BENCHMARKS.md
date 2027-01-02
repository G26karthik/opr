# Measurements of the browser extension

December 2026, Chrome 159, one Windows laptop with AMD graphics. Sharp text in small files is where OPR leads. Where others are better, it says so too.

## In short

- **Typing, 1080p: 95 kbit/s.** The two installed recorders that could be measured needed 186 (at 720p) and 5069 (at 1080p) for the same page.
- **Scrolling text, 1080p: 338 kbit/s,** against 1048 (720p) and 2752.
- **Typed and scrolling text stays closest to the original:** 0.991 to 0.996 of 1, against 0.78 to 0.94.
- **Full-screen motion is not a strength.** Cap's settings and Awesome Screenshot (at 720p) make smaller files there.
- Ten seconds of work on a page are about 250 KB. A talk with camera and voice reaches 10 MB after about 4:40.

## Installed products

From the store, in throwaway profiles: 25 s of typing, of scrolling and of full-screen motion; one run each; no camera, no microphone; settings as after installation, except that camera and microphone were switched off and files were kept on the computer. Five of seven cannot record without
an account, so nothing could be measured there and none was made: Loom, Cap, Google Vids, Screencastify, Vidyard.

| | OPR | Screenity 4.8 | Awesome Screenshot 4.4 |
|---|---|---|---|
| Picture | 1080p | 1080p | 720p unless changed |
| Size, kbit/s: typing, scrolling, motion | **95, 338**, 2820 | 5069, 2752, 5084 | 186, 1048, **2450** |
| Text, 1 is the original | **0.991, 0.996**, 0.973 | 0.94, 0.94, **0.98** | 0.78, 0.78, 0.94 |
| Sound late by, ms | **2 to 6** | 18 to 44 | 72 to 107 |
| Processor above the page, % of a core | 25, 29, 52 | 65, 51, 91 | 27, 28, **41** |
| Browser killed while recording | offered at the next start | file is there, not offered | not in its list |
| Warnings at installation | none | reads all sites, manages downloads | reads all sites, captures the screen |
| Package | 0.13 MB | 9.3 MB | 9.8 MB |

Screenity recorded at twice the scale in this headless browser and saved 1080p; on a real screen its numbers may differ. Both record their own control bar into the picture.

## The recorder settings of others

In Chrome's own recorder, same tab and session, 30 s. Cap's and Screenity's settings are those in their public source.

| kbit/s, text or dB | OPR | Chrome's default MP4 | Cap's | Screenity's |
|---|---|---|---|---|
| Typing | **129**, 0.991 | 340, 0.990 | 418, 0.992 | 620, 0.993 |
| App work | **185**, 0.991 | 510, 0.991 | 531, 0.992 | 605, 0.993 |
| Scrolling | **370**, 0.995 | 591, 0.995 | 846, 0.996 | 789, 0.996 |
| Page with a noisy camera | **827**, 0.990 | 2270, 0.991 | 1938, 0.991 | 5822, 0.992 |
| Full-screen motion | 2765, 44.8 dB | 2591, 44.1 dB | **2102**, 44.0 dB | 12105, 49.6 dB |

## What others do better

In general: an instant link with comments and views (Loom, Cap); drawing, blur and cursor effects (Screenity); a camera bubble on the page itself (Screenity, Loom);
less processor and smaller motion files at 720p (Awesome Screenshot).

## Full-screen motion

It was 3170 kbit/s against 2087 with Cap's settings. Tried on pictures without a browser in between (`test/codec.mjs`):

| Idea | Result |
|---|---|
| Coarser in-between pictures, temporal layers | no gain, or much larger files, with this encoder |
| Chrome's software encoder | larger at the same quality in every scene, when it gets the colours a capture has |
| HEVC in hardware | half the size at the same quality, but many viewers cannot play it. Not the default; a choice for later |
| Spend less where nobody can see it | **taken:** motion that never rests for ten seconds is coded three steps coarser |

Now 2765 at 0.7 dB more than the others, with 41 % of a core where Cap's settings take 156. At equal quality OPR and Chrome's hardware setting are equal; Cap's VP9 stays smaller.

## How it was measured

- **Same picture for all.** A test page draws the same scene each time (typing in an editor, scrolling text, a film-like animation, a page with a noisy camera). All products record that tab.
- **Size** is the file's size divided by its length. **Text** is the similarity (SSIM) of 40 pictures of the file with the same pictures of the original at 1080p, 1 is identical; so 720p files lose points, as a
  viewer at full size would see. **dB** is PSNR. **Sound** is the distance between a flash and its tone. **Processor** is that of all browser processes, less that of the page alone, in per cent of one core.
- The lower left corner, in which the two installed products record their own control bar, is left out of their comparison: with it, they would lose more.
- **Limits.** One computer, a browser without a window, synthetic scenes, one run for the installed products. Screenity recorded at twice the scale there; its numbers may be better on a real screen.
  Awesome Screenshot recorded 720p, with fewer than half the pixels. Products change; versions are in the tables.
- **Repeat it:** `node extension/test/bench.mjs` for OPR and the settings of others, `node extension/test/codec.mjs` for encoder settings. The installed products were driven by hand-made scripts that are not in the repository.
