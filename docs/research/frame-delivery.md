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

## Pairs and capture times (2026-12-24)

Two changes were tried on top of the fix above, separately measurable:

- **Pairs (kept).** The capture now keeps the older of two waiting pictures when their capture times are three
  quarters of a frame or more apart, and takes the newer at the next tick. At most one picture waits.
- **Capture-time timestamps (not kept).** A frame with a new screen picture was stamped with
  `Direct3D11CaptureFrame.SystemRelativeTime` (QPC time in 100 ns units; it matched `platform::now()`, 1 to 60 ms
  before it) instead of the loop's clock, falling back when not after the previous frame or more than 100 ms away.
  The code is in commit `cf8a59f`.

Same harness, medians. `rc` is `b0f204c`'s engine, `v1` the fix above, `pairs` v1 plus the first change (what is
committed), `stamps` pairs plus the second. Runs interleaved, 4 each (2 where marked *). **The machine was at 70 to
100 % load from other builds in nearly every run**, so small differences are scatter. "lost" is unexplained plus
pressure; "repeats" are equal neighbours by the second reader; judder counts spacings more than half an output frame
from the source's; "motion" counts neighbours whose distance in the file is more than 8 ms from their distance when
painted (`motion_errors` in `workload.py`). Each cell is rc / v1 / pairs / stamps.

| scene, out, encoder | lost | repeats | judder | motion | pts error median ms | CPU % of a core |
|---|---|---|---|---|---|---|
| video60, 60, AMD | 56 / 3 / 1 / 3 | 76 / 4 / 6 / 1 | 74 / 9 / 17 / 53 | 88 / 10 / 31 / 30 | 19 / 18 / 17 / 9 | 25 / 26 / 26 / 25 |
| video60, 30, AMD | 6 / 3 / 4 / 10 | 1 / 0 / 0 / 0 | 2 / 1 / 1 / 18 | 118 / 89 / 156 / 12 | 25 / 22 / 24 / 9 | 22 / 21 / 23 / 22 |
| video60, 60, software | 139 / 167 / 129 / 122 | 10 / 2 / 2 / 1 | 93 / 113 / 90 / 145 | 104 / 89 / 105 / 104 | 36 / 37 / 42 / 25 | 223 / 187 / 184 / 186 |
| video60, 30, software | 12 / 15 / 18 / 39 | 0 / 0 / 0 / 0 | 5 / 3 / 7 / 29 | 79 / 73 / 75 / 44 | 42 / 44 / 42 / 9 | 156 / 152 / 157 / 154 |
| scroll-video, 60, AMD | 31 / 3 / 1 / 2 | 321 / 266 / 292 / 288 | 44 / 31 / 35 / 73 | 49 / 35 / 41 / 69 | 19 / 16 / 19 / 10 | 22 / 22 / 22 / 23 |
| scroll-video, 30, AMD * | 14 / 2 / 1 / 7 | 13 / 1 / 0 / 2 | 12 / 1 / 2 / 21 | 98 / 98 / 34 / 15 | 22 / 23 / 21 / 10 | 19 / 19 / 18 / 19 |
| video30, 60, AMD * | 1 / 1 / 1 / 1 | 476 / 462 / 437 / 465 | 9 / 13 / 34 / 61 | 12 / 14 / 37 / 67 | 14 / 17 / 14 / 13 | 21 / 22 / 22 / 23 |
| video30, 30, AMD * | 51 / 1 / 2 / 2 | 63 / 0 / 1 / 2 | 54 / 2 / 2 / 4 | 103 / 10 / 8 / 10 | 21 / 27 / 34 / 28 | 19 / 18 / 19 / 18 |
| video30, 60, software * | 1 / 3 / 1 / 1 | 309 / 326 / 417 / 367 | 73 / 79 / 38 / 174 | 85 / 90 / 38 / 177 | 27 / 30 / 25 / 23 | 173 / 165 / 170 / 170 |
| code, 60, AMD * | 2 / 2 / 2 / 2 | - | 23 / 33 / 26 / 41 | 26 / 35 / 31 / 45 | 20 / 20 / 20 / 18 | 17 / 18 / 17 / 16 |
| code, 30, AMD * | 3 / 5 / 4 / 4 | - | 79 / 69 / 54 / 123 | 139 / 121 / 111 / 133 | 37 / 30 / 29 / 18 | 16 / 15 / 14 / 14 |

- Pairs: 1 lost against 3 for the two 60 fps hardware motion cases, otherwise level with v1 inside the scatter. It
  does not improve judder. A small gain, not a large one.
- Capture times: the presentation-time error falls (often by half), but judder rises in most rows and a 30 fps
  recording of 60 fps motion loses about twice as many pictures: the stamps follow the 144 Hz composition grid and
  the loop takes "the newest" at irregular moments. The motion measure is better in the 30 fps rows of video60 and
  scroll-video and worse or level elsewhere. Players and converters that expect a steady rate would suffer, so the
  loop's clock stays.
- v0.1.3 has no presenter and cannot run this.

SHA-256 of the presenters: rc `678a540614babacc19960b6c6e9588821950c327bb76fee6a4b2c0bf1541c629`, v1
`1f3a25fe8e3411a7c7146aedd9464e2335205aef0bbf33c5eb63c3161b57458b`, pairs
`2fe6cc8807dff4374c75ed32061dafd2128ed498d388b9834a307cfdd9fda3d4` (built with the stamping switched off), stamps
`eafbd13eb1e2f44e80f68bfeb6d7ee13fd4264618e63a8e7e3989ec2f3053d94`.

## Software encoder at 60 fps

A traced build (stamps variant, video60, machine at 97 % load) timed each step of the loop, p50 / p95: mapping the
screen copy (waits for the WARP copy) 5.4 / 12 ms, BGRA to NV12 1.3 / 3.1 ms, the encode call 7.9 / 17 ms (p99 26).
They run one after another on one thread with 16.7 ms per frame, so the losses are OPR's pipeline running out of
time, not the capture. Nothing was changed. To try: encoding on its own thread, or mapping the copy one tick after
it was issued. No limit has been shown.

## The held camera picture when motion stops

From the scheduler's rule, not measured in a recording: a camera picture that arrives after the last screen picture
of a motion is held until two frame times have passed since that picture, plus up to an eighth of a frame of
polling: about 35 ms at 60 fps and 69 ms at 30 fps, for one picture per stop. A camera at 30 a second may lose that
one picture at most. Not changed.

## What remains

- About one picture in eight is lost with the software encoder at 60 under load (above).
- Screen frames are stamped about 20 ms (hardware) to 40 ms (software) after their pictures were painted. Capture
  times remove part of that but make the spacing uneven; subtracting a smoothed arrival delay from the loop's clock
  would keep the spacing and has not been tried.
- A source on a 144 Hz display reaches the capture on the 6.9 ms grid; repeats and judder partly come from that.
- The pool has four buffers, one of them now possibly held by the waiting picture; not seen to run out, not tested
  at 4K.
- The dropped counter only counts encodes longer than a whole interval.
- Not tried: GPU thread priority, AMD low latency at 60 fps, a real screen, game or video player, a quiet machine
  for the table above.
