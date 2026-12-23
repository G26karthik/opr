# Memory while recording with camera and sound (2026-12-24)

Target: under 100 MB private. **Not reached.** Camera, microphone and system sound (the default, one mixed track) peak
at about 110 MB private with the synthetic devices inside the app, about 105 MB without their 5.2 MB. With the two
separate tracks it is about 129 (124) MB.

Setup: AMD Radeon 780M (shared memory), Windows 11, H.264 1080p30, release build with `test-devices` (synthetic
1920x1080 window, 1280x720 camera, microphone, system sound). Private bytes of the process, 3 runs, medians. Other
builds ran on the machine, so CPU figures are rough. A real camera (Media Foundation reader, MJPEG decoder) and real
audio devices were not opened and may cost more.

## Where it goes

Median private bytes while recording, b0f204c, one feature added at a time (single runs for camera only and for one
audio track; the screen alone varies by about 4 MB).

| Recording | MB | Added |
|---|---|---|
| Screen only | 85-88 | |
| + camera (bubble) | 97-99 | about 13 |
| + microphone and system sound, mixed | 96-98 | about 12 |
| + camera and mixed sound (default) | 113.5 | about 26-29 |
| + the two separate tracks | 132.6 | 19 more |
| + separate camera file | 273 | 140 more |

- **AAC encoder (Windows Media Foundation):** 9 MB each, measured alone (1.5 -> 10.8 -> 20.1 -> 29.5 MB for 1, 2, 3
  encoders). It is allocated when the output type is set and again at the first frame, whatever the channel count or
  sample rate. One for the mix, three with separate tracks.
- **Rust heap:** 13 MB at most (counting allocator, temporary build). 6.6 MB of it is the test devices (camera scene
  2.4, sounds 2.8, one camera picture 1.4). The rest, 6.4 MB, is the bubble's sprites, masks and smaller buffers.
- **Test devices:** the 5.2 MB of scene and sounds is what to subtract; camera pictures stay, as a real camera has a
  pool of them too.
- **The rest is native:** almost all private bytes are visible as committed private regions (about 120 of 128 MB,
  `VirtualQueryEx`), mostly Direct3D driver, capture and encoder allocations. The GPU counter reads 90-94 MB shared
  and 8 MB dedicated for every variant. Known sizes inside it: capture pool 4 x 8.3 MB, encoder pictures 4 x 3.1 MB,
  long-term references (below). The driver's share was not split further (no profiler).
- MP4 writer and audio buffers: no allocation over 64 KB seen apart from those above. Window and bubble bitmaps were
  not measured on their own. A hidden camera costs the same as a shown one, so drawing the bubble is not the cost.

## Change: three encoder pictures instead of four (AMD H.264)

Other vendors and AV1 keep four: an encoder that wants a fourth picture before its first packet would stall for 10 s,
and only AMD H.264 was measured. The separate camera file's hardware encoder gets the same saving.

| Median private MB (rec) | b0f204c | new |
|---|---|---|
| Screen only | 87.9 | 84.5 |
| Camera + mixed sound | 113.5 (peak 115.2) | 110.2 (peak 112.1) |
| Camera + three tracks | 132.6 | 128.6 |
| With the separate camera file | 273.4 | 270.3 |

At 1080p30 every run had 452-453 frames and no gap over 1.5 frames. At 1080p60 (same exe, 4 against 3 by an override)
117.3 -> 112.8 MB; gaps 0, 0, 2 against 1, 1, 0. At 4K60 300 -> 286 MB; **both lose about 8 of 60 frames a second**
here (52.5, 53.0, 50.5 fps with four; 52.0, 50.9, 52.7 with three).

Whole presenter session (`app_presenter.py`, camera and three tracks), medians of 3:

| | b0f204c | new |
|---|---|---|
| Peak private while recording, MB | 141.8 | 138.0 |
| Frames / largest gap, ms | 931 / 42 | 932 / 40 |
| Text PSNR, median, dB | 42.68 | 42.68 |
| Camera PSNR / VMAF | 33.01 / 77.9 | 33.02 / 78.1 |
| Camera pictures repeated / skipped | 1 / 4 | 1 / 2 |
| Microphone SNR, dB | 35.7 | 35.7 |
| CPU, % of one core | 47 | 48 |

Outliers, kept in the medians: the first b0f204c run lost frames (872, 61 camera pictures skipped, VMAF 45, ffmpeg
complained of equal timestamps) with the machine busy; one new run had a worst text frame of 38.2 dB against 40.6 in
the other five.

Without camera and sound, packaged builds (`mem_app.py`, 4 runs, median of the peaks, all 301 frames): v0.1.3
127.3 MB, b0f204c 92.1, new 87.5. v0.1.3 has no test devices, so it cannot run the camera sessions.

## Tried or found, not changed

- Capture pool 3 buffers instead of 4: no change (110.8 against 111.5). `Trim` while recording: no change.
- Segment heap (manifest): about 2 MB less for the screen alone, nothing with camera and sound, higher peaks
  (up to 152 MB). Dropped.
- Long-term references off: 110.8 -> 102 MB. They save up to 26 % of the bytes when the screen returns to an earlier
  picture (compression.md 10) and cost 8 % on typing. Owner's choice; kept.
- After a recording with the separate camera file, 122-143 MB stayed private in 8 of 10 runs (32 in the other two), in
  b0f204c too. Flushing the context before `Trim` did not help. Not explained.

## To get under 100 MB

The default case needs about 5-10 MB more. Options, none free: long-term references off (-9, larger files); an AAC
encoder that is not Media Foundation's (a new dependency); measuring what the camera adds beyond its buffers with a
heap profiler. With separate tracks, 2 x 9 MB of AAC encoders would have to go: encode those two tracks after Stop.
