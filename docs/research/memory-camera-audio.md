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

## The separate camera file: cause and fix

The camera's own encoder had its own Direct3D device and wrote each picture with `UpdateSubresource` into the NV12
encoder texture. For that call the AMD driver keeps upload memory: about 90 MB after 4 s of 720p30, and how much of it
came back after Stop depended on the order in which the two devices closed (probe: an ignored test that was not
kept, synthetic pictures, private bytes, one run per row).

| Probe: 1080p screen encoder + 720p camera encoder | Camera adds, MB | Left after closing both, MB |
|---|---|---|
| Second device, `UpdateSubresource` (before), closed one after the other / at once | 132 | 34 / 137 |
| Second device, one staging texture + `CopyResource` | 37 | 33 / 55 |
| Shared device, `UpdateSubresource` | 95 | 119 |
| Shared device, staging texture (now) | 10-17 | 39-44 |
| Screen encoder alone | - | 33 |

Of the second device's cost, the device itself is 13-14 MB and the hardware encoder 25 MB (15 MB on the shared
device). A `Flush` after each `UpdateSubresource` did not bound it.

Fix: one staging texture for the camera's pictures, and one device per adapter (`Gpu::shared`) for the screen and the
camera file. The device goes (with `Trim`) when the last of the two lets go.

| Median of 3, private MB | b0f204c | new |
|---|---|---|
| Camera file + mixed sound, recording (peak) | 273.4 (278.5) | 147.3 (154.6) |
| After Stop | 134.8-142.9 (3 of 3; 31 and 137 in 2 more) | 30.4-34.6 (8 of 8, 1080p30 and 60) |
| The same at 1080p60, recording (peak) | 281.9 (287.1) | 156.8 (167.9) |
| CPU at 30 / 60 fps, % of one core | 37.5 / 50.6 | 35.2 / 48.8 |

Frames: at 30 fps one new run had one gap over 1.5 frames in the camera file (b0f204c had one run with two); the other
runs none. At 60 fps the screen file had 0-2 gaps in both. v0.1.3 has no camera file test devices and cannot run this.
The camera file's picture is checked by decoding it (`the_hardware_camera_encoder_keeps_the_picture_when_there_is_one`);
its bytes go through the same encoder, only the upload differs. Memory rule:
`the_hardware_camera_encoder_memory_stays_flat` (ignored; run alone).

## Camera and mixed sound in the default case

- Mixed sound adds about 12 MB: 9 MB AAC encoder and 2.8 MB of the test devices' sounds. Nothing of the app's to remove.
- The camera adds about 13 MB, of which 3.8 MB is the test devices' scene and one picture. A new bubble texture per
  picture (as the compositor does) did not grow memory in the probe. Nothing was found to remove; not fully split.

## Long-term reference slots: two kept

| Slots (screen only, private MB while recording, 3 runs) | 2 (now) | 1 | 0 |
|---|---|---|---|
| | 80.1-83.3 | 75.8-76.7 | 73.0-73.5 |

One slot saves about 5 MB and loses the whole benefit on the A/B scene of compression.md 10 (`ltr_end_to_end` from
b0f204c, AMD, 180 frames): without 5 699 660 bytes, two slots 4 219 539 (-26 %), one slot 5 699 663. The one slot
always holds the picture just left, so the earlier one is never found. Kept at two.

## Whole session with this change (`app_presenter.py`, camera and three tracks, medians of 3)

| | b0f204c | new |
|---|---|---|
| Peak private while recording, MB | 141.5 | 137.8 |
| Frames / largest gap, ms | 932 / 44 | 932 / 45 |
| Text PSNR, median, dB | 42.68 | 42.68 |
| Camera PSNR / VMAF | 33.04 / 78.2 | 33.05 / 78.1 |
| Camera pictures repeated / skipped | 0 / 3 (one run 34 / 36) | 1 / 3 |
| Microphone SNR, dB | 35.9 | 35.6 |
| CPU, % of one core | 50.7 | 47.8 |

Packaged builds without camera and sound (`mem_app.py`, 3 runs, median of the peaks): v0.1.3 127.0 MB, b0f204c 92.9,
new 88.8. Frames per 10 s recording were 297-302 in all, except one new first recording with 291.

## To get under 100 MB

The default case needs about 5-10 MB more. Options, none free: long-term references off (-9, larger files); an AAC
encoder that is not Media Foundation's (a new dependency); measuring what the camera adds beyond its buffers with a
heap profiler. With separate tracks, 2 x 9 MB of AAC encoders would have to go: encode those two tracks after Stop.

## How small a difference counts (2026-12-24)

One binary under six file names and folders, still window, no camera, 3 runs each, private MB while recording:
159.6, 160.3, 160.3, 164.1 (always the highest: 163.5-164.1), 159.0 and 161.7 (medians; the presenter harness, which
draws and samples in the same process). Runs of one name spread by up to 8 MB. So a difference below about 5 MB
between two builds is no evidence. Compare with a switch inside one binary, as the three encoder pictures were
(117.3 -> 112.8 MB at 1080p60, 300 -> 286 MB at 4K), or swap the file names and repeat.

Tried and dropped: one reused texture for the camera bubble, filled through a staging texture, instead of a new texture
for every picture (compose.rs `upload`). With the names swapped halfway (4 and 3 runs), 180.7 MB against 177.7 for the
present code, processor time 18.2 against 19.1 % of one core: nothing gained. The driver releases textures that are made
with their picture; it only keeps what `UpdateSubresource` sends.
