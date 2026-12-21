# Engineering backlog

The open work of the V1 programme (desktop excellence on Windows, macOS and Linux; vision in [DESIGN.md](DESIGN.md)).
Update an entry after each step. Finishing one item does not finish the programme.

Status labels: **verified** = measured on real hardware, method in the linked doc; **partial** = measured on some
platforms, or only with synthetic scenes and fake devices; **unverified** = built or reasoned, not measured.

Targets: download under 5 MB; recording memory under 100 MB; warm start under 70 ms; almost no CPU or GPU on a still
screen; excellent 1080p60 and 4K; speech and camera in sync; reliable long recordings.

## 1. Download size (target under 5 MB) - partial
- Evidence: Windows x64 zip 3.45 MiB (local build of dev, opr.exe plus licences; v0.1.3 5.70 MiB). Linux x86_64
  AppImage about 6.2 MB (local WSL build packed like appimagetool 1.9.1; v0.1.3 8.86 MB). macOS not measured since
  v0.1.2 (arm64 dmg 5.9 MiB).
- Done: release opt-level "s" with opt-level 3 for the recording crates (8508fbc); Parley without its complex-script
  line breaker (c1173b1); duplicate Linux crates removed (31cf74a); AppImage zstd level 19.
- Limits: Linux is over the target. Parley is a vendored copy (`vendor/parley`) whose only change is in Cargo.toml;
  Thai, Lao, Khmer and Burmese wrap only at spaces.
- Parley (2026-12-21): no Slint or Cargo setting removes the feature (Slint master and parley 0.14 still
  enable it), so the patch stays; its tests were deleted (626K -> 520K) and CI now fails on any other difference
  from crates.io. Upgrade steps in BUILDING.md. Measured: Chinese, Japanese, Korean, Indic scripts and Arabic wrap
  exactly as before; Thai, Lao, Khmer, Burmese wrap at spaces only; word jumps in Chinese and Japanese text fields are
  coarser. Asking Slint for a desktop opt-out is open.
- Next: a .tar.xz Linux package (binary alone xz -9e
  about 4.1 MB) changes the release files, so it needs the owner's approval; measure the macOS dmg on CI.

## 2. Warm start (target under 70 ms) - partial
- Evidence (packaged v0.1.3 vs release build of df29b8c, this laptop, warm, medians of 20 launches / 16 recordings,
  `crates/bench/scripts/startup.py`, other builds running so absolute times are noisy):
  launch -> first visible window 281 -> 90 ms; launch -> UI answers a message 331 -> 145 ms; Record -> first picture
  with the app idle 155 -> 145 ms; Record pressed at once after launch 242 -> 326 ms (p90 1684 -> 395 ms; v0.1.3
  needed a second press in 5 of 16 runs because the window list was not ready, df29b8c in 1 of 16). No UI stall
  longer than about 6 ms after start-up. Earlier: WaitForInputIdle 151.7 -> 48.1 ms (9cc2627).
- Limits: the two builds differ in more than the probe (size-optimised build). The immediate-Record case is 181 ms
  slower than idle on df29b8c against 87 ms on v0.1.3; about 90 ms of that is probably the AV1 probe wait, not isolated.
- Cause found: `video_request` (crates/app/src/app/record.rs) calls `platform::av1_available()` on every recording
  even when the codec is H.264, the default.
- Next: ask for the probe only when the codec is AV1 (test first), then re-run `startup.py record --scenario immediate`.
  Visible window at 90 ms is still above the 70 ms target: profile the first frame.

## 3. Recording memory (target under 100 MB) - verified, target not met
- Evidence: Windows hardware 1080p peak private 140-143 MB (AMD 780M), software 163-166 MB; v0.1.2 116-118 MB.
  About 21 MB are the driver's long-term reference buffers (PROGRESS.md, 2026-12-19).
- Done: target textures filled from one seed texture (147 -> 142 MB).
- Next: break down the rest (capture pool, staging, encoder pools, UI buffers) with the packaged app and a synthetic
  window; GPU and driver allocations; long-reference cost per GPU.

## 4. CPU and GPU on a still screen - partial
- Evidence: 1080p60 still screen 3.5 % of a core (AMD 780M); 1080p30 hardware 2.5-6.4 % across six scenes under
  other load (BENCHMARKS.md).
- Next: idle wake-ups and polling audit; power, battery and thermals (never measured); CPU-only machines.

## 5. Quality and compression at 1080p60 and 4K - partial
- Evidence: BENCHMARKS.md; per scene 21-59 % smaller than v0.1.2 (the 44 % headline is a geometric mean over six
  scenes); 4K measured offline for dev only; high-DPI quantiser +6 measured on AMD 780M and RTX 4060 with synthetic
  scenes. The competitor comparison was measured before v0.1.2.
- Next: fresh baseline with the corrected frame accounting (section 7), presenter workloads first; competitors at
  comparable perceptual quality, favourable and unfavourable results both reported.

## 6. Speech, camera sync and long recordings - partial
- Evidence: A/V offset median about 16 ms (live bench, short runs); microphone stamps follow the device clock
  (`audio::block_start`).
- Limits: drift over an hour, Bluetooth device clocks and device loss during a recording were not measured.
- Next: a long synthetic run with fake audio and the flash-and-beep scene; unplug and replug tests with fake devices.

## 7. Benchmark credibility - verified offline, live runs pending
- Evidence: 99 of 158 historical live runs had missing pictures under the old accounting.
- Done (2026-12-21): `live.py` separates the age of the source picture at the Record command from the start delay
  (given as a range), a still final picture from loss at the end, unreadable markers from lost pictures, and counts
  stale pictures (`frames_backwards`). Each run keeps its per-frame markers in `frames.json`; `live.py account`
  recomputes the accounting from them; `live.py selftest` covers each case.
- Next: re-run the live baseline with these columns; older CSVs keep the old accounting.

## 8. Camera and video (presenter recording) - partial, synthetic
- Evidence: separate camera file 5973 -> 3028 KB/min; NV12 cameras lent without conversion (0.25 ms per frame);
  NVIDIA camera-region quantiser -61.5 % camera bytes (synthetic). No real webcam was ever recorded.
- Next (running): measure camera processing, compositing, copies and the camera's share of the bit rate with fake
  cameras; implement the best one or two. Then: high DPI with the camera on, machines without a hardware encoder,
  frame pacing under load.

## 9. Audio - unverified
- Evidence: AAC on Windows and macOS, Opus on Linux. Echo reduction is Windows only and its effect was not measured.
- Next: mixing levels and clipping of microphone plus system sound, silence handling, device interruption and
  recovery, with fake devices; speech quality per bit rate.

## 10. First-time user experience - unverified
- The redesigned window was checked on Windows 11 only.
- Next: walk a student's path (download, first start, camera position, record, status, stop, recover, cut, share)
  with a fresh settings folder and a synthetic window; list every default, warning and failure message.

## 11. Cross-platform - partial
- macOS: whole-picture changes (dirty rects) measured on a hosted macOS 15 runner; zero-copy surface path compile-checked
  only. Linux: X11 tested under Xvfb; Wayland DMA-BUF, VA-API and Wayland shortcuts never run on a real desktop; no
  floating camera on X11 or Wayland. Windows on ARM: built, never run.
- Next: research how mature projects degrade without hardware encoders; realistic CPU fallback numbers.

## 12. Windows N editions - simulated
- Done: the missing Media Foundation is detected and reported instead of crashing (df29b8c).
- Done (2026-12-21): the three Media Foundation DLLs load once per process, from System32 only, and stay loaded;
  the simulated N edition still shows the Media Feature Pack notice. Installing the pack needs a restart of OPR.
- Limit: tested by renaming the imports in a copy of the exe, never on a real N edition.

## 13. Simplicity
- Source lines, engine and app `src` with unit tests: 28,496 (13,816 at v0.1.2).
- Next: an audit for code to delete.

## Tried and dropped (do not repeat without a new hypothesis)
Identical-code folding; delay-loading 11 more DLLs; moving check_media; drag-and-drop off; winit backend without the
GNOME title bar (UX cost); 256 K AppImage blocks; caching the encoder self-test per driver; camera temporal denoise
(3-4 %); AMD low-latency mode at 60 fps; long-term reference slots after the self-test (AV1 driver crash); X11
row-by-row reads; preadv; PGO, a second frame copy and capture-area changes (PROGRESS.md).

## Release
v0.1.3 (tag 3cd2046) stays as it is. The next candidate is v0.1.4 from dev when a coherent set is done. No merge, tag
or publication without the owner's approval.
