# Engineering backlog

Version 1.2.0 closes V1. The desktop application is in maintenance: later work answers reports from users, security problems
and defects that can be reproduced. What was left open is under "Left open"; the sections before it are the record of the V1
programme (desktop excellence on Windows, macOS and Linux; vision in [DESIGN.md](DESIGN.md)).

Status labels: **verified** = measured on real hardware, method in the linked doc; **partial** = measured on some
platforms, or only with synthetic scenes and fake devices; **unverified** = built or reasoned, not measured.

Targets: download under 5 MB; recording memory under 100 MB; warm start under 70 ms; almost no CPU or GPU on a still
screen; excellent 1080p60 and 4K; speech and camera in sync; reliable long recordings.

## 1. Download size (target under 5 MB) - partial
- Release workflow on dev b0f204c (2026-12-23, manual run 51381432448, GitHub-hosted runners, artifacts only; PR CI
  51381305543 green on the same commit): Windows x64 zip 3,809,780 B (v0.1.3 5,973,568), Windows arm64 zip 3,553,568
  (5,700,596), macOS arm64 dmg 3,692,717 (6,268,890), macOS x64 dmg 4,254,968 (6,869,146), Linux x86_64 AppImage
  6,453,752 (9,292,280), Linux aarch64 AppImage 6,072,840 (8,874,504), Linux x86_64 tar.xz 4,311,760, aarch64 tar.xz
  3,740,620. Only the AppImages are over 5 MB. Against the 1a2c8a6 run, +139 KB on Windows and +193-205 KB on the
  AppImages, most of it zune-jpeg 0.5.17 (measured +125 KB xz on Linux x86_64).
- Evidence: Windows x64 zip 3.45 MiB (local build of dev after c1173b1, opr.exe plus licences; published v0.1.3
  5.70 MiB, 5.56 for the local build before the parley change). Linux x86_64 AppImage about 6.4 MiB (6,703,608 B, local
  WSL build packed like appimagetool 1.9.1; published v0.1.3 8.86 MiB). macOS dev builds not measured (published v0.1.3
  arm64 dmg 5.98 MiB). Sources: PROGRESS.md metrics table and the v0.1.3 release assets; the local files were not kept.
- Done: release opt-level "s" with opt-level 3 for the recording crates (8508fbc); Parley without its complex-script
  line breaker (c1173b1); duplicate Linux crates removed (31cf74a); AppImage zstd level 19.
- Limits: Linux is over the target. Parley is a vendored copy (`vendor/parley`) whose only change is in Cargo.toml;
  Thai, Lao, Khmer and Burmese wrap only at spaces.
- Parley (2026-12-21): no Slint or Cargo setting removes the feature (Slint master and parley 0.14 still
  enable it), so the patch stays; its tests were deleted (626K -> 520K) and CI now fails on any other difference
  from crates.io. Upgrade steps in BUILDING.md. Measured: Chinese, Japanese, Korean, Indic scripts and Arabic wrap
  exactly as before; Thai, Lao, Khmer, Burmese wrap at spaces only; word jumps in Chinese and Japanese text fields are
  coarser. Asking Slint for a desktop opt-out is open.
- Linux .tar.xz (2026-12-23, packaging/linux/build-tarxz.sh, local only, not in release.yml): the AppImage's contents
  (binary, desktop entry, AppStream metadata, icon, LICENSE-MIT, LICENSE-APACHE, THIRD-PARTY-LICENSES.md) without the
  AppImage runtime, xz -9e. dev 29238ac x86_64, built in WSL (Ubuntu glibc, not the release's zigbuild): 4,171,104 B
  (3.98 MiB) against 9,292,280 B for the v0.1.3 AppImage; the same inputs give the same archive (checked twice); the
  unpacked binary starts under Xvfb. Measured with v0.1.3's THIRD-PARTY-LICENSES.md (cargo-about is not installed here).
  Next: add it to release.yml beside the AppImage once the owner agrees; measure the macOS dmg on CI.

## 2. Warm start (target under 70 ms) - partial
- Evidence (packaged v0.1.3 vs release build of df29b8c, this laptop, warm, medians of 20 launches / 16 recordings,
  `crates/bench/scripts/startup.py`, Ryzen 9 8945HS laptop, other builds running so absolute times are noisy; the
  run CSVs were not committed):
  launch -> first visible window 281 -> 90 ms; launch -> UI answers a message 331 -> 145 ms; Record -> first picture
  with the app idle 155 -> 145 ms; Record pressed at once after launch 242 -> 326 ms (p90 1684 -> 395 ms; v0.1.3
  needed a second press in 5 of 16 runs because the window list was not ready, df29b8c in 1 of 16). No UI stall
  longer than about 6 ms after start-up. Earlier: WaitForInputIdle 151.7 -> 48.1 ms (9cc2627).
- Limits: the two builds differ in more than the probe (size-optimised build). The immediate-Record case is 181 ms
  slower than idle on df29b8c against 87 ms on v0.1.3; about 90 ms of that is probably the AV1 probe wait, not isolated.
- Cause found: `video_request` (crates/app/src/app/record.rs) calls `platform::av1_available()` on every recording
  even when the codec is H.264, the default.
- Implemented: c6a8cbb asks for the probe only when AV1 is chosen (test `h264_does_not_wait_for_the_av1_probe`
  failed first). Re-measured (df29b8c vs f99a98f, 16 recordings each, Record at about 55 ms after launch): Record ->
  first picture when the first press counts 204.6 -> 156.6 ms, all runs 229 -> 168 ms; first visible window 54.9 ms
  in both.
- Found by that run, in every build: with the Window source, a press before the window list arrived was dropped
  ("Choose a window to record first."); 6-7 of 16 runs needed a second press. A fix that started the press when the
  list landed (second press 6/16 -> 0/16) was taken out again: no window has been chosen at launch, so it recorded one
  the user had never seen. Done: Record shows "Finding windows..."
  and is disabled until the list is there, no window is chosen for the user (the last pick comes back by program and
  title), and Record opens the picker while none is chosen. A press while the list loads still starts nothing.
- Limits: first visible window 55 ms on a quiet machine, 71-76 ms with other sessions' jobs running; one laptop only.
- Next: profile the first frame; measure on a slower CPU and with a cold disk cache.

## 3. Recording memory (target under 100 MB) - partial: met by the packaged app on one AMD laptop without a camera
- Evidence: Windows hardware 1080p peak private 140-143 MB (AMD 780M, mem.py desktop, dev of 2026-12-20; mem.py and its
  output are not in the repo), software 163-166 MB; v0.1.2 116-118 MB. About 21 MB are the driver's long-term reference buffers (PROGRESS.md, 2026-12-19).
- Probe (2026-12-21, scratch `memprobe`, not in the repo): Recorder on a 1920x1080 window drawn at 60 fps, alpha 1/255,
  click-through and at the bottom of the z-order, so only that window is captured; AMD, H.264, no audio. Process private
  bytes sampled through start, motion, still and stop. Base 125.5-127.8 MB.
- Done: target textures filled from one seed texture (147 -> 142 MB). The GPU screen starts as one black pixel
  (`Screen::BLANK`) and the compositor makes its full-size scene only when a frame needs it (layers, scaling or zoom).
  Probe peak 125.5-127.8 -> 91.5-92.9 MB, 3 runs each; test `a_blank_screen_is_converted_without_a_scene`.
- Camera layer (probe with a generated 30 fps camera picture, no device): peak 127-131 MB, GPU memory 109.5 MB in motion
  and 123.5 MB on a still screen. Two causes: the full-size scene the compositor made for any layer (+10 MB), and the
  camera texture updated in place with UpdateSubresource, which made the AMD driver keep about 14 MB more after a few
  seconds of a still screen. Done: layers over an unscaled, unzoomed screen are blended straight into the NV12 planes
  (shaders `sprite_luma`, `sprite_chroma`; the scene stays for scaled or zoomed output), and each camera picture gets a
  new texture. After, 3 runs each: peak 109.1-112.9 MB, GPU 97.5 MB in motion and still; without a camera unchanged
  (90.3-92.9 MB). Test `a_layer_over_an_unscaled_screen_is_blended_into_the_planes_without_a_scene` (CPU reference, luma
  within 2, chroma within 3). Chroma differs from blending first only where alpha changes inside a 2x2 block's taps.
- Camera pictures on the CPU side (2026-12-23): the probe now reuses its camera pictures, as the Windows camera source
  does (a new picture every tick cost about 1 MB more). Done: a YUY2 camera picture is resampled straight from its packed
  bytes, without the full-size planar copy (1.8 MB at 720p). Output bit-identical on a 720p picture in 4 layouts, render
  time within noise. 5 interleaved pairs: peak in motion 97.4-98.4 -> 95.3-97.8 MB (median 97.5 -> 96.4), still
  96.5-97.7 -> 94.8-96.7 (median 97.1 -> 96.0). Test
  `a_packed_camera_picture_keeps_its_colours_on_their_side_and_mirror_swaps_them` fails when U and V are swapped.
  A second level at 109-115 MB: it is the first launch of an exe the AMD driver has not seen. That launch writes new
  files to `%LOCALAPPDATA%\AMD\DxCache` and keeps about 15 MB more (8 MB without a camera) until the process ends; the next
  launch is normal (fresh copies of the probe, 3 of 3). A real user meets it on the first recording after an install or
  update. It grows with the shaders made at once: with the 7 made together from bytecode (below) it was 120-122 MB,
  with a 12 ms pause between them 108-113, and a device made with PREVENT_INTERNAL_THREADING_OPTIMIZATIONS used
  12 MB more while recording (dropped). Done: each pixel shader is made the first time a frame needs it (`Pass`), so an
  unscaled recording without a camera makes 2 of 6 and the camera passes come with the first camera picture. First
  launch, 2 fresh copies each: camera 113.3/114.5 (shaders compiled at start) and 121.8/121.1 (all made at once) ->
  106.1/106.7 MB in motion; no camera 103.9/101.7 -> 96.5/92.2. Later launches unchanged (camera about 97, none
  about 91). Heap in use after the recording on a first launch: 36-38 -> 27 MB (17.8 on later launches).
- Shaders compiled ahead (2026-12-23): the compositor compiled its 7 shaders from HLSL with `D3DCompile` at every
  recording start (about 70 ms of CPU, measured as 349 ms for 5 rounds) and the exe imported d3dcompiler_47.dll. Now it
  creates them from stripped bytecode in `video/shaders/` (7.8 KB); the test
  `the_shipped_bytecode_is_compiled_from_shaders_hlsl` fails when shaders.hlsl changes without new bytecode (checked).
  Probe, 5 interleaved pairs with a camera and 3 without: medians about 1 MB lower (camera 97.1 -> 96.2 MB in motion;
  no camera 91.4 -> 90.3), within run-to-run noise; start time unchanged (the compile was not on the measured path).
- Probe findings: the OS peak (114.8 MB without a camera, 117.3 with; earlier written here as set by the probe's own
  window) is the start check in session.rs, `try_reserve_exact(112 MiB)`, which commits 112 MiB for a moment and touches
  no page. Tried (2026-12-23): asking Windows for the free commit instead (`GlobalMemoryStatusEx`); it does not see a
  job's process memory limit, and the test `starting_without_memory_is_an_error_not_a_crash` then started recording.
  Reverted; the reservation stays until a check that sees job limits is worth its code.
- Packaged app (2026-12-23, `mem_app.py` in the scratch folder, not in the repo): release opr.exe, fresh settings, Window
  source on a synthetic 1920x1080 window with one pixel on the display (alpha 1/255, click-through), 1080p30, no camera,
  microphone or sound, two 10 s recordings per launch, private bytes sampled every 50 ms, every file checked with
  ffprobe (301 frames, 1920x1080). Peak while recording: v0.1.3 (published zip) 125-129.5 MB, working set 143-155;
  dev f3242aa 91-93.3 MB, working set 116-127. Idle after launch 13-15 MB in both. After a recording both kept
  58-73 MB.
- After a recording (2026-12-23): the process's GPU memory was 0 three seconds after the stop, but about 47 MB of
  write-combined private memory stayed (two blocks of 21-32 MB, found by walking the address space): the AMD
  driver's internal buffers. Done (bf8707b): the device is trimmed (`ClearState`, `IDXGIDevice3::Trim`) when it is
  released. Probe 3 s after stop: 63.8 -> 22.2 MB without a camera, 70.6 -> 28.3 with one; packaged app after each
  recording 58-64 -> 22.5-25 MB, working set about 105 -> 64-69 MB; peaks unchanged (90.8-94, one run 106.9).
  A WGC pool of 3 or 2 buffers instead of the default: no reliable change, dropped. Encoder input slots 4 -> 3: about
  3 MB, not done until a 4K60 throughput test shows no dropped frames.
- Not verified: the packaged app with a camera, microphone or sound (no virtual devices here), NVIDIA, 4K, the
  software path, mem.py desktop runs, a scaled or zoomed
  recording with the camera (still uses the scene), the CPU cost of a new camera texture per picture on slow machines.
  With a camera the peak is about 5 MB over no camera (96-97 vs 91 MB). The first launch after an install or update
  is still over the target with a camera (106 MB) and under it without (92-97 MB).
- Next: a virtual camera for the packaged-app run; the camera's first launch (106 MB); then the remaining candidates: the AV1 check device made at app start, the camera file's second
  device, the encoder self-test transient.

## 4. CPU and GPU on a still screen - partial
- Evidence: 1080p60 still screen 3.5 % of a core (AMD 780M, 30 s, 5 runs each, same before and after the in-place
  capture read, PROGRESS.md 2026-12-18); 1080p30 hardware 2.5-6.4 % across six scenes (`8ec6c7f`, same laptop, engine
  without the window, synthetic scenes, under other load; v0.1.2 2.4-5.5 %; BENCHMARKS.md).
- Idle app, mic and camera off (SP idle.ps1: 30 s, CPU time and summed thread context switches of the opr process,
  fresh settings folder): v0.1.3 and df29b8c both 0.0 ms CPU per second, 0.1-0.9 context switches per second,
  working set 34-43 MB, private 8-9 MB, 10-11 threads, shown or minimised. Verified: nothing polls with both off.
- Audit (code): with the mic on, the level meter wakes 20 times a second; with the camera on, a 33 ms preview timer
  runs. Both were gated on `is_visible()` only, which stays true while minimised. d18f372 also stops them while
  minimised (Windows reports minimise as a resize; the winit hook re-syncs on a change). Unverified on a live device:
  the mic and camera were not opened without the owner's permission.
- Next: power, battery and thermals (never measured); CPU-only machines; idle cost with mic/camera on once a
  virtual device is available.

## 5. Quality and compression at 1080p60 and 4K - partial
- Evidence: BENCHMARKS.md. Against OBS 33.0.3 at CQP 24 (not against v0.1.2), OPR Automatic wrote files 21-59 %
  smaller per scene, 39 % by total bytes, 44 % by geometric mean, slightly softer on three scenes (commit `124cb30`, one
  Windows laptop, 1080p30, six synthetic scenes, raw rows in `crates/bench/results/live_raw.csv`). dev `8ec6c7f` against
  v0.1.2: same bit rate and sharpness live; offline typing +8 % and flash-and-beep +28 % on AMD. 4K measured offline for
  dev only; high-DPI quantiser +6 measured on AMD 780M and RTX 4060 with synthetic scenes (compression.md 11).
- Next: fresh baseline with the corrected frame accounting (section 7), presenter workloads first; competitors at
  comparable perceptual quality, favourable and unfavourable results both reported.

## 6. Speech, camera sync and long recordings - partial
- Frame delivery ([research/frame-delivery.md](research/frame-delivery.md)): most of the loss first seen at 60 fps was the
  harness's GDI window; full-picture motion now uses a Direct3D flip-model window. Fixed: a camera picture took the
  frame of a screen picture about to arrive (video60 at 60, AMD: median 18 lost, worst 139, to 3, worst 13). Open:
  pictures delivered in pairs, software encoder at 60, capture time as frame time.
- Presenter workload (2026-12-23, crates/engine/examples/presenter.rs and crates/bench/scripts/workload.py): engine-only
  synthetic (Recorder on a ghost window, synthetic camera with correlated noise, text-to-speech as a fake microphone,
  camera moved, resized and hidden, one pause), this laptop. Long runs (results/workload.md) requested **60 fps** (first
  written up as 1080p30), build of dev 217d67f, AMD H.264 unless noted. 10 minutes: 23,656 frames, none counted dropped,
  private memory 131.0 -> 132.4 MB first to last quarter, DXGI allocation flat, A/V 19-56 ms over 120 markers (includes
  the harness's drawing delay). Killed after 10 s: recovery gave a playable 9.9 s file. Software encoder (Microsoft H.264
  on the CPU) at 1080p60: 91 % of a core and 21 dropped; 3840x2160 on AMD: 3 dropped, 348 MB private, 901 MB DXGI.
- 30 against 60 fps (results/compare.md, build f9ca8c2, 1080p, median of 3 x 20 s, frames read back from the file). CPU
  of one core, harness's drawing and camera threads excluded, code / motion: AMD 30 fps 14 / 15 %, 60 fps 16 / 19 %;
  software 30 fps 55 / 108 %, 60 fps 84 / 165 %. Private memory: AMD 125-134 MB, software 191-192 MB, harness alone 30 MB
  (CPU alone 16 / 34 %, total with the recorder on AMD 31-32 / 51-54 %).
- Found: a moving 60 paints/s source (about 54 painted per second measured) reaches a 60 fps AMD file at about 50
  distinct pictures per second (45 in one run of three), with 39 repeats and 61 lost pictures in 20 s while the engine
  counted 0 dropped. Software at 60 fps: 43 per second, 110 repeats, 203 lost, 13 counted dropped. Inferred, not proven:
  the engine's fixed tick and the source's beat against each other. Next: encode on picture arrival, or pace the tick to
  the capture, and measure with these columns. The memory figures include the harness, so they are not comparable with
  the memory probe. Next also: the packaged app once virtual camera and microphone devices exist; OpenH264 on Windows
  as a CPU fallback.
- Evidence: A/V offset of system sound, one Windows laptop, flash-and-beep scene, 60 s runs: live bench medians +1.2
  and +2.1 ms (app, `124cb30`, live_raw.csv); later engine runs on 2026-12-18 read about 6 or about 16 ms per run (15
  runs, raw files not committed, PROGRESS.md; cause is in the loopback timestamps, not settled which clock is right).
  Microphone sync was not measured; microphone stamps follow the device clock (`audio::block_start`).
- Device loss (already built, found on review): a lost microphone or system sound becomes silence and is reopened
  once a second (`session::Source`); on Windows a capture of the default device also returns lost when the default
  changes, so plugging in headphones moves the recording to them (`audio::Capture::check_default`). Fake-device
  tests: `a_lost_microphone_becomes_silence_and_returns`, `a_microphone_that_stays_lost_does_not_stop_the_file_from_ending_cleanly`,
  `an_unplugged_camera_disappears_from_the_picture_and_returns`, `a_driver_reset_continues_in_a_second_file`.
- Limits: drift over an hour and Bluetooth device clocks were not measured; no real device was unplugged. A chosen
  (not default) microphone lost mid-recording stays silent until it returns; switching to the default is an owner call.
- Next: a long synthetic run with fake audio and the flash-and-beep scene; one real unplug test with permission.

## 7. Benchmark credibility - verified offline, live runs pending
- Evidence: 99 of 158 historical live runs had missing pictures under the old accounting.
- Done (2026-12-21): `live.py` separates the age of the source picture at the Record command from the start delay
  (given as a range), a still final picture from loss at the end, unreadable markers from lost pictures, and counts
  stale pictures (`frames_backwards`). Each run keeps its per-frame markers in `frames.json`; `live.py account`
  recomputes the accounting from them; `live.py selftest` covers each case.
- Next: re-run the live baseline with these columns; older CSVs keep the old accounting.

## 8. Camera and video (presenter recording) - partial, synthetic
- Full presenter session in the app (2026-12-23, crates/bench/scripts/app_presenter.py; packaged-equivalent release build
  with the test-devices feature, synthetic camera, microphone and system sound, synthetic 1080p window; this laptop, AMD):
  text PSNR 42.5 dB median (37.8 min), SSIM 0.998; camera bubble PSNR 33.0 dB, VMAF 78 against the noisy source;
  colour bars mean RGB error 0.4; bubble moves within 1 px of the request, resize 576x324 -> 697x392; 120 frames with the
  camera hidden show no bubble; microphone SNR 36 dB median (14 min, not explained yet); camera picture 36 ms behind
  the sound at start and end; Media Foundation decodes all 932 frames; 31 s, 12.8 MB; 137 MB private, 42 % of one core
  including the synthetic camera's own work. Found and fixed the same day: camera NV12 was read as BT.709 whatever the device said (a BT.601
  NV12 camera recorded green 161 instead of 191; Media Foundation's MJPEG output is full range, also misread), the
  Window preview was a crop of a desktop screenshot (now the window's own picture through PrintWindow; a capture session
  for it cost 133 MB idle against 76), and the first frames after resume landed 9 ms then 59 ms apart. Rerun on dev:
  no frame pairs under 20 ms, ffmpeg decodes without warnings, colour bars mean error 0.40, idle 75.7 MB, recording
  140.3 MB, after Stop 47.1 MB private. Camera behind the sound: 35-37, 22-25 and 34 ms in three runs. Lip sync: camera frames carry no capture
  time, so a real webcam's latency (often 50-150 ms) adds to the 36 ms; next: take the camera's own sample time and
  measure it on a real webcam (needs the owner), then decide whether the sound should follow the face.
- Evidence: separate camera file 5973 -> 3028 KB/min (synthetic desktop and noisy fake camera, Windows software
  encoder, `examples/camsize`); NV12 cameras lent without conversion (0.25 ms per frame).
- Camera-region quantiser -6 (RTX 4060 NVENC through WSL, synthetic 1080p, one run, compression.md 10.1): camera PSNR
  +5.1 dB, but on a noisy camera the 40-frame file grew 5.4 times (82,635 -> 444,616 B). It does not save bytes. The
  -61.5 % once quoted here is NVENC long-term references on repeated synthetic slides, not the camera.
- Real webcam: the laptop's HP camera was recorded on Windows (smoke test of the published zip; 2026-12-18: on in 10
  recordings, bubble dragged and resized while recording by posted window messages; PROGRESS.md). Its picture quality,
  noise, file size and sync with speech were never measured; the separate camera file was never run with a real camera;
  no real camera on macOS or Linux.
- Measured (synthetic 1080p typing plus a noisy 720p fake camera, AMD 780M H.264, baseline before f99a98f): the bubble costs 854 KB/min of
  1797. `CameraRenderer::render` 2.3 ms at 302 px, 6.5 ms at 540 px (median, before the CPU pass below). The AMD encoder ignores region quantisers.
- Implemented (f99a98f): a frame where only the camera changed gets 4 more quantiser steps (never a key or refine
  frame, never a fixed-quantiser quality). Screen + camera 1797 -> 1679 KB/min (-6.6 %), the bubble's own cost -14 %,
  PSNR outside the bubble 45.25 -> 45.22 dB. Offset sweep 0/4/8/12/16/22: 1797/1679/1633/1610/1589/1565 KB/min; 4 chosen;
  the face quality of larger offsets was not judged. Unverified: real camera noise, GPU timings, NVIDIA and Intel encoders.
- Implemented (fb946ab, CPU): the bubble's per-pixel passes vectorise (one 32-bit store per pixel; coverage and border
  scale four bytes with two multiplies). Output byte-identical to before on NV12/YUY2 x 302/540 px x border on/off.
  Best of 300, 1280x720 noise camera, release build: NV12 302 px 1.34 -> 0.73 ms, 540 px 3.85 -> 1.82 ms, 540 px with
  border 4.46 -> 2.03 ms; YUY2 540 px 4.39 -> 2.34 ms. Resampling now dominates (540 px: chroma 0.71, luma 0.44,
  convert 0.40 ms). Other sessions load this machine, so single timings vary by about 30 %.
- Next: chroma at half the bubble size (not byte-identical), a fixed-tap horizontal resampler (also serves the CPU
  screen path), an AVX2 build of the bubble loops, a faster YUY2 unpack (+0.5 ms at 540 px); redraw only the bubble's rectangle on camera-only ticks; repeat the sweep on NVIDIA; high DPI with the camera
  on, machines without a hardware encoder, frame pacing under load.

## 9. Audio - partial, fake devices
- Opus in MP4 (2026-12-23): a 3 s recording made by the Linux engine (WSL, the system libopus, OPR's own muxer, the
  session test's H.264 fixture as video) decodes in Media Foundation on this Windows 11 laptop (registered Opus decoder:
  1; 152 packets to 582,432 bytes of PCM) and in ffmpeg without errors. Earlier (2026-12-17, research/codec-licensing.md
  section 6, files made with OPR's muxer): Edge played to the end and macOS 26.7 AVFoundation read the Opus track to PCM
  (CI runner, no audio device). Not tested: Windows 10, QuickTime or Safari playback, Firefox, VLC, mpv, phones, chat and
  mail services.
- Evidence: AAC on Windows and macOS, Opus on Linux. Echo reduction is Windows only and its effect was not measured.
- Implemented (e1eabf7): a microphone alone records at the speech rate (Linux Opus 48 kbit/s; Windows stays at 96, the
  lowest its AAC encoder takes; macOS stays at 96 until a Mac run opens AAC at 64); a wrong-size Opus block is an
  error instead of a panic; fake-device session tests for silence, gaps, the soft limiter on microphone plus system
  sound, and an hour of sound.
- Found, not changed: on Windows a microphone packet more than 20 ms late without a discontinuity flag starts a new
  run (documented by a test). Applying that rule to system sound only needs a test on real hardware first.
- Limits: no real device was opened; the full Linux and macOS suites run on CI only.
- Next: speech quality per bit rate (device loss and recovery are covered in section 6).

## 10. First-time user experience - unverified
- First recording (2026-12-23): Screen (the default) records on the first press and never waits for the window list.
  With Window, Record shows "Finding windows..." until the list arrives, nothing is preselected, and Record then opens
  the picker instead of failing; the last explicit choice is selected again when exactly one window has its program
  and title. A camera that is switched on is waited for ("Starting the camera..."), never left out. The device buttons
  say "Camera off", "Mic off", "Sound on" (also to screen readers). Recommendation for the owner: echo reduction on by
  default (speakers plus microphone echo); system sound stays on by default but also records notification sounds.
- Home screen read through UI Automation (2026-12-23, release build, fresh settings, no clicks): every control has a
  name and takes keyboard focus; Camera Off, Microphone Off, System audio On and the source tabs expose their state
  (TogglePattern); Quality exposes "Quality: Automatic". One press of Record starts a screen recording.
- The redesigned window was checked on Windows 11 only.
- 4fea693 (UX pass, `cargo test -p opr` 53 passed, both new tests failed first): Settings Back returns to the page it
  was opened from (Result no longer drops to Home and loses the cut controls); a cut whose end is not after its start
  is refused with what to change; every error message says what happened and what to do next; the Home quality chip
  says "Automatic"; plainer Settings wording; H.264 heading "Video encoder (H.264)".
- Open product decision: the microphone is off by default, so a first tutorial can be silent. Turning it on by
  default opens a device the student did not pick; not changed without the owner.
- Next: walk a student's path (download, first start, camera position, record, status, stop, recover, cut, share)
  with a fresh settings folder and a synthetic window; list every default, warning and failure message.

## 11. Cross-platform - partial
- Research (2026-12-23, docs/dev/research/trim-size-linux-camera.md): an X11 bubble can float with `_NET_WM_STATE_ABOVE`;
  GNOME Wayland cannot pin a window, so there the composited camera stays and should be movable from OPR's window.
  Next: try winit's `set_window_level` on an X11 desktop with a window manager.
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

## Frame-accurate cut (not in v0.1.4 yet)
- Implemented for H.264 on Windows on the local branch `smart-cut-wip` (b87d6b4, 1ab3ef0; not pushed): Media Foundation
  decodes from the key frame before the cut, OPR's encoder whose SPS/PPS equal the file's re-encodes up to the next key
  frame (QP 20), the rest is copied; otherwise the key-frame cut as before. Synthetic 30 fps file, cut at 1.350 s: start
  2.000 -> 1.350 s, decoded counters exactly the kept frames, tail byte-identical, nothing before the cut. Not yet: real
  recordings, NVIDIA and Intel, above 1080p, quality of the re-encoded head, non-Windows build. Kept out of the release
  candidate until it has run on real recordings.

## Left open
Each is done when people ask for it. What comes after 1.x is in [DESIGN.md](DESIGN.md), Roadmap.
- Window picker: application icons on macOS; pictures on X11 without a compositing manager.
- Memory below 100 MB with camera and sound (now about 110 mixed, 137 with separate tracks); AppImage below 5 MB (now 6.17).
- Smaller copies for sharing on Linux and macOS, and better ones of fast video at 10 MB.
- AV1 is cut at key frames only; microphone noise suppression (measured, not good enough).
- A microphone without the maker's effects (WASAPI's raw mode) as a choice in Settings: it would save quiet words that a laptop's own noise
  suppression swallows, but some microphones are nearly silent or very noisy that way. Needs several real laptops to judge.
- A camera slower than about 150 ms is still visibly late; Bluetooth microphones were not measured.
- NVENC on a Direct3D device instead of CUDA (about 190 MB less on the fallback route); AV1 there.
- Linux: windows as a source on Wayland, NVENC without a copy, less polling. macOS: less polling, cameras on real Macs.
- Hardware nobody here has: NVIDIA or Intel graphics that drive the display, Windows on ARM, physical Linux and Mac computers.

## Release
1.2.0 (2026-12-28): tag `v1.2.0` on main, from branch `v1x-engineering` through dev. The owner tried its candidate 1.2.0-rc.1 with a real screen,
webcam and microphone; after that only the levelling of the voice, texts and the version changed.

1.1.1 (2026-12-25): tag `v1.1.1` on main, 1.1.0 with the NVIDIA fix alone, from branch `release-1.1.1` through dev.

1.1.0 (2026-12-25): tag `v1.1.0` on main, from branch `v1x-usability` through dev. The hashes that count are in `SHA256SUMS` on the release page.

1.0.0 (2026-12-24): tag `v1.0.0` on main, through PR #9 (v1 -> dev) and PR #7 (dev -> main). The release workflow builds the eight
files and `SHA256SUMS` from the tag; the hashes that count are on the release page.
- Candidate 3e30a76: CI run 51623658030 and package run 51623674161 green. The changes after it are documents only.
- The candidate's Windows x64 and Linux x86_64 packages recorded synthetic content on the laptop and under Xvfb; an app built
  from the same code recorded on a hosted Mac (run 51611895099). Measurements: [v1-comparison.md](research/v1-comparison.md).
- The owner checked a real microphone and webcam on the Windows laptop. Not run: Linux and Mac packages on physical computers,
  Windows on ARM.
- v0.1.3 (tag 3cd2046) stays an unpublished draft. 0.1.4 was skipped; its candidate follows as a record.

0.1.4 candidate (2026-12-23, never published): commit b0f204c62f257474b563f5a5ba58cbe244f9d325.
- CI source checks: PR CI run 51381305543 (fmt; clippy and tests on windows-latest, macos-latest, ubuntu-latest;
  licences and advisories) green on b0f204c.
- Packages: release workflow run 51381432448 (workflow_dispatch, artifacts only, no release) built all eight files
  from b0f204c. SHA-256: windows-x64.zip 615b158e..45550, windows-arm64.zip 7960af08..e96f1, macos-arm64.dmg
  05261fad..feb5a, macos-x64.dmg a716d49d..e50d1, linux-x86_64.AppImage 82c063fd..d46d0a, linux-aarch64.AppImage
  0559be3d..4d4238, linux-x86_64.tar.xz 446642e4..65ad79, linux-aarch64.tar.xz bdefd5a6..5e02 (full values are the
  SHA256SUMS the draft-release job writes; recomputed here from the downloaded artifacts). opr.exe (x64) 8,027,648 B,
  SHA-256 fa51888f694f7dcc7f01126f95baf30d7a900207c28199c1e91d82c4ba834bae, version resource 0.1.4; Linux x86_64 opr
  SHA-256 c6f367390c8a49e01aed2023aaf4ac96e5a875d24f83913eb0e127764d914bfe.
- Packaged-app checks on this laptop (Windows 11, AMD 780M): the downloaded Windows x64 package recorded a synthetic
  1920x1080 window twice per run, two runs: peak 90.5-94.4 MB private while recording, 21.4-25.2 MB after each
  recording, every file 301 frames at 1920x1080. A first attempt with the old harness recorded nothing: it named the
  window the 0.1.3 way and 0.1.4 asked instead of recording (as intended). The downloaded Linux x86_64 tar.xz and
  AppImage start and keep running under Xvfb in WSL (exit 124 after 8 and 10 s).
- Hardware: the presenter workflow ran in a release-equivalent build with the test-devices feature (synthetic camera,
  microphone and system sound; section 8). Not run: real cameras or microphones, macOS packages on a Mac, Linux
  packages on real hardware or Wayland, Windows on ARM.

No merge, tag or publication without the owner's approval.
