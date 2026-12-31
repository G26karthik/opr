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
They ran one after another on one thread with 16.7 ms per frame.

The encoder now has a thread of its own (`cpu::Threaded`, screen file on the software path only): one picture waits at
most, a faster loop blocks, packets return in order with their own timestamps, one call late. Reading the screen one
tick later was not tried.

4 runs each, order alternating, **machine at 70 to 100 % load from other builds**, 1080p, medians. `rc` is `b0f204c`'s
engine, `before` is `9b52056`, `after` adds the thread; each cell is rc / before / after. "lost" is unexplained plus
pressure; CPU per picture is process CPU without the harness's threads over pictures shown.

| scene, out | lost | repeats | judder | pts error median ms | CPU % of a core | CPU ms per picture | peak private MB |
|---|---|---|---|---|---|---|---|
| video60, 60 | 162 / 153 / 51 | 9 / 0 / 1 | 98 / 91 / 24 | 37 / 48 / 37 | 204 / 195 / 191 | 41.9 / 38.2 / 33.5 | 260 / 256 / 268 |
| video60, 30 | 33 / 66 / 26 | 0 / 1 / 0 | 14 / 29 / 12 | 41 / 48 / 41 | 149 / 148 / 149 | 52.5 / 60.1 / 52.2 | 254 / 252 / 261 |
| scroll-video, 60 | 203 / 142 / 92 | 198 / 239 / 148 | 169 / 138 / 96 | 35 / 43 / 40 | 145 / 170 / 153 | 37.7 / 41.1 / 36.1 | 326 / 254 / 263 |
| scroll-video, 30 | 19 / 8 / 8 | 8 / 0 / 0 | 13 / 6 / 4 | 45 / 44 / 41 | 126 / 128 / 130 | 44.1 / 43.1 / 44.1 | 254 / 252 / 256 |
| video30, 30 | 17 / 2 / 3 | 15 / 0 / 1 | 20 / 1 / 4 | 40 / 44 / 43 | 136 / 117 / 125 | 47.3 / 39.2 / 42.2 | 255 / 252 / 258 |
| code, 60 | 3 / 2 / 3 | - | 71 / 77 / 61 | 23 / 24 / 24 | 88 / 89 / 93 | 67.5 / 68.4 / 71.4 | 194 / 194 / 200 |
| code, 30 | 4 / 4 / 3 | - | 83 / 80 / 88 | 35 / 33 / 36 | 68 / 69 / 65 | 52.8 / 53.2 / 49.7 | 194 / 194 / 197 |

- Full motion at 60 loses about a third of what it did (video60) and two thirds (scroll-video); no backwards pictures.
- 1080p30 is level with `before` within the scatter of this machine.
- Memory: up to 12 MB more at the peak (two NV12 pictures and a thread).
- Code at 60 costs about 4 % more CPU; full motion costs less per picture.
- The last packet before the screen goes still reaches the file one encode later (`finish` delivers all).
- v0.1.3 has no presenter and cannot run this.

SHA-256 of the presenters: rc `678a540614babacc19960b6c6e9588821950c327bb76fee6a4b2c0bf1541c629`, before
`1a86ffa23472f349cac5735b427e8a91e7c6f021dfeb85f19534dcbb7532b02a`, after
`f49e8b9c0d7b6fbe193580aa098b58fa39433294cce6552ea7367304afec1e93`.

## 4K60 on AMD

The "about 52 fps" figure does not hold with a source that really paints 60: the harness draws video60 at 4K on the CPU
and reached only 26 pictures a second. A scratch build (not committed) held 12 pictures as GPU textures and wrote the
counter over them; it also printed the loop's times. Video60 at 3840x2160 and 60, 15 s, camera and speech, 3
interleaved runs per setting, load 91 to 100 %. Medians; PSNR is luma against the harness's own pictures, upper two
thirds, 17 frames a run.

| setting | pictures shown /s | stream fps | lost | encoder latency p50 ms | kbit/s | PSNR dB |
|---|---|---|---|---|---|---|
| as shipped (low latency off, effort 66, 3 textures) | 57.3 | 57.6 | 33 | 30.8 | 8553 | 29.08 |
| effort 33 | 57.6 | 58.0 | 30 | 24.0 | 8911 | 29.08 |
| effort 0 | 57.0 | 57.5 | 33 | 25.1 | 8873 | 29.09 |
| GPU thread priority 7 | 57.5 | 57.9 | 31 | 31.0 | 8554 | 29.09 |
| 5 textures | 57.1 | 57.7 | 37 | 31.1 | 8514 | 29.08 |
| low latency on | 23.7 | 24.0 | 471 | 34.4 | 6723 | 29.06 |

Waiting for a free texture or for the encoder to ask for input was under 1 ms at p95 and composing under 2 ms, so the
encoder does not hold the loop back. No setting gained pictures beyond the scatter, so none was changed; low latency
stays off. The remaining 2 lost pictures a second are upstream of the encoder (the capture's picture was taken 14 ms
after its stamp at p50, 27 ms at p95); why is not known. No `b0f204c` comparison: nothing changed on this path.

## The held camera picture when motion stops

From the scheduler's rule, not measured in a recording: a camera picture that arrives after the last screen picture
of a motion is held until two frame times have passed since that picture, plus up to an eighth of a frame of
polling: about 35 ms at 60 fps and 69 ms at 30 fps, for one picture per stop. A camera at 30 a second may lose that
one picture at most. Not changed.

## 30 per second recordings of 60 per second motion (2026-12-24)

The motion measure for this case (62 in the release candidate, 119.5 on v1) turned out to be chance, not a change
in the code. Six interleaved runs of each of four builds (rc, v1's first fix, pairs, v1) spread from 19 to 234
motion errors within one build; medians 57, 133, 92, 126, ranges overlapping. The pictures were not lost: the
output advanced by one source picture, then three.

**Mechanism** (trace of every waiting and chosen capture time, four runs): the recording looks once per 33.3 ms and
took the newest of the two pictures that had come. Their capture times sit on the display's 144 Hz grid and the
painter was irregular under load (capture minus paint 3 to 14 ms, p5 to p95), so whenever the look fell near an
arrival, jitter decided which of the two was newest. Where it fell was set by chance at the start of a recording.

**Change** (`capture::choose`, recordings below 45 fps only): when three pictures wait and span most of a frame, the
newest stays for the next frame; and two that are a frame apart only both count when the picture before them was
as far back. Replayed on the traces, motion errors came to 55, 49, 50 and 123 where the painter's own jitter alone
gives 54, 25, 40 and 110. Unit tests simulate the arrivals from every phase. At 60 fps the selection is unchanged:
the same rule there made a 144 per second source 10 ms older and lost more of a 60 per second one (simulated).

**Seeing the measure** (`verify/motion.py`, planted 60 into 30 sequences): `motion_errors` is what a viewer sees, a
step of motion that does not match the time it is shown for. It counts slips, alternating phase and wrong output
times, and not a freeze followed by a jump (that is in `stale_repeats`). `indep.py` now also counts how many source
pictures each output frame advances, from the picture numbers alone; "uneven" below is the advances other than two.

Recorded, v1 (`05e3d35`) against the change, interleaved, AMD H.264, camera and speech, machine at 49 to 100 % load.
Median (all runs). Presentation error is the median against the paint time, per run.

| video60 at 30, painter at 56 to 60/s, 6 runs | before | after |
|---|---|---|
| motion errors | 214.5 (225, 138, 231, 204, 195, 265) | 47 (105, 40, 49, 75, 45, 29) |
| uneven advances | 201.5 (208, 126, 221, 195, 188, 249) | 16.5 (71, 8, 13, 42, 16, 17) |
| pictures shown | 538 (539, 536, 538, 536, 540, 539) | 538 (536, 539, 538, 536, 538, 538) |
| classifier's lost | 4 (3, 10, 2, 5, 0, 7) | 9.5 (29, 5, 12, 13, 3, 7) |
| repeats | 0 | 0 |
| presentation error ms | 30 (32, 30, 31, 27, 23, 33) | 41 (35, 43, 42, 36, 45, 40) |

The same pictures with the machine saturated, so that the painter managed only 42 to 55/s (an irregular source,
4 runs): motion errors 313.5 (334, 366, 293, 266) / 255 (302, 254, 256, 129), shown 535 / 534.5, lost 11.5
(11, 12, 37, 10) / 34 (38, 42, 30, 9). A 30 per second video at 30 (3 runs): lost 5 / 3, repeats 1 / 0, motion
errors 217 (270, 217, 90) / 215 (58, 215, 222). Software encoder, 3 runs, saturated: lost 473 (329, 473, 516) /
294 (294, 95, 484); too unstable to say anything about.

SHA-256 of the presenters: v1 `c4915db9076e5f445ff431a0b46da25e4071a9807ded2b0099ebdb5d2528a38d`, the six-run "after"
(without the 45 fps condition, the same selection at 30) `88e04c817c64c13c87c51e145b8c85b6a647422f23a3668540d0651a1155e796`,
the other runs `dbe8e2bc2d52e831df99485b7f7b5c9593b0e569f7e9bc0cc1c0cbffbb1ebb27`.


**Cost:** the chosen picture is one source picture older for part of the time: the screen is stamped about 10 ms
later against the sound than before (median error of presentation times, below). The classifier's "lost" can rise,
because a skipped picture that the painter had left up for 25 ms or more counts as lost although the output
advances by two as it should; the number of different pictures shown did not change.

## What remains

- At 60 fps, two pictures that arrive less than three quarters of a frame apart share a frame: the older one is
  dropped (simulated with jittered arrivals; not traced in a recording, not changed).
- The software encoder at 60 under load still loses about 5 to 8 % of full-motion pictures (above). Next: map the
  screen copy one tick after it was issued.
- Screen frames are stamped about 20 ms (hardware) to 40 ms (software) after their pictures were painted. Capture
  times remove part of that but make the spacing uneven; subtracting a smoothed arrival delay from the loop's clock
  would keep the spacing and has not been tried.
- A source on a 144 Hz display reaches the capture on the 6.9 ms grid; repeats and judder partly come from that.
- The pool has four buffers, one of them now possibly held by the waiting picture; not seen to run out.
- The dropped counter only counts encodes longer than a whole interval.
- Not tried: a real screen, game or video player, a quiet machine
  for the table above.
