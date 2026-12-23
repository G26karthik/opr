# Frame delivery at 60 fps (Windows)

Why pictures of a 60 per second source are lost or repeated in a recording, and what of that was the benchmark.
Measured 2026-12-23 on one laptop (Windows 11 26300, Ryzen with AMD 780M and RTX 4060, 144 Hz display), with
synthetic windows, camera and microphone only. Other builds ran on the machine at the same time.

## Result

1. The harness's GDI window was not a 60 per second source for Windows Graphics Capture (WGC). A second, bare WGC
   consumer saw 408 to 452 of 540 pictures. The same consumer saw 540 of 540 from a Direct3D flip-model window.
2. The classifier matched planted ground truth, but reported losses that were not there when a 60 per second
   source was recorded at 30 fps (fixed).
3. One cause in OPR: at 60 fps a camera picture that arrived just before the next screen picture was encoded on
   its own and took that picture's frame (fixed in `schedule.rs`).
4. Smaller losses remain, mostly with the software encoder.

## Checking the benchmark

- Ground truth: an H.264 MP4 of numbered pictures with planted defects (11 missing pictures, 1 stale repeat, 1
  backwards step, 1 damaged marker, 10 spacing errors), read by `markers()`, `read_log()` and `classify()`. All
  counts matched; median timestamp error 5.1 ms for a planted 5.0.
- A second reader (ffprobe packet times, whole gray frames, one block per marker cell) agreed with the classifier on
  the pictures found in real recordings (860 and 857, 914 and 911; the difference is pictures outside the paint log
  window).
- Bug: a picture passed over counted as `missed_cadence` only if its neighbours were *painted* within 1.5 output
  intervals. For 60 into 30 that is three paints, so paint jitter decided. It now uses the neighbours' *output*
  times; `test_classify` has the case. The `lost_unexplained` figures of the 30 fps motion rows in
  `results/compare.md` predate the fix and were not re-measured.
- Meaning, not a bug: `stale_repeats` leaves out a repeat when the newer picture had been up for less than an
  output interval. The second reader counted 218 equal neighbours where `stale_repeats` said 90.

## Source and capture alone

`cargo run --release -p opr-engine --example capture_probe -- --source gdi|d3d`: no engine, 9 s per setting.

| source and WGC setting | pictures seen of about 540 |
|---|---|
| GDI, layered alpha 1/255 or 255 (the harness window) | 408 to 443 |
| GDI, 2 or 8 buffers, dirty regions off or rendered, cursor on, polled, 10 ms hold | 413 to 441 |
| GDI, two consumers at once | 444 and 452 |
| GDI, not layered, one pixel on the display | no readable frame |
| Flip model: not layered, alpha 1/255 or 255; polled; dirty regions off; cursor on | all |
| Flip model, `MinUpdateInterval` unset | 450 |
| Flip model, `MinUpdateInterval` 13.3 ms (80 % of a frame) | 530 of 539 |
| Flip model or GDI, frame held 25 ms before release | about 345 (slower than the source) |
| Flip model at 120 per second | 1080 of 1080 |

The engine's WGC settings (4 buffers, interval a tenth of a frame, dirty regions reported) lose nothing from the
flip-model window. A dispatcher-queue frame pool was not tried. Why DWM skips GDI pictures is not known.

The presenter now paints full-picture motion (video30, video60, scroll-video) with `--flip`. Its earlier video
numbers, including those in BACKLOG section 6, mostly measured the GDI source.

## The camera and the frame slots

With the flip-model source, three runs without a camera lost 2, 2 and 6 of about 1,070 pictures and repeated none;
with the camera they lost about 60 to 80 and repeated 68 to 92. A trace showed why: the screen picture was a few ms
late, a camera-only frame was encoded, and two screen pictures then waited for one frame. Now a camera picture waits
while the screen is in motion (its last two changes within 1.5 frames) and goes with the screen picture; after two
frames without one it goes alone. One-off changes (typing) and a 30 per second video at 60 fps are unaffected. The
camera file has its own scheduler calls without a camera argument and is unaffected.

## Before and after

Engine `24b0ebd` (same engine code as the release candidate `b0f204c`) against the fix, both with the flip-model
harness. "Lost" is unexplained plus pressure; "repeats" are equal neighbouring frames by the second reader. 1080p,
AMD H.264 or Microsoft software H.264, synthetic 720p30 camera and speech; video60 runs 20 s. Median (all runs).
CPU is percent of one core without the harness's painter and camera threads.

| scene, output, encoder | lost before | lost after | repeats before | repeats after | CPU before / after |
|---|---|---|---|---|---|
| video60, 60, AMD | 18 (18, 139, 106, 4, 3) | 3 (3, 2, 2, 13, 4) | 15 | 1 | 25 / 23 |
| video60, 30, AMD | 3 (3, 3, 10) | 3 (3, 2, 9) | 0 | 0 | 21 / 20 |
| video60, 60, software | 108 (124, 104, 108) | 93 (72, 129, 93) | 18 | 2 | 199 / 183 |
| video60, 30, software | 26 (26, 36, 15) | 8 (12, 8, 7) | 1 | 0 | 150 / 156 |
| scroll-video, 60, AMD | 36 (9, 94, 36) | 6 (6, 11, 3) | 390 | 292 | 22 / 23 |
| code, 60, AMD | 3 (2, 3, 5) | 4 (2, 4, 4) | - | - | 19 / 18 |

(scroll-video plays 30 pictures a second for part of the run, which a 60 fps file repeats.)

With the original GDI harness (the release candidate's own `bins/rc/presenter.exe`) the fix changes nothing beyond noise:
video60 at 60 on AMD lost 166, 230, 209 before and 177, 209, 171 after.

v0.1.3 has no presenter example, so it cannot run this benchmark.

Binaries (SHA-256): rc presenter `b683c03cc788641b972f428932acc16d9f7d338b79db959ecc4a09ce3786ef6d`; `24b0ebd` with
the new harness `678a540614babacc19960b6c6e9588821950c327bb76fee6a4b2c0bf1541c629`; fix with the new harness
`1f3a25fe8e3411a7c7146aedd9464e2335205aef0bbf33c5eb63c3161b57458b`.

## What remains

- The loop keeps only the newest captured picture and sleeps until half a frame before the next slot. Pictures
  that WGC hands over in pairs cost one. A one-picture queue would keep both; not tried.
- A frame's time is the loop's clock, not `Direct3D11CaptureFrame.SystemRelativeTime`. Its effect on spacing was
  not measured separately.
- Software encoder at 60: about 90 of 1,080 lost, not attributed.
- The dropped counter only counts encodes longer than a whole interval.
- Not tried: GPU thread priority, AMD low latency at 60 fps, a real screen, game or video player.
