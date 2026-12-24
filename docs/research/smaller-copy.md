# Smaller copy for sharing (10, 25, 50 MB)

The result page offers the sizes a copy can be made for. The copy is a new file, `<name> (25 MB).mp4`; the
recording is only read. Windows only: macOS and Linux show no such row. v0.1.3 and b0f204c have no such option,
so there is no baseline to compare with.

## How it works

- Sizes are decimal (25 MB = 25,000,000 bytes). One is offered when it is below the recording's size and the video
  would keep at least 50 kbit/s.
- Pictures are decoded by Media Foundation in software (four decoder threads, on a thread of their own), scaled if
  needed, and encoded by the same H.264 encoder the recorder uses (hardware when it opens, else the Microsoft
  encoder) with a quantiser per frame. An encoder that fails half way is replaced by the Microsoft one and the pass
  starts again.
- Only the mixed sound track is kept. It is copied when it is at most an eighth of the target or already 96
  kbit/s, else encoded again at 96 kbit/s, the lowest rate the Windows AAC encoder takes. So with sound, 10 MB is
  out of reach above about 13 minutes.
- The quantiser integrates the difference between the bytes used lately and what the rest of the budget allows,
  spread like the original's bytes. A copy that still comes out too large is made again with less.
- When the mean quantiser is too high a quarter of the way in, the pass is given up for a smaller one. The first
  pass also asks what halving would lose (mean square difference of the luma from its 2x2 block means, one picture
  a second; under 10, that is 38 dB, the picture counts as smooth: the motion source has 46 dB, the text source
  19 dB).
  - Text and windows: above 40, half the width and height, then also at most 10 frames a second.
  - Video and games: above 36, 2/3 (720p), then above 40 half (540p), then a third (360p) at 10 frames a second.
  - The result page says what was done, and warns above quantiser 36.
- Cancel, quitting, a recording started meanwhile (the copy starts over afterwards), a recording that was moved or
  deleted and a full disk leave no partial file. Too little free space is said before the work starts.

## Why these ladders

Text: measured earlier (AMD 780M, quantiser 32, the first 900 frames), a scrolling screen at 720p or at 10 frames a
second came out larger than at 1080p with all frames, because a scroll then moves further, or by a fraction of a
pixel, than motion search follows. Half size does not.

VMAF at 1080p30 (the copy scaled back up, bicubic, ffmpeg's libvmaf, so lost
detail counts), 60 s sources, budgets per second like 10, 25 and
50 MB for 5 minutes (2, 5 and 10 MB); "-" did not fit:

| source | budget | 1080p | 720p | 540p | 540p, 15 fps | 360p, 10 fps |
|---|---:|---:|---:|---:|---:|---:|
| motion | 10 MB | 76 (QP 43) | 89 (QP 28) | 87 (QP 25) | 45 | |
| | 5 MB | - | 57 (QP 45) | 77 (QP 35) | 42 | |
| | 2 MB | - | - | - | - | 58 (QP 35) |
| text | 5 MB | 68 (QP 39) | 21 (QP 43) | 48 (QP 20) | 43 | |
| | 3 MB | 36 (QP 46) | | 42 (QP 29) | | |

For the 2 MB motion budget also: 540p at 10 fps 35 (QP 48), 432p at 10 fps 58, 270p at 10 fps 54, 270p at 30 fps
30, 360p at 15 fps 24. The limit of 40 for text was not tuned again; 42 to 44 might keep 1080p a little longer.

## Before and after

One laptop (AMD 780M, Windows 11), other work running (load 80 to 100 %), `shrink` example, release without LTO.
Old is cbafb06. Peak is the working set, without GPU memory.

Memory and time, 60 s sources at 5 MB, old and new alternating, three runs each: median (range).

| source | peak old | peak new | time old | time new |
|---|---:|---:|---:|---:|
| motion | 303 MB (302-313) | 201 MB (201-211) | 16 s (15-33) | 21 s (21-21) |
| text | 308 MB (306-309) | 202 MB (202-202) | 14.5 s (14-15) | 14.3 s (14-14) |

Motion takes longer because 720p is tried before 540p. Quality, the 5-minute motion source (82.7 MB), one run each:

| target | old | new | VMAF | SSIM | PSNR-Y dB | peak MB |
|---:|---|---|---:|---:|---:|---:|
| 10 MB | 540p, 10 fps, QP 49 | 360p, 10 fps, QP 35 | 10 -> 21 | .923 -> .948 | 26.7 -> 29.0 | 306 -> 201 |
| 25 MB | 540p, QP 35 | 540p, QP 35 | 77 -> 77 | .992 -> .991 | 42.8 -> 42.8 | 307 -> 202 |
| 50 MB | 540p, QP 25 | 720p, QP 28 | 87 -> 89 | .997 -> .996 | 46.3 -> 46.6 | 294 -> 188 |

The 10 MB copy is better but still poor (10 frames a second score low on motion). 1080p does not fit the 50 MB copy
of this source readably (QP 43 in the table above), so it was not the better choice. The text source comes out as
before at every budget tried.

Where the memory is (probe at 1080p, working set): the hardware encoder with its Direct3D device about 90 MB, the
software decoder about 200 MB with its default threads (16 here), 87 MB with 4 (150 frames a second decoded), 79 MB
with 2 (100 frames a second), 51 MB with 1. MF_LOW_LATENCY gives 51 MB at half the speed. DXVA decoding on the same
device took no less (about 190 MB more than the encoder alone).

## Limits and open points

- About 190 to 210 MB while a copy is made (the earlier 475 MB was not seen again on this machine: the old code
  measured 294 to 313 MB). Next to try: two decoder threads (about 20 MB less, slower).
- The smooth test has two synthetic sources behind it. Real screens with video, webcams or games, and a slide deck
  with little text, are not measured. It only matters when 1080p would need a quantiser above 36.
- The AMD encoder stopped answering a few times when other work used the GPU (before the fallback was written). The
  fallback is tested with an encoder that fails on purpose, not with a real driver hang.
- Not measured: NVIDIA, Intel, AV1 and Opus recordings (not offered), 4K and 60 fps sources, and recordings made by
  the app itself rather than the offline harness.
- A copy of a copy is possible from the copy's result page and loses quality twice.
