# Smaller copy for sharing (10, 25, 50 MB)

The result page offers the sizes a copy can be made for. The copy is a new file, `<name> (25 MB).mp4`; the
recording is only read. Windows only: macOS and Linux show no such row. v0.1.3 and b0f204c have no such option,
so there is no baseline to compare with.

## How it works

- Sizes are decimal (25 MB = 25,000,000 bytes). One is offered when it is below the recording's size and the video
  would keep at least 50 kbit/s.
- Pictures are decoded by Media Foundation (in software), scaled if needed, and encoded by the same H.264 encoder
  the recorder uses (hardware when it works, else the Microsoft encoder) with a quantiser per frame.
- Only the mixed sound track is kept. It is copied when it is at most an eighth of the target or already 96
  kbit/s, else encoded again at 96 kbit/s, the lowest rate the Windows AAC encoder takes. So with sound, 10 MB is
  out of reach above about 13 minutes.
- The quantiser integrates the difference between the bytes used lately and what the rest of the budget allows,
  spread like the original's bytes. A copy that still comes out too large is made again with less.
- When the mean quantiser is above 40 a quarter of the way in, the pass is given up: first half the width and
  height, then also at most 10 frames a second. The result page says what was done, and warns above quantiser 36.

## Frame rate is lowered last, not first

The plan was to lower the frame rate before the size. Measured (AMD 780M, quantiser 32, the first 900 frames):

| frames, size | presenter (scrolling text) | heavy motion |
|---|---:|---:|
| all, 1080p | 2.8 MB | 6.5 MB |
| 15 fps, 1080p | 16.6 MB | 4.3 MB |
| 10 fps, 1080p | 11.6 MB | 3.1 MB |
| all, 720p | 7.4 MB | 3.5 MB |
| all, 540p | 0.8 MB | 2.5 MB |

With fewer frames a scroll moves further from one frame to the next than the encoder evidently searches, and
almost every scrolled frame cost as much as a new picture. 720p (a factor of 2/3) was worse than 1080p for the same
screen; half size was not. Hence half size first, and fewer frames only when that is not enough.

## Measurements

`crates/bench/scripts/shrink.py` on one laptop (AMD 780M, Windows 11), sources at 1080p30 from the real scheduler
and hardware encoder (offline harness) with text-to-speech sound at 128 kbit/s. SSIM and PSNR compare what is on
screen at 30 frames a second with the original scaled to the copy's size (presenter: left of the camera), so they
do not count the detail lost by halving. Peak is the working set of the process doing the work, without GPU memory.

| source | target | copy | picture | frames | mean QP | SSIM | PSNR dB | sound | time | peak |
|---|---:|---:|---|---:|---:|---:|---:|---|---:|---:|
| presenter, 5 min, 45.7 MB | 10 | 9.65 | 540p | 9000 | 36 | 0.9525 | 29.7 | 96k | 68 s | 474 MB |
| | 25 | 23.92 | 1080p | 9000 | 38 | 0.9744 | 28.3 | 96k | 72 s | 476 MB |
| heavy motion, 5 min, 82.7 MB | 10 | 9.94 | 540p, 10 fps | 3000 | 49 | 0.9241 | 24.6 | 96k | 134 s | 473 MB |
| | 25 | 23.85 | 540p | 9000 | 35 | 0.9831 | 42.5 | 96k | 75 s | 473 MB |
| | 50 | 47.62 | 540p | 9000 | 25 | 0.9915 | 47.7 | copied | 67 s | 459 MB |
| mostly still, 20 min, 31.6 MB | 25 | 24.71 | 1080p | 6612 | 30 | 0.9951 | 45.2 | 96k | 71 s | 472 MB |

10 MB is not offered for the 20-minute recording (the sound alone is over 14 MB); 50 MB is not offered where the
recording is smaller. Sound of every copy: no delay against the original (0 samples), same length; where encoded
again, 37 dB SNR against the original's decoded sound. Text of the mostly still copy at 25 MB is crisp by eye. The
presenter source's "text" is random glyphs, so only the numbers say something about it.

## Limits and open points

- About 475 MB while a copy is made. It stops while something is recorded and starts over afterwards, so it
  adds nothing to recording memory.
- The motion copy at 10 MB (quantiser 49) is poor. It is offered; the page warns.
- Heavy motion at 50 MB came out at 540p with room to spare at quantiser 25: the 1080p pass was given up at the
  threshold of 40. A finer rule (or a short trial pass per size) could keep 1080p there.
- The AMD encoder stopped answering a few times when other work used the GPU (once in the recorder's own encoder
  code, while the test made its source), and releasing such an encoder then blocked for ever. A copy now leaves a
  stalled encoder alone, so it fails with its error and removes its file. This has not been provoked again to
  confirm it. The recorder releases its encoder the same way as before: open.
- Not measured: NVIDIA, Intel, the software encoder, AV1 and Opus recordings (not offered), 4K and 60 fps sources,
  and recordings made by the app itself rather than the offline harness.
- A copy of a copy is possible from the copy's result page and loses quality twice.
