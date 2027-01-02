# Progress

Resume here. Update after every step.

## Done (on main)
- Research: docs/dev/research/{competitors,windows,macos-linux,ui,compression}.md. Design: docs/dev/DESIGN.md. Decisions: docs/ARCHITECTURE.md.
- Engine: timeline, scheduler (pacing, QP, bitrate cap), mixer, silence filter, hybrid MP4 with recovery, camera renderer,
  CPU canvas, session. Reviewed independently twice; every confirmed finding fixed with a regression test.
- Windows: complete. Hardware path (WGC, D3D11, Media Foundation) and CPU-only path, recorded on real hardware and, without a
  graphics card, on GitHub's Windows computer in every CI run.
- Linux: run in a virtual machine (Ubuntu 24.04) on three real desktops: GNOME 46 Wayland, KDE Plasma 5.27 Wayland, GNOME on Xorg.
  Cameras were virtual (vivid, v4l2loopback). The screen stays on while recording: on KDE a recording outlasted a lock time of
  one minute, on GNOME the session lists the request.
- macOS: recorded on hosted virtual Macs, macOS 15 and 26 (Apple silicon) and 15 (Intel): `.github/workflows/macos-recording.yml`,
  results in docs/dev/research/macos-linux.md 1.7.
- CI green on Windows, Linux and macOS. The release workflow started by hand built all six downloads and publishes nothing; a
  version tag makes a draft release. The Linux x86_64 and Windows x64 files built there were run and recorded.
- Benchmarks of the final application against OBS 33.0.3 and ffmpeg: 158 live runs, docs/BENCHMARKS.md and the README table.

## Never verified
On a Mac: a real camera, a Retina display, several displays and the frame rate; macOS 13 and 14; a real Linux computer and webcam;
Windows on ARM (built only); Intel graphics; HDR; monitors with different scaling; a really old computer; the system shutting down
while recording (the repair after a killed process is tested).

## Paused on 2026-12-14 (resume here)
The owner's newest direction: make the repository public after a check of secrets, history, artifacts and licences; publish an unsigned
public beta with checksums; withhold binaries whose codec terms are unclear; Linux hardware encoding first; no purchases, no charges.
- Finding: the "43 of 446 pictures missing" of the software path is not lost speed. The recorder wrote the full number of pictures, but 42
  were the same one twice. Suspected, not proven: the capture's minimum update interval (80% of a frame) against the moment of the change.
  Branch `cpu` (worktree `~/.cache/opr-wt/cpu`, uncommitted) has temporary tracing (`OPR_TRACE`, `OPR_INTERVAL`) to test that; no run was made.
- Linux hardware encoding: nothing written. WSL has Mesa's d3d12 VA-API driver and `libnvidia-encode`, so VA-API and NVENC may be
  testable there (encoding not tried). Idea: load both at run time behind the `Nv12Encoder` trait, then OpenH264 as the last choice.
- Older Linux systems: stopped early. Branch `glibc` has no changes; an Ubuntu 22.04 root is in WSL, `/var/tmp/opr-jammy` (418 MB, perhaps incomplete).
- Codec licensing research: stopped, nothing written. Idea: a Linux binary without bundled OpenH264 that loads Cisco's own library.
- Not started: bug report help, test checklist for users, publication check.

## Session 2026-12-15 (new session, shell tools unavailable)
Recovered from this file, git log and the `cpu` worktree source; the previous transcript
(`baf66ff5…jsonl` in the project folder) was located but not re-read beyond confirming the paused
section above matches it. All shell execution (git, cargo, WSL, subagents) was blocked the whole
session by the gateway's safety classifier failing on the session model — no code was compiled or
run. Read/search/write only. Done in this state:
- Publication check, working tree: no secrets outside prose and the bench script's empty localhost
  OBS password. History/artifact scans still pending (exact commands in docs/PUBLISHING.md, new).
- docs/PUBLISHING.md: beta plan. Windows/macOS downloads ship no codec code (OS encoders) — ready;
  Linux downloads bundle OpenH264 from source — withhold until the owner's patent decision, or
  until Linux hardware encoding lands. Release workflow already builds checksums + draft release.
- docs/USER-TESTS.md: tester checklist built from "Never verified" above, plus a bug-report form.
- docs/dev/research/linux-vaapi.md: coding-ready design for VA-API (DRM render node, run-time loaded,
  CQP per frame behind `Nv12Encoder`, struct layouts to be translated from the system headers with
  size-assert tests), NVENC second, OpenH264 last. No encoder code written: FFI layouts must not be
  typed from memory without a compiler and a device to test on.
Next session: run the pending scans in docs/PUBLISHING.md §1–2, then implement linux-vaapi.md,
then the `cpu` trace run (`OPR_INTERVAL` sweep) in its worktree.

## Session 2026-12-15 (continued, shell restored)
- Publication checks done: history scan clean (136 commits, no secret patterns, no sensitive
  filenames, no blob over 500 KB); GitHub side: zero Actions secrets, no releases. Only a glance
  at stored workflow artifacts remains. See docs/PUBLISHING.md.
- Linux VA-API encoder implemented: `crates/engine/src/platform/linux/vaapi.rs` (run-time loaded
  libva/libva-drm, DRM render node, H.264 High EncSlice, CQP per frame, no packed headers — the
  driver generates SPS/PPS). `VaApi::new` probes and encodes one blank frame, demanding SPS+PPS+IDR;
  any failure is `Error::Unsupported`. `open_video` tries VA-API unless the request is software,
  then OpenH264; with VA the Automatic size cap is the hardware one (1440 lines). Struct layouts
  translated from the system headers and pinned by `struct_layouts_match_the_c_headers`.
- Tests: VA tests 3/3 in WSL (layout, NAL scan, clean refusal — WSL has no /dev/dri, so no real
  encode yet); engine 92/92 and workspace green in WSL under Xvfb; clippy clean; Windows engine
  97/97 with `--locked`. Cargo.lock gained one line (libloading, already resolved at 0.8.9).
- Still open: VA encode on a real device (WSL lacks a render node; no Linux VM found on this
  machine) — the guarded `encodes_or_refuses_cleanly` test runs it wherever a device exists,
  including CI machines with one. The `cpu` trace run still needs an idle screen (the bench
  player is fullscreen; commands are in crates/bench/scripts/live.py, recorders `opr-sw`, scene
  `rapidmotion`, trace env `OPR_TRACE`/`OPR_INTERVAL` from the `cpu` worktree build).
- Older-Linux (glibc) work remains blocked as before: `/var/tmp/opr-jammy` (418 MB) has no
  PipeWire headers, and 22.04 headers are too old for the pipewire bindings — that is why it stopped.

## Session 2026-12-17
- Recovered: Muse's uncommitted VA-API work, publication docs and tester checklist were intact and are
  committed as 0d08bbc (only `cargo fmt` added). The `cpu` worktree holds uncommitted trace code
  (OPR_TRACE / OPR_INTERVAL); its sweep was never run.
- Actions this month: OPR used about 24 Linux-ARM and 10 Windows-ARM minutes; net charge $0. Macs stay off
  push builds.
- Running in parallel, each in its own worktree under ~/.cache/opr-wt: `nvenc` (Linux NVENC, verified
  on the RTX 4060 through WSL), `ci` (failure history, caching, efficiency), `glibc` (Linux binary for
  glibc ≤ 2.35), plus codec-licensing research (docs/dev/research/codec-licensing.md).
- Done: Linux NVENC (`linux/nvenc.rs`, nv-codec-headers n11.1.5.3, layouts pinned by a C sizeof test).
  Encoded for real on the RTX 4060 through WSL at 640x360 and 1920x1080; ffmpeg decodes the 30-frame
  clip (luma PSNR ≈ 49 dB), slice QP follows the scheduler, IDR on demand. Order: VA-API → NVENC → OpenH264.
  Not run on a native Linux NVIDIA driver yet.
- Done: CI history classified (every failure of 2026-12-13 fixed since; run on 0d08bbc green); job
  timeouts, cache written only from main, docs-only pushes skip the build (main has no required checks).
- Codec research: docs/dev/research/codec-licensing.md. Hardware paths (VA-API, NVENC) use the system's
  licensed drivers; the open questions remain the bundled OpenH264 and AAC on Linux (owner decision).
- Done: Linux release linked against glibc 2.35 with cargo-zigbuild; CI fails if any symbol needs more.
  Loads and starts in an Ubuntu 22.04 root (jammy libs, PipeWire 0.3.48); recording there not tested.
  docs/dev/research/linux-glibc.md.
- Done: duplicated frames on the software path traced to WGC's minimum update interval. Live bench, `opr-sw`,
  `rapidmotion`, 30 fps, 144 Hz panel, 2 runs of 15 s per value (duplicated / missing / CPU % of a core):
  80% of a frame (old) 41,41 / 41,44 / 212,201; 50% 5,4 / 8,6 / 208,195; 10% 0,0 / 1,1 / 215,221;
  100% 5,3 / 30,30 / 189,171. Default now 10% (capture.rs); costs about 5% more CPU, for ~40 more real frames.
  Raw results: `~/.cache/opr-wt/cpu/bench-out/interval/`. The `cpu` worktree's trace code is no longer needed.
  Not measured: hardware encoder paths, 60 Hz panels, values below 10%.

- Published 2026-12-17: the repository is public; v0.1.0 is a GitHub pre-release (beta) with the Windows x64/arm64 and macOS
  arm64/x64 files and SHA256SUMS, tagged at c3d8d4a, built by release run 50109356676 (every job green, Linux built against
  glibc 2.35 and checked, not uploaded). Linux stays source-only until the codec decision is carried out.
- Interval on the hardware path (Media Foundation), `opr`, `rapidmotion`, 30 fps, 2 runs of 15 s: 80% of a frame duplicated 14, 19;
  10% duplicated 0, 1 at similar CPU. The 10% default holds on both paths; no adaptive interval.
- NVENC preset P7: no smaller files, 45% slower. Rejected.
- Smoke test of the published Windows x64 zip on the laptop (Ryzen, 144 Hz, HP camera, AMD mic array), fresh settings: record with
  defaults (3 s countdown), 3 sessions without restarting, one limited to 2 logical CPUs, a killed recording repaired at the next
  start, camera turned off and on while recording, microphone level equal to a simultaneous ffmpeg capture. Every file decodes
  in ffmpeg without errors (H.264 High 1080p, AAC 48 kHz). Not covered: dragging the camera, players other than ffmpeg,
  missing devices and permissions, other displays.
- Done (`next-dmabuf`, not merged): zero-copy Wayland capture. PipeWire offers DMA-BUF (with the modifiers VA-API can import) first and shared memory second; each frame is imported as a VA surface, converted BGRx to NV12 by VA-API VPP (BT.709, reduced range) and encoded with no CPU copy; the PipeWire buffer goes back after vaSyncSurface. Overlays, import/VPP failure or no DMA-BUF fall back to the CPU path (`name()` says why). Compile-checked and unit-tested in WSL only (no /dev/dri); never run against a real compositor or GPU.

## Session 2026-12-18 (v0.1.1)
- Linux codec flows checked in WSL (Ubuntu 24.04): Cisco OpenH264 download with hash check in about 1 s, offline start
  fails cleanly with a download error, no file left without a library, Settings switch (`openh264.off`) honoured,
  a truncated library rejected, system libopenh264 2.6.0 used when present. Not on a real Linux computer.
- Opus in MP4 decoded in Windows 11 Media Foundation, Edge, macOS 26.7 AVFoundation (read to PCM, not listened to) and
  ffmpeg; Windows 10, QuickTime/Safari playback and Firefox untested. X, LinkedIn and WhatsApp
  guides name only AAC; not tested (needs accounts). Optional system AAC not added (codec-licensing.md section 6).
- NVENC crash under WSL no longer reproduces after the WSL VM restarted; `nvidia-smi` crashed in the same bad session,
  so it is read as the WSL GPU stack, not OPR (inferred). The proposed version check (branch `nvenc-segfault`) is not merged.
- Flaky tests fixed at the cause: session tests wait for frames in the new file instead of fixed sleeps (macOS 2/40 → 0/40,
  Linux Xvfb 1/40 → 0/40 in CI loops); X11 tests run one X client at a time (WSL 9/60 → 0/100).

## Session 2026-12-18 (Windows validation on the laptop)
Laptop: Ryzen, 1920x1080 at 144 Hz, HP camera, AMD mic array, RTX 4060 plus AMD iGPU. Release exe built from the branch `windows-validation`.
No physical mouse, keyboard or device was touched; no device was disabled or unplugged.

Bug found and fixed: every recording leaked about 4 handles (idle handles after 10 recordings with camera and mic: 604, 608,
612, 610, 616, 620, 624, 628, 632, 637). One of them is an `\Device\MMCSS` handle per capture thread: `prioritize_thread`
never called `AvRevertMmThreadCharacteristics`. It now reverts when the thread ends (regression test
`crates/engine/tests/handles.rs`: 40 threads left 40 handles before the fix, 0 after). After the fix the File handles no longer grow.
Left: ALPC Port handles still grow by about 1.8 per recording (12 recordings); source not found, not caused by `prioritize_thread`,
private memory is flat, so it is slow (about 2 per recording). Next step: diff the ALPC ports by owner (COM, MF, WASAPI).

Physical (measured on this laptop, real display, camera, mic, GPU):
- 60 Hz panel: the display was switched to 1920x1080 at 60 Hz without CDS_UPDATEREGISTRY (modes offered: 60 and 144 Hz only)
  and restored in a `finally` block (verified 144 Hz afterwards). 10 s moving pattern, hardware path: 30 fps gave 333 frames,
  0 duplicated, longest gap 34 ms; 60 fps gave 664 frames (60.1 fps), 1 duplicated, longest gap 27 ms. Both decode in ffmpeg,
  stop took 0.02-0.04 s, CPU 0.11 / 0.21 s per second.
- 10 recordings of 8 s in one app session (camera and mic on): all decode, 242 frames each, longest gap 41 ms, stop 0.03-0.05 s,
  working set flat at 118-134 MB, private bytes flat at 84-91 MB, 15-16 threads. 30 recordings of 3 s without devices: all files
  present, private bytes flat at about 78 MB.
- Camera bubble dragged, resized (wheel), enlarged and restored while recording (messages posted to the window, not the real
  mouse): 25 s, 760 frames, decodes, bubble in the video matches the window within about 4 px, longest pts gap 49 ms, camera live.
  After enlarge and restore only the size is restored, not the centre (moved 16 px). The saved layout lags a drag by about 0.4 s.
- Limits (hardware path, 10 s, 30 fps, every run 333 frames, 0 duplicated, decodes, stop 0.02-0.03 s): no limit peak commit
  98.7 MB; commit cap 300 MB peak 100 MB; cap 150 MB peak 98 MB; 2 CPUs and 1 CPU peak 99-101 MB, CPU use 0.11-0.14 s per second.
  (Affinity itself was not read back.) The app needs about 98 MB of commit: at caps of 70 and 90 MB it starts, and dies when
  recording starts (exit 0xC0000409, no file, no message). Documented, not fixed.
- Software path (`session --software`, 1080p, 30 fps): unlimited 302 frames, 2 duplicated, CPU 1.74 s per second; 2 CPUs
  238 frames (23.6 fps), 66 duplicated; 1 CPU 183 frames (18.1 fps), 122 duplicated; 300 MB cap 301 frames, 4 duplicated;
  150 MB cap: clean error "Could not initialize H.264 encoder (0x8007000E)", exit 1, no file. All finished files decode.
  Peak memory figures of these runs are not consistent between runs; treat them as rough.

Simulated or read from the code (not physical):
- Camera or microphone unplugged: the engine tests `an_unplugged_camera_disappears_from_the_picture_and_returns`,
  `a_lost_microphone_becomes_silence_and_returns`, `a_lost_camera_hides_the_picture_and_comes_back_by_itself` use a fake source that
  fails. New: `a_microphone_that_stays_lost_does_not_stop_the_file_from_ending_cleanly` (reopened every second, stop under 2 s,
  audio and video equal the recorded time within 0.2 s). It passed at once: no bug. Real unplugging is unverified; a hung
  Media Foundation open while closing the camera could block the stop (not tested).
- Hardware encoder failure: `open_video` tries the GPU path (including a real test frame) and falls back to Media Foundation's CPU
  encoder with no message when it fails for any reason except a closed source or permission denied. The CPU path is covered
  by 11 `video::tests`, and a driver reset mid-recording by session tests (warning in the toolbar, continues in `name (2).mp4`).
  Not covered: the decision branch itself (no way to force a GPU failure), and the app never shows which encoder it uses.
  A real failing GPU driver is unverified.

## Session 2026-12-18 (production pass, v0.1.2)
- Whole-codebase audit with one owner per area; coverage, before and after figures and what was left: docs/dev/research/audit-2026-12.md.
- Fixed: ALPC port per capture-support check, abort when memory runs out at recording start (now an error message), bubble
  restore position, partial OpenH264 file on a failed install. The encoder fallback reason is shown in Settings, About.
- opr.exe 11.25 to 10.61 MB. New real-recording tests check that quality, resolution, frame rate and sound bitrate reach the file.
- Published as a pre-release on 2026-12-18 with six downloads; v0.1.0 and the v0.1.1 draft untouched at the time (the draft was deleted on 2026-12-19, see below).
- Afterwards measured and dropped, nothing merged (Windows numbers on the laptop, Linux in WSL/Xvfb):
  - PGO: `opr.exe` recording 25 s scrolling at 1080p30, hardware path, 6 runs each: CPU 0.0609 ± 0.0057 s per recorded
    second plain, 0.0610 ± 0.0062 with PGO; start 0.59 vs 0.58 s (noise); exe +0.3 %. Not measured: the software encoder path.
  - Frame copies: Windows 1080p CPU path 3 allocations / 9.2 KB per frame, GPU path 1 / 7 KB; reusing the MF input sample
    stayed within noise. NVENC (WSL) 3 allocations / 101 KB per frame, about 0.1 % of CPU. VA-API not measured (no /dev/dri).
  - X11 `source_rect`: 0.5 ms (window) and 1.4 ms (display) per call with a new connection, 0.2 / 0.8 ms reused; called only
    at pick, stage refresh and record start, so not worth a shared connection. macOS display cache not measurable here.
  - Size: no cut in our control; the largest parts are std, slint and its font and image stack.
- The offline harness's `--encoder nvidia` fails with 0x8000FFFF unless the test exe exports `NvOptimusEnablement`
  (docs/dev/research/windows.md section 1); expected, not a product bug.

## Session 2026-12-18 (next engine, branch `next-engine`, not released)
Work on a development branch; main and the v0.1.0/v0.1.1/v0.1.2 releases and tags are unchanged.
- VA-API (Intel/AMD): the picture parameter set keeps one QP and each slice carries the frame's QP as `slice_qp_delta`, so per-frame
  quality reaches the file. Checked in WSL before WSL broke; not on a real Intel GPU.
- Automatic quality on a hardware encoder records at the screen's own size (up to 4096 on the long side) instead of 1440 lines.
- Scheduler: screen and camera changes are kept apart, so a moving camera no longer makes the screen look busy.
- Instant trim (`mp4::trim`): cuts without re-encoding from the first key frame at or after the start (nothing before the chosen start is kept in any track; audio keeps the decoder lead-in, at most about 0.1 s, between the chosen start and the key frame; since 2026-12-21 nothing after the chosen end either),
  keeps audio priming; a "Cut" button on the result screen saves "<name> (cut).mp4" next to the recording. Layout not checked by eye.
- Optional separate tracks: Settings switch "Separate tracks for microphone and system audio" (off). The mixed track stays first and
  enabled; microphone and system audio follow as disabled alternates. Real WGC recording: 3 AAC streams, all decode. AAC CPU
  1.0 / 2.2 / 3.3 % of one core for 1 / 2 / 3 tracks. Linux (Opus) with 3 tracks not run.
- Capture-time timestamps (branch `next-ts`, not merged): real laptop, WGC + AMD, bench `avsync` 60 s at 30 fps, 4 runs each,
  interleaved. A/V offset median the same (base 16.0/5.9/15.8/15.8 ms, new 16.0/6.0/15.9/15.6), drift the same; only the pts-vs-shown
  jitter p95 fell (2.7-6.1 to 2.4-2.8 ms), while frame intervals became uneven (as low as 10 ms vs 17 ms). Tick stamps kept.
  Open: the A/V offset is either about 6 or about 16 ms per run in both builds; cause unknown. If revived, 9ca372b needs a separate
  `last_tick` for the guard and a minimum frame gap.
- Windows: the encoder self-test now checks that a QP16 and a QP40 key frame differ in size; an encoder that ignores the quantiser
  uses the quality scale. AMD Radeon 780M AMF: 2,219,417 vs 529,911 bytes, so it honours QP. Intel QSV and NVIDIA not available here.
- Chroma is sited like H.264 type 0 (on the even column, 1-2-1 horizontal) on the GPU and CPU paths, matching what the streams
  already declare, so colour no longer sits half a pixel off. CPU cost (laptop, synthetic 1080p, one thread): `bgra_to_nv12` 0.6-0.8 ms
  before, 2.05 ms min / 2.11 median now (first version 3.6). The chroma row now has SSE2 and AVX2 kernels (`pmaddwd` on 16-bit vertical sums, picked at run time, bit-identical to the portable row, which stays for other targets and row tails): `bgra_to_nv12` 0.86 ms min (1.78-2.02 before), chroma alone 0.44 ms (about 1.39); SSE2 only 1.19-1.29 ms. aarch64 NEON not written (no hardware here).
- Durability: while recording, the MP4 writer forces its fragments to the disk every 10 s of video (`fsync`), so a power cut
  is not left to the system's own write-back delay. Unit test counts the syncs. Cost of the sync on a slow USB disk or HDD not measured;
  the 256-packet writer queue absorbs the stall.
- Instant replay (Settings, off by default; not on Wayland): keeps only an index (offset, size, time, key flag) of the last 30 s already written to the recording file, and
  saves them on Ctrl+Alt+S as "Replay <date>.mp4" while the recording goes on. A real WGC+AMD recording saved a clip that decodes.
  A clip starts on a key frame, so it can be longer than 30 s by one key-frame group (up to about 31 s more on a still screen). The app switch and shortcut were not driven end to end.
  Synthetic packets, debug build, 60 s at 25 fps, 30 s window: at 8 MB/s the old in-memory ring hit its cap (held 16 s of 30 s, peak working set
  145 MiB); the index holds the full window at 30 MiB peak (clip+save 215 ms to 283 ms, warm page cache). At 2.5 MB/s: 93 MiB to 17.5 MiB, save 142 ms to 94 ms.
  The clip ends at the last flushed frame (up to about 1 s behind live). Not run on a physical GPU.
- Linux NVENC long-term references (same `refs.rs` as Windows) and a -6 quantiser delta over the camera rectangle while the scheduler has raised the QP
  (NVENC `qpDeltaMap`; VA-API `VAEncMiscParameterTypeROI` only if the driver reports `VAConfigAttribEncROI`). Measured on the RTX 4060 through WSL (physical
  NVIDIA hardware via the WSL driver, not a native Linux desktop; debug build, synthetic 1080p, one run): returns A B A B 3 662 278 -> 10 258 bytes, file
  6 092 324 -> 2 342 858 (-61.5 %), 180/180 frames decode in ffmpeg, also with QP changing between mark and use; camera PSNR 26.62 -> 31.73 dB at QP 36 with
  the control region unchanged, but 82 635 -> 444 616 bytes on a noisy camera. VA-API ROI is compiled and layout-tested only (no /dev/dri in WSL). Not done:
  native Linux NVENC, real content, tuning of -6, Windows MFT (ignores ROI, section 9.2). Numbers: docs/dev/research/compression.md section 10.1.
- Research: docs/dev/research/native-pipelines.md ranks the native zero-copy work: wake the video thread from capture events first,
  then compose from the WGC surface, Wayland damage, macOS NV12 and IOSurface, Linux DMA-BUF. D3D12 video and Vulkan Video not now.
- Echo reduction (Windows, off by default, Settings → "Reduce echo from the speakers"): the microphone stream asks for the Communications category (no RAW mode) and, where Windows 11 offers it, points the echo reference at the default output. A stream that refuses falls back to plain recording. Measured on the laptop: the properties are accepted and the echo control exists. How much echo it removes is NOT measured; the reference does not follow a later change of default output. Linux and macOS ignore the setting.
- Polling cost measured (Windows GPU path, first display, 60 fps, mostly static screen, % of one core over 30 s, alternated runs): POLLS=8 (today) 3.28, 4.01, 4.74, 3.12, 3.70; POLLS=1 3.07, 2.45, 4.22, 3.91. The gap (about 0.4 points) is inside the run-to-run spread, so the event-driven wake (native-pipelines step 1) is parked until a measurement shows a gain; its other benefit is up to step/8 of latency, which does not move timestamps.
- A/V offset bimodality (about 6 or 16 ms, 15 runs: 3 low, 12 high): the whole 10 ms step is on the audio side, already present in the WASAPI loopback packet timestamps against the render stream's audible time; video delay stayed 9.8 to 11.0 ms in every run, and the mixer, AAC priming and writer add under 0.3 ms. Not an engine bug; which Windows clock is right needs a physical reference (microphone at the speaker). Untested alternative: the loopback device position instead of its QPC timestamp.
- WGC capture reads the pool surface in place (next-pool, merged): copy 1 of each frame is gone when the surface can be sampled (BindFlags 0x28 here), with the copy kept as fallback; 4 pool buffers instead of 3. CPU at 60 fps on the AMD 780M laptop (% of one core, 30 s): static screen 3.49 vs 3.50 (5 runs each, no change); moving full-screen content 6.07 vs 5.17 (3 runs each). Not measured at 4K or on a discrete GPU.
- Camera region QP on Windows (next-roi, docs only): the AMD 780M H.264 MFT accepts CODECAPI_AVEncVideoROIEnabled and the per-sample ROI_AREA, but output was byte-identical for QPDelta -25 to +25 at QP 34 and 42 (physical hardware). Not implemented on AMD. Untested: Intel, other AMD drivers.
- Camera region QP on Windows, NVIDIA (next-roi2): the RTX 4060 H.264 MFT honours ROI when `ROIEnabled` is set before `SetOutputType` (QP 34, delta -6: 538 164 -> 734 808 bytes, inside +5.6 dB, outside +0.06 dB; physical hardware, synthetic content). Implemented in `windows/video/encode.rs` for NVIDIA H.264 only, delta -6, only while the QP is raised (Linux rule). Not measured on a real camera or on Intel; the product does not export `NvOptimusEnablement`, so this laptop still records through the AMD MFT. Numbers: docs/dev/research/compression.md section 9.2.
- Opt-in pointer log (next-pointer, merged): Settings switch, off by default; writes <stem>.pointer.csv (t_ms media time, size/move/left_down/... rows, output-video pixels after crop and scale), only on change, flushed every 3 s; Cut trims it, starting with the size and position at the cut; rename and delete follow it. Windows checked live with SetCursorPos (moves only; clicks by unit test). X11 compiled and unit-tested in WSL, not run against an X server; macOS unbuilt locally. Base for click zoom (next).
- Wayland keeps the screen choice between runs: the portal's restore token (persist mode Application) is kept
  in the settings folder (`portal-token`, mode 600; any program of the same user can read it, as OBS keeps its
  own). The source list then offers "What you shared last time" and "Choose again in the system dialog".
  Unit-tested (file kept, read back, removed when the portal keeps nothing); not yet run on a Wayland desktop.
- AV1 (opt-in, Windows GPU path), merged from next-av1. Settings shows "Smaller files with AV1" only when the display's adapter has a hardware AV1 MFT; H.264 stays the default. MP4 gets `av01`/`av1C`; finish, recover, trim and replay accept it. If the AV1 encoder does not start, the GPU path records H.264 on the same chip. Measured on the AMD 780M only (physical): offline scenes 30-60 % fewer bytes at equal or better SSIM-edge (browserscroll 1437 → 651 kbit/s, slides 187 → 107); a live 20 s `testsrc2` recording was the same size (15.8 vs 15.9 MB); whole-process CPU 6.7 vs 8.5 % of a core on moving content. The AMD encoder codes 1080 rows as 1082; the MP4 now gives the coded size from the sequence header and a `clap` box that crops the two rows, and ffmpeg (2025-06 build) decodes 1920x1080. Players that ignore `clap` still show the two rows (not checked: Windows Media Player, browsers). NVIDIA and Intel untested.
- The C: drive filled up during the work; only this project's stale build folders were deleted. WSL stopped starting for a while
  and recovered by itself.
- Click zoom (opt-in, Settings "Zoom in where you click", off by default): a left press zooms to half the width around the click over about 150 ms, the view follows the pointer with a 20 % margin, and 3 s without moving zooms back out (`zoom.rs`, 5 unit tests). The Windows GPU compositor crops the view and scales it to the output (WARP test). The CPU path, Linux and macOS ignore it; Wayland gives no pointer. The pointer log keeps unzoomed positions. Not checked by eye in a live recording.
- Wayland global shortcuts (opt-in, Settings "Ask the desktop for global shortcuts", shown only on the portal): asks the GlobalShortcuts portal (ashpd `global_shortcuts`) to bind start, pause and camera with the user's keys as preferred triggers (`hotkeys::xdg_trigger`, unit-tested); the desktop may show a dialog and choose other keys, and the start key it reports shows under the record button. Asked once per run; presses count only while the switch is on. Keys rebound later in the desktop's settings are not reported back. Compiled and clippy-clean on Linux (WSL); not run on a real Wayland desktop. Click-zoom CI run 50312698719 passed on Windows, Linux and macOS.
- Camera noise reduction (temporal, per pixel, on the camera picture before the shape): code from next-cam, `CameraRenderer::set_denoise`, off by default and not in Settings. On synthetic clips with OpenH264 at a fixed QP it cut bytes 36-96 % at QP 16-26 when the picture is near the camera's size, but at the usual bubble size it was within about +-8 % at QP 22-30 (compression.md 9.1). Real webcam noise and hardware encoders not measured; switch it on only after that.
- Separate camera file (opt-in, Settings "Save the camera to its own file"): the camera goes to `<recording>.camera.mp4` at its own size on its own thread (`session::record_camera`, `camera::CameraFeed`) instead of into the picture; same clock as the screen, so the files line up. Encoder: Media Foundation CPU on Windows, VA-API, NVENC, then OpenH264 on Linux, VideoToolbox on macOS. Deleting or renaming a recording takes the camera file along. Session test with a fake camera passed on Windows; Linux clippy-clean. Not run with a real camera. Hardened later the same day (simulated with a fake camera and encoder, 3 unit tests): free space is checked every 5 s and below 200 MiB the camera file ends complete with a warning while the screen goes on; a camera that sends nothing for 3 s gives one warning per gap, the file stays open on its last picture and continues when pictures return; an encoder error ends only the camera file, completed; Stop waits at most 10 s for the camera thread, then warns that the file may be incomplete (unit test with a hung thread). An unplugged camera is reopened by the platform camera: Windows retries every 1 s, Linux now retries the same /dev/video node every 0.5 s (new; WSL unit test only, no physical unplug run), macOS checks the camera is still connected every 0.5 s and opens it again when it returns (compile-checked in CI, not run on a Mac; a camera taken by another app while still connected is not restarted). A camera that returns in another size is fitted into the first size. The replay buffer holds the screen only. The camera file is not listed in `Recording.files` (that list is the screen's parts); the app finds it by name.
- Camera bytes (`examples/camsize`, **synthetic** 1080p desktop + 720p noisy NV12 camera, 10 s, extrapolated to a minute; **the Windows software H.264 MFT**, not the AMD hardware encoder; no real webcam noise): the camera's own file cost 5973 KB/min at record 60 / camera 30 against 3028 at record 30, because the scheduler's cap scaled with the recording rate while the camera delivers 30 pictures a second. `Scheduler::camera_file` budgets it for at most 30 fps: 5973 to 3028 KB/min, SSIM Y against the noise-free picture 0.976 to 0.977. NV12 pictures of the file's size are copied into the canvas instead of going NV12 to BGRA to NV12 (**physical CPU**, 1280x720: 15.2 ms plus 0.45 ms down to about 0.25 ms a picture). Not changed: frames are already gated by `Latest` (301 frames for 300 pictures at 30 on 60 and 60 on 30), the overlay costs +1.4 to 1.9 MB/min over screen-only but sensor noise is a small part (2704 to 2597 KB/min with the denoise on, so adaptive denoise was not built), and a lower QP for camera-only ticks is left to region quality.
- Per-frame change information (the brief's §2 contract): `VideoPath::update` returns `Option<Change>` (None = no new picture, else the changed share of the area), and the scheduler takes the screen change and the camera flag apart; a small change (under 1/64 of the area) keeps the base QP even while the scheduler sees heavy change. Producers: WGC asks for dirty regions (`ReportOnly`), PipeWire asks for `SPA_META_VideoDamage` (above 16 rectangles it keeps the bounding box; buffers flagged CORRUPTED, which KWin sends for pointer-only updates, are skipped), X11 uses XDamage as before; macOS reports the whole picture (the unit of ScreenCaptureKit's dirty rectangles is undocumented). The pointer is drawn by the system into the picture, so its moves arrive as small regions and need no channel of their own. Consumers: the scheduler's QP and frame choice, the Windows copy path (copies only the changed boxes) and the CPU converter (`Canvas::set_screen` converts only the changed rows/boxes). Both stateful copies redo the whole picture every 5 s, so a region a compositor forgot to report is repaired within 5 s; the reported change is unaffected, so quality does not pulse. Measured (physical laptop, Windows CPU path, a test window, mostly still): `update()` median 7.85 / 8.11 ms before, 0.39 / 0.40 ms after; change area median 0.0016-0.0023 of the picture. The portal path also copies only the damaged boxes out of each PipeWire buffer: the damage the reader just took plus the new damage, because the buffer it writes into holds an older picture; a gap in the buffer header's `seq`, a skipped buffer, missing or empty damage, a moved area or a size change copy the whole picture, and so does a refresh every 5 s. Simulated 1080p (no compositor): whole copy 0.733 ms, small-damage copy 0.007 ms. PipeWire damage is unit-tested only, not run on a Wayland desktop.
- Colour metadata: every H.264 SPS passes through `mp4::sps::bt709` in the muxer, which adds or corrects the VUI colour fields (BT.709, limited range) and keeps the others; an SPS that already says so, or that it cannot parse, is left byte-identical. Covers OpenH264, VA-API, NVENC, Media Foundation and VideoToolbox. Checked with ffmpeg `trace_headers` on muxed output; no end-to-end test from each real encoder.
- Long-term references (Windows Media Foundation H.264, `refs.rs`, `video/thumb.rs`, `Encoder::retain`; physical hardware, synthetic A/B/A/B slides at 1080p with a changing 64x64 block, real Scheduler): both hardware MFTs report support. AMD 780M 5,699,660 to 4,189,863 bytes (-26 %), NVIDIA 4060 5,728,230 to 2,513,347 (-56 %, test executable exporting `NvOptimusEnablement`; the product cannot open NVENC through Media Foundation on this laptop while the AMD GPU drives the display). All streams decode in ffmpeg. AMD drops the other kept frames whenever one is used (measured), a key frame resets all. Thumbnail 1.4 ms (AMD) / 2.9 ms (NVIDIA) per look, only on big changes. Any LTR call that fails switches it off for the recording with one message. CPU/software MFT, NVENC-direct, VA-API and VideoToolbox not done; real screen content not measured. Numbers in compression.md section 10.
- Quality fixes from an independent review (synthetic scenes, physical AMD 780M and NVIDIA 4060, 2026-12-19): High and Custom now record at the screen's own size on a hardware encoder (software keeps the 1080-line cap; `output_size`, unit-tested), so 4K High is no longer blurrier than Automatic. Encoder effort (`QualityVsSpeed`) is set on AMD and NVIDIA at any size, not only up to 1080p60: measured at 1440p60, 2160p30 and 2160p60 it cut browserscroll bytes 4.6-13.6 % at equal or higher edge-SSIM (all 18 cells) and stayed inside the frame interval on NVIDIA (at most 2.8 ms) and on AMD (6-16 ms; 2160p60 static content is 15-16 ms with or without effort, a limit of the encoder). The software encoder keeps the 1080p60 limit. Automatic's quantiser at 2160 (2.1-6.4x the bytes of 1080) was tried at +2/+4/+6: it only trades 10-17 % bytes per 2 QP for 0.001-0.005 SSIM, so no change (compression.md section 11). Offline test now takes `OPR_OFFLINE_SIZE/FPS/CHEAPER`; NVIDIA runs need a test exe exporting `NvOptimusEnablement`. Timings are from a debug build, one run per cell; Intel not measured.
- Automatic at 2160 on a 200 % display (physical AMD 780M and NVIDIA 4060, synthetic scenes, debug build, one run per cell): compared at the viewed size (`opr-bench metric --view`, both pictures box-downsized to 1080), a 2160 encode at base QP +6 scores at or above a 1080 encode on every scene on both GPUs (edge-SSIM and edge-PSNR) and cuts bytes 21-56 % against +0. Applied: `Scheduler::viewed_at`, +6 on Automatic when the display scale is at least 2.0 (Windows hardware H.264 at the screen's own size, `VideoPath::display_scale`); unit-tested. Cost: if the 2160 picture is seen at its own pixels, edge-SSIM drops up to .0065 (.0197 on rapidmotion). Encoder adaptive quantisation (AdaptiveMode, ScenarioInfo, ROIEnabled via CODECAPI) at 2160: no useful change in bytes or SSIM on either GPU, nothing adopted; ROI rectangles of our own not tried. Live capture on a real 200 % display, Intel and release builds not measured (compression.md 11.1, 11.2).
- Review against the whole next-engine brief (what is still open, not just what was added):
  - §1 correctness: VA-API QP and the QP self-test are done but unverified on Intel/NVIDIA hardware; native capture timestamps were measured and parked (`next-ts`); region quality for faces is not implemented (AMD ROI had no effect; NVENC's `qpDeltaMap` is unused).
  - §2 information: change, dirty regions and the screen/camera split are done. Move/scroll detection is not (OpenH264's screen-content mode does its own; hardware encoders get none). GPU buffer ownership is still per platform; adaptive reference retention (long-term references) is not implemented on any encoder.
  - §3 native pipelines: Windows reads the WGC surface in place; Linux DMA-BUF import, macOS IOSurface/NV12, D3D12 and Vulkan Video are not done. The event-driven wake is parked by measurement.
  - §4 compression: HEVC and HDR are not done; AV1 is Windows-only and opt-in; hardware-aware frame rate is not done.
  - §5 features: echo reduction is Windows-only; restore token, global shortcuts and PipeWire damage are not run on a real desktop.
- CI: one Windows run (50301465319, at 7b70c19) hung in four Media Foundation tests for 43 min and was cancelled; the re-run on 0dcef68, same encoder code, passed (Windows 4 min). Intermittent, cause not found. If it returns, look for a Media Foundation call waiting on a hosted runner without a GPU.
- aarch64 NEON chroma row (`color.rs`, `arm::chroma`): 8 pixels per step, `vld4` deinterleave, 16-bit vertical sums, widening multiply-accumulate and a rounding narrow, same arithmetic as the portable row; no run-time detection (NEON is baseline); the tail goes through the same `finish` as the x86 kernels. The luma row needed nothing: it is the `yuv` crate, which already has NEON. Compile-checked only (clippy -D warnings clean for aarch64-apple-darwin and aarch64-unknown-linux-gnu; the Linux target through a scratch crate including `color.rs`, because the engine's PipeWire build script needs pkg-config); tests run in CI on Apple silicon (`chroma_row_matches_the_portable_row` already runs the dispatched row there); no speed measured, no aarch64 hardware or qemu here. Other x86-only hot loops: none found in `crates/engine` (the only other x86 mention is a library name in `h264lib.rs`).
- macOS zero-copy capture (`platform/macos/surface.rs`): when the capture size equals the output size, ScreenCaptureKit delivers 420v video-range NV12 tagged BT.709 (the format the VideoToolbox session is created for) and a frame without layers goes to `VTCompressionSession` as the capture surface, no copy; frames with layers copy the planes once into an encoder pool buffer and blend only the part each layer covers (`soft::blend_planes`, no BGRA conversion; changed 2026-12-19, see that session). Scaled or letterboxed captures, odd sizes and a first picture that does not arrive within 2 s keep the BGRA path; queue depth 6 (encoder 3 in flight + newest kept + one filling + slack). No Metal in this pass. CPU saving: not measured (no Mac here); reasoned estimate: no layers drops the BGRA-to-NV12 conversion, the capture copy and the pool copy (about 3 full-frame passes, the conversion the largest, 0.86 ms min at 1080p on the x86 test machine, synthetic), layers drop the conversion and the capture copy. Compile-checked with clippy -D warnings for aarch64 and x86_64 apple-darwin; the route, queue depth and size rules and the strided plane copy have unit tests (Windows, synthetic); the real stream is untested until a Mac runs it.

## Session 2026-12-19 (branch model and second independent pass, on `dev`)
- Branches: only `main` and `dev` stay. `dev` is next-engine plus the NVENC driver-version check. Every other branch was checked for
  ancestry and patch equivalence, then deleted; unmerged work is kept as local tags `archive/*` (cpu, fix-flaky-tests, linux-audio,
  next-cam, next-hevc, next-neon, next-ts, next-wake, next-win, nvenc-segfault, nvenc-p7-preset), not pushed. Release tags untouched.
- GitHub: `main` takes pull requests only, with the five CI checks required; `dev` cannot be force-pushed or deleted; merged branches
  are deleted automatically. CI runs on pushes to both. Dependabot targets `dev`. Toolchain pinned (rust-toolchain.toml, 1.99.1);
  pre-push hook in .githooks; CONTRIBUTING, SECURITY, CHANGELOG, issue templates; release and rollback steps in PUBLISHING.md 6.
- Scheduler: QP could reach 52 (base 24 + 6 for a high-DPI screen + 18 + 4); now clamped at 51. The high-DPI step (+6) now applies
  only to frames in change, so a screen at rest is refined at the base QP and plays back sharp at full size. Regression test
  `a_high_dpi_screen_never_exceeds_qp_51_and_is_sharp_at_full_size_at_rest`. Effect on file size not measured yet: typing on a
  200 % screen now encodes at 24 instead of 30, and one refine frame at 24 follows each motion.
- Running in parallel, each on its own branch from `dev`: dependency updates (PR #2 ported), Windows camera file on the hardware
  encoder, root causes of the four CI failures, UI redesign with real screenshots, README rebuild. All are merged into `dev`
  and their branches deleted; the README shows two real captures from `docs/media/ui` (no toolbar or camera capture exists yet).
- Diagnostics: the encoder name shown during a recording was set once at the start; a DMA-BUF path that fell back to memory still
  showed the GPU name. The session now refreshes it once a second (test `the_reported_backend_follows_a_fallback_during_the_recording`).
- DMA-BUF fallback: switching to memory capture opened a new CPU path with an empty canvas and encoded it at once, so the file showed
  blank (green/black) frames until the first memory frame arrived. A CPU path now encodes nothing until its capture lends a picture,
  so the last GPU frame stays on screen (test `nothing_is_encoded_before_the_capture_lends_its_first_picture`). Linux lib tests pass
  in WSL (191, on stable 1.100.1: a concurrent rustup install broke the pinned 1.99.1 there; CI uses the pin). Not tried on a real
  Wayland session.

- Size cap per codec: H.264 stays at 4096 px on the long side, AV1 goes to 8192. Physical, offline harness on this laptop's AMD
  encoder: H.264 4096x2304 works, 5120x1440 is refused (0xC00D36B4); AV1 1920x1080, 5120x1440 and 7680x2160 open and encode. This
  laptop's RTX 4060 MF encoder fails to start at any size here (0x8000FFFF); cause not investigated. Test
  `av1_keeps_screens_larger_than_the_h264_limit`.
- Windows camera file: encoded on the hardware H.264 encoder when one opens, else software; the status names its encoder and the
  reason for a fallback. Physical dark/bright test on the AMD GPU.
- Dependencies: Dependabot PR #2 ported (resvg 0.51, windows 0.101, zune-jpeg 0.5, sha2 0.11, libloading 0.9, dirs 7) with the API fixes.
- Seen once: the two Windows microphone tests failed with a 6.0 ms gap between blocks (bound 5 ms) while four builds ran at once;
  they pass alone. Not yet known whether a loaded machine drops samples or only stamps late.
- Wayland DMA-BUF with overlays: the recording stays on the GPU. Each layer's part of the converted surface is read with
  vaGetImage, blended in memory with the same code as the CPU path and written back with vaPutImage; any VA error still moves
  the recording to the memory path with the reason. Before, any overlay moved it to the memory path for good. Test
  `blending_into_a_patch_matches_the_whole_picture` (500 random layers, edges included; fails without the left margin).
  Not run on a VA-API device: WSL and the CI runners have none.
- macOS with overlays (`platform/macos/surface.rs`): the capture picture is copied once into a VideoToolbox pool buffer and each layer is blended only over its own patch (`soft::blend_planes`, the same `patch`/`blend_part` the Wayland path uses), then encoded as a surface. Before: a full copy into the CPU canvas, then a second full copy into a pool buffer. One full-frame pass less per frame with overlays; not measured (no Mac). Checked: the strided-plane blend equals the whole-picture blend on 500 random layers (test `blending_into_padded_planes_matches_the_whole_picture`, padding untouched); macOS clippy -D warnings (aarch64); Linux and Windows suites pass. The real stream is untested until a Mac runs it. Metal composition not attempted.
- "Damage is a scalar" (`video::Change { area }`): kept as is, by decision. The rectangles are already used where they save work: Windows capture, X11 XDamage, the portal's damage-only copy and `Canvas::set_screen` convert or copy only the changed boxes. Past capture, every consumer (the scheduler's QP and "small change" rule, `refs` for long-term references, NVENC's scene hook) only asks how much changed. Unchanged macroblocks are coded as skips by every encoder already, so a per-rectangle QP map has no measured gain to aim at. Revisit if a consumer needs where (e.g. a skip map for a software encoder). Known gap: macOS reports every frame as `Change::WHOLE` (`surface.rs`, `screen.rs:371`), so typing on a Mac never counts as small. ScreenCaptureKit's `dirtyRects` are said to be in pixels (a 2022 header note, not Apple's docs); wiring them in needs a Mac to check the unit.
- "MF hang" in the Windows test run was not Media Foundation: a cdb stack of the hung test showed `GraphicsCaptureSession::Close` waiting forever in `ServerCaptureSessionCore::StopCapture` (an ALPC call to the capture service), from `Capture::drop` after a captured window was resized and closed. In the app that would stall the video thread (the MP4 is still finished, since the writer ends on VideoEnd first) and keep the capture and encoder alive; on a driver-reset reopen it would stop the recording's video. Fix: Close runs on a helper thread with a 2 s wait (`video/capture.rs`). Not reproduced on demand: 8 loaded runs of the Windows video module and 60 rounds of the new test `the_capture_of_a_closed_window_is_let_go_in_time` all passed before the fix, so the fix rests on the one captured stack. Rattle (anthropics/rattle) was looked at and not adopted: x86-64 Linux with AVX2 only, Bazel, 32 GiB RAM, research preview; ideas noted for tests (a random dirty-rect oracle for `soft.rs`, one plain-formula oracle for the SIMD chroma rows).

## Formal checks (Kani pilot, merged into dev; decision: keep as a local tool, no CI job)

Kani 0.68 (bounded model checker; install: `cargo install --locked kani-verifier && cargo kani setup`, about 10 s to build plus 485 MB in `~/.kani`, Linux/macOS only, no Cargo.toml dependency). Run one proof with `cargo kani -p opr-engine --harness <name>`, all with `cargo kani -p opr-engine`; the harnesses sit next to the code in `#[cfg(kani)] mod proofs`. Results (WSL, bounds are assumptions, not proofs beyond them): `frame::intersect_lies_inside_both_rectangles` (any two Rects, 1.4 s); `schedule::quantiser_never_exceeds_51` (any Quality, 1920x1080@30, any debt and change, 6 s); `soft::patch_is_even_inside_the_picture_and_covers_the_layer` (even picture up to i32::MAX, layer image up to 3x3, 3 s); `video::output_size_is_even_never_enlarged_and_within_the_codec_limit` (source sides 1..=16384, any Quality/Resolution/codec/software flag, 72 s); `video::merge_keeps_the_area_in_range` (0.1 s); `video::change_area_is_finite_and_within_the_picture` (0 to 2 rects, 10 s). It found one real bug at once: `Rect::intersect` overflowed `i32` for rects as wide as the coordinate range (panic in debug, wrap in release); fixed with `abs_diff` and a regression test. Dropped as too heavy for CBMC without rewriting product code: `soft::blend` row loops (timed out at 6 to 8 min even with a 4x4 canvas) and `mp4::rescale` (u128 division, 8 min); `rescale` already widens to u128, so it cannot overflow. No CI job: the proofs are for local use when touching that arithmetic.

## Next
1. Owner decisions: code signing (Windows) and an Apple developer certificate.
2. dev: finish the corrective work below (regressions first, then the native pipelines); no merge to main until the regressions are fixed and measured. Run PipeWire damage and the camera file on real hardware.

3. The "Never verified" list, on real computers.

## Corrective direction (from 2026-12-18; next-engine frozen for new features)
An outside review of next-engine at 0b24138 found regressions; the review file is not in the repo, so its points were checked against the code at baedac2.
Confirmed in code: High (and Custom) stop at 2160 lines while hardware Automatic records at native size, so High is blurrier on 5K/6K screens; the Windows encoder's speed/quality setting is skipped above a fixed 1920x1080x60 pixel rate; the bitrate cap grows linearly with pixels and the base QP is the same at every resolution and DPI. The camera size and macOS copy regressions are being measured.
Status at 2026-12-19 (all merged into next-engine; numbers in docs/dev/research/compression.md, synthetic unless marked physical):
- High blurrier than Automatic: fixed (High/Custom on hardware record at native size, up to 4096 px).
- Encoder effort skipped at high resolution: fixed (applied whenever a GPU encodes); -4.6 to -13.6 % bytes at higher SSIM.
- 4K / high-DPI bitrate: Automatic on Windows hardware H.264 adds 6 QP when the monitor scale is 2 or more (`Scheduler::viewed_at`); physical AMD 780M and RTX 4060, synthetic scenes: -21 to -56 % bytes, edge-SSIM and PSNR at or above a 1080 downscale (compression.md 11). Now also applied, unmeasured: macOS (the display's scale for displays, regions and windows, SurfacePath and the CPU path), Linux X11 (Xft.dpi), and the Windows CPU path, all through `video::seen_scale` (only a picture at the source's own pixels). Wayland's portal gives no scale, so it stays 1.0. Open: a real Retina, X11 HiDPI and 200 % capture, ROI for text.
- Camera recordings larger: camera file 5973 -> 3028 KB/min, NV12 lent without conversion (0.25 ms instead of 15.2 ms per frame). Temporal denoise not built (measured 3-4 % saving). YUY2 cameras of the file's size now go straight to BT.709 NV12 too (0.76 ms instead of 6.2 ms for the BGRA detour plus its second conversion, 720p, release, this PC; 601->709 matrix applied).
- macOS copies: zero-copy SurfacePath merged, compile-checked only; no Mac to measure.
- Merged also: replay index on disk (next-ondisk), PipeWire DMA-BUF into VA-API (next-dmabuf, untested on hardware), NVENC long-term references and camera-region QP (next-nvltr; corrected 2026-12-23: the -61.5 % is the long-term references on repeated synthetic slides, not the camera; the camera delta made its noisy synthetic file 5.4 times larger, compression.md 10.1), live zoom check (next-zoom: the GPU path crops the native surface and samples once, no fix needed), allocation and duplication cleanup (next-lean).
- Camera-region QP on Windows NVIDIA hardware H.264 (next-roi2, merged): -6 over the camera while the quantiser is raised; NVIDIA has no dirty-rect support (E_NOTIMPL), AMD ignores ROI. Open: hybrid laptops encode on the AMD/Intel GPU (no `NvOptimusEnablement` export), so they do not get it.
- Parked with partial edits, not merged: next-hevc, next-wake.
- CI: all five jobs green at 55b731a. The stale-pixel flake (`cpu_path_leaves_no_stale_pixels_when_only_a_part_changes`, about 1 in 200 runs) was not a lost dirty region: the test window paints in GDI pieces, so a capture can catch a half-drawn square (a torn frame); the staging copy matched a full copy in 1600 of 1600 frames. Fix in the test (ci-flakes, merged): the square holds still for the last 4 ticks, assertion unchanged; 300 local runs, 0 failures (weak evidence at that rate). `crates/engine/tests/quality.rs` failed once at 32.8 fps under load in a debug build; opr-engine now builds at opt-level 2 in the dev profile (24.4/30.4/60.4 fps) and the bar is 0.9 of the target.

Cumulative metrics (each row says how it was measured; "-" = not measured yet):
| Metric | v0.1.2 (main) | next-engine baedac2 | latest |
|---|---|---|---|
| Download size, MiB (win x64 / mac arm64 / linux x86_64) | 5.6 / 5.9 / 8.5 | - | win x64 3.45 (local zip of opr.exe and licences; 5.56 the same way before the parley patch); linux x86_64 6.4 (6,703,608 B: the v0.1.3 AppImage runtime and a squashfs made like appimagetool 1.9.1 does, from a local WSL build; 8.86 for v0.1.3); mac not measured |
| Source lines, engine + app `src` (with unit tests) | 13,816 | 26,033 | 28,496 (same count as the baedac2 column) |
| File size at equal SSIM-edge (offline scenes, per scene) | - | compression.md 9-10 | - |
| CPU / GPU % at 1080p60 (physical, Windows AMD 780M) | - | static 3.5 %, moving 5.2 % of a core | 1080p30, 6 scenes, under other load: hardware 2.5-6.4 % (v0.1.2 2.4-5.5), software 5-152 % (v0.1.2 8-136 %); BENCHMARKS.md |
| Peak memory while recording (replay on / off) | hardware 116-118 MB, software 163-166 MB (replay off, live bench) | replay cap 128 MiB | replay index, no cap: 30 MiB at 8 MB/s for a full 30 s (was 145 MiB holding 16 s; synthetic, debug); replay off: hardware 142 MB at 5e8af37 (21 MB long-term references), software 163-166 MB |
| Dropped / duplicated frames (bench live) | BENCHMARKS.md; session example 0 missing in 6 scenes | - | session example 0 missing in 6 scenes, hardware and software |
| Start and finish latency | start 0.17 s hardware, 0.14-0.37 s software; finish 0.02-0.05 s | - | start 0.17 s hardware, 0.11-0.17 s software; finish 0.02-0.05 s |

## Conventions
- Build outside OneDrive with `CARGO_TARGET_DIR`.
- Linux tests in WSL need an X server with its own socket directory: `XDG_SESSION_TYPE=x11 unshare -Urm bash -c
  'mount -t tmpfs none /tmp/.X11-unix && xvfb-run -a -s "-screen 0 1280x1024x24 -noreset" cargo test --workspace'`.
- Minutes of hosted Macs count ten times on a private repository: the Mac runs only for pull requests, tags and by hand.
- No release or publication without the owner's approval. No AI attribution in commits.

## Session 2026-12-20 (adaptive engine, on dev)
- 60 fps on AMD under load (`7ac3f9c`): with AVLowLatencyMode, AMDh264Encoder fell to 33-39 fps at 720p60 when every
  thread was busy (2 of 9 loaded runs, 0 of 9 without it; both hold 60 idle). No longer set on AMD. Cost, live 1080p:
  1.5-3 % of one thread, about 7 MB, 2.5x video engine time; output identical. Battery not measured. Details:
  research/windows.md.
- Offline campaign dev vs v0.1.2 (1080p) and dev 4K, live 60 fps dev vs v0.1.2 and the low-latency A/B: docs/BENCHMARKS.md.
- Release candidate 0.1.3 on dev (version bump, CHANGELOG). Not tagged or published.
- Not done: battery drain (the screen test pauses while the owner uses the laptop).

## Session 2026-12-21 (review of PR #4, on dev)
- Cut end: a still screen repeats one frame about every 1.03 s, so the last video sample could run up to a second past the
  chosen end, and the audio was cut to match it. The last sample is now shortened to end at the chosen end, audio keeps only
  packets whose data ends by then (stops up to about 43 ms early) and the pointer log only events up to it. Test with a
  still screen and a distinct tone after the end, reading the stored samples (`tests/mp4.rs`).
- Crash recovery: the pointer log and camera file a recording creates are written into the settings before it starts
  (`active_aux`); recovery repairs, renames and deletes only those. A marker from an older version lists none, so nothing
  beside the recording is adopted. New names now also skip a stem whose ` (n).mp4` part exists. Tests with look-alike files.
- Key frames: 5, 10 or 20 s apart by preset while the picture changes, and 31 s apart on a still screen (30 s cap reached at
  the next repeat); test in `schedule.rs`, docs corrected. AMD low-latency choice moved into `low_latency()` with a boundary test.
- Docs describe 0.1.3; the OBS comparison is labelled as measured before 0.1.2.

## Session 2026-12-21 (release hardening, on dev)
- AMD low-latency mode narrowed instead of removed: on for H.264 at <= 30 fps up to 2880x1800, off at 60, above that
  size and for AV1. Release A/B under load: 30 fps held 11/11 with it on at less than half the video engine time; 60 fell
  once in 6 with it on, never with it off. Details: research/windows.md.

## Session 2026-12-25 (evening: speech after the owner's test of 1.2.0-rc.1)
- Two real recordings had quiet words that were thin, muffled or gone. With the levelling off as well as on, the pauses between words are digital
  silence, nothing lies above 9 kHz, and quiet words keep their 80 to 300 Hz while everything above 1 kHz is 50 to 60 dB lower: the work of a noise
  suppressor. The laptop's microphone has the maker's effects in Windows' default mode; OPR has no gate and no filter.
- OPR's own path, same sound in and out (100 ppm clock drift, jittering stamps, mixer, AAC at 96 and 128 kbit/s): phrases from -14 to -40 dB keep their
  level within 0.2 dB and every band up to 8 kHz within 0.5 dB; the noise of the room (-68 dB) is still there in the pauses.
- One fault was OPR's: the levelling averaged the power of the last six seconds of speech, where one loud word outweighs a hundred quiet ones. A
  phrase at -34 dB after loud ones came out at -40, so quieter than without levelling. It now averages dB over about a second, faster upwards, as
  WebRTC's gain control does: the same phrase comes out at -25, the next at -20. `voice::tests::a_quiet_phrase_after_a_loud_one_is_lifted`.
- Not done: raw capture (see BACKLOG), any noise suppression or gain by default.

## Session 2026-12-25 (after 1.1.0, branch `v1x-engineering`)
- Exact cuts without an encoder: every H.264 decoder reconstructs the same pixels, so the picture at the cut is decoded and stored again, and
  the slice headers after it are written anew for the new frame numbers and references. `mp4/splice.rs`; replaces `smart-cut-wip`, which
  needed an encoder that makes the file's own parameter sets.
- Lossless in an ordinary profile (`mp4/exact.rs`). At quantiser 0 the values a 4x4 block can decode to lie closer together than whole
  numbers, so for every block there are levels that round to exactly its pixels: the nearest ones for 90 to 99 % of the blocks, a neighbour
  after a short search for the rest. 0.2 to 1 MB for a 1080p picture; as raw blocks (I_PCM) the same pictures took 1.3 to 3.1 MB.
- OpenH264 (Linux without a hardware encoder) now uses CABAC: 12 to 28 % fewer bytes on three recordings at quantiser 22, 26 and 32, the same
  PSNR and processor time. Its default, CAVLC, also kept its recordings from being cut exactly; the hosted CI machines showed that.
- Close is not enough: coding that picture anew at quantiser 4 (62 dB) looked right in still scenes, but where the picture moves the frames
  after it drifted from 61 to 39 dB within 230 frames.
- The Windows decoder with MF_LOW_LATENCY works on one frame at a time. Without it a cut and its preview take about half the time.
- The feature `test-devices` replaces the real camera, microphone and system sound instead of adding to them, and the scripts that drive the
  application refuse a build without it outside CI. Before, a scripted click could reach the owner's webcam, and once did. A scripted Record
  later opened the window picker over the owner's windows: such a build now lists and records only windows that a harness made, and every test
  build is refused the screen and the devices where they are somebody's (`platform/guard.rs`).
- NVIDIA's encoder marks long-term pictures without max_long_term_frame_idx_plus1. OpenH264 stops there; the file writer now adds it.
- Tried and dropped: H.264 without the deblocking filter (x264, seven scenes, quantiser 22 and 28: 5 % smaller to 3 % larger, edge SSIM the
  same or slightly worse), although its strong filter puts grey pixels beside text in key frames; sharpening the camera after its area average
  (farther from Lanczos at every strength, and more bytes).

## Session 2026-12-25 (1.1.0)
- Usability after the owner's own use of 1.0.0: "Customize camera", a window picker with pictures, a camera shadow, settings in plain words.
- The first click or drag on the camera in the preview was lost: a Slint FocusScope over a TouchArea keeps the first press for itself. The
  same held for the shortcut buttons in Settings. `focus-on-click: false` and an explicit `focus()` fix it; the interface test clicks once.
- On X11 the window manager's frame has the picture of a window, not the window itself, once the desktop is composited.
- Checked in the real app without anybody's screen: Xvfb with openbox, and a Windows desktop made with CreateDesktop.

## Session 2026-12-24 (1.0.0)
- Scope frozen by the owner; 1.0.0 prepared on branch `v1`, merged into dev (PR #9) and main (PR #7), tag `v1.0.0`.
- Privacy fixes: muted sound is dropped by the time it was captured, a camera hidden during the countdown stays out, and a
  window on X11 is recorded from its own picture. CHANGELOG.md has the user's view, the security advisory the affected versions.
- Results against v0.1.3 and the 0.1.4 candidate: research/v1-comparison.md. Later work: BACKLOG.md, "Left open".

## Session 2026-12-23 (recording memory, on dev)
- The camera's YUY2 picture was copied to full-size planes before scaling (1.8 MB at 720p). It is now resampled straight
  from the packed bytes; output bit-identical. Probe with a camera, 5 interleaved pairs: peak 97.5 -> 96.4 MB in motion,
  97.1 -> 96.0 still (medians).
- The 109-115 MB runs are the first launch of a new exe on the AMD driver (it writes its shader cache then and keeps about
  15 MB); the next launch is normal. Each pixel shader is now made the first time a frame needs it: first launch with a
  camera 113-114 -> 106 MB, without 102-104 -> 92-97 MB (2 fresh copies each). Later launches unchanged (BACKLOG.md 3).
- opr.exe had no version resource (empty ProductVersion in Explorer). build.rs now writes one from Cargo.toml.
- Packaged app memory measured for the first time (synthetic window, no camera or sound): peak 125-129.5 MB (v0.1.3)
  -> 91-94 MB (dev). After a recording it kept 58-64 MB: the AMD driver's internal buffers. Trimming the device when
  it is released brings that to 22-25 MB. The 115-120 MB OS peak of the probe is the 112 MiB start check, not use.
- Merged from parallel work: recording start never records a window, display or camera other than the one shown;
  rename, delete and recovery act only on files the recording created; SVG shapes refuse looping and very deep
  references (they hung or crashed usvg); docs corrected where results were attributed to the wrong baseline; bench
  rows carry the binary's SHA-256, commit and configuration.
- CHANGELOG "Unreleased" now lists the changes on dev since v0.1.3.
- The compositor's shaders ship as compiled bytecode: no HLSL compile (about 70 ms of CPU) at each recording start and no
  d3dcompiler_47.dll import. Memory about 1 MB lower, within noise. A test fails when shaders.hlsl changes without new bytecode.

## Session 2026-12-21 (recording memory, on dev)
- The GPU screen started at the full output size although no frame had arrived, and the compositor kept a full-size BGRA
  scene (about 10 MB at 1080p) even when it converts the screen directly. Now the screen starts as one black pixel, which
  the passes read for every pixel, and the scene is made on first need. Memory probe on a synthetic window (AMD, 1080p60,
  3 runs each): recording peak 125.5-127.8 -> 91.5-92.9 MB. Packaged app, camera layer, NVIDIA and 4K not measured yet
  (BACKLOG.md 3).
- With the camera layer the peak was 127-131 MB: the scene was made for any layer, and updating the camera texture in
  place made the AMD driver keep about 14 MB more on a still screen. Layers over an unscaled screen are now blended
  straight into the NV12 planes and each camera picture gets a new texture: peak 109.1-112.9 MB, GPU 109.5/123.5 ->
  97.5/97.5 MB (motion/still), 3 runs. Still over the 100 MB target with a camera; the rest is CPU side (BACKLOG.md 3).

## Session 2026-12-19 (consolidation on dev)

- Deleted the unpublished v0.1.1 draft release. v0.1.2 replaces it, and nothing linked to it. The tag v0.1.1 is kept (annotated tag 0d4dbd67, commit 0d5a732), and release.yml can rebuild the files from it. Digests of the deleted files:
  - `OPR-0.1.1-linux-aarch64.AppImage 8796680 sha256:e89ed3b979f8ca639c1b50670edfbfe9bb713086bccb84b96bcbd9d2a748a8b8`
  - `OPR-0.1.1-linux-x86_64.AppImage 9251320 sha256:d8db9a484033bca1a3dbe1969c11b78f3331836e6b3ec7d85b3c192fd272847d`
  - `OPR-0.1.1-macos-arm64.dmg 6336326 sha256:fea4eb46ee3ff00e2db410d9f0abeacf6a8f47338f955339c2c5ac5b0e742c6b`
  - `OPR-0.1.1-macos-x64.dmg 6954985 sha256:2c5d3de110fb5fadb6e6c2109b28e4d2d8b1c5f78a4c522a9e649a666193272d`
  - `OPR-0.1.1-windows-arm64.zip 5868172 sha256:426e0bc92d10cd491068180970a7a9a2c804e2f90a8884e36e5290243ae0c6f7`
  - `OPR-0.1.1-windows-x64.zip 6140513 sha256:b79b827f95687eb11fda090db38ffffd2ad5b4fbc23f5de3fec05fc3309595d1`
  - `SHA256SUMS 565 sha256:54a85bf79b3d3760b3a38c87101c772115bc5e8f869bcc47b6f2a9ca4d6dd1ad`
- Rectangle overflow: `Rect::bounds` overflowed `i32` like `intersect` did; fixed with `saturating_add_unsigned`/`abs_diff`, regression test, and Kani proof `frame::bounds_hold_both_rectangles_without_overflow` (WSL, 8 s, 0 of 230 checks failed).
- Capture timeout: a WGC capture's Drop closes on a helper thread with a 2 s wait. A hung Close leaves that one thread, its session (the yellow border) and item until the process ends; it does not repeat per frame, and the next capture opens normally. The helper now closes the frame pool first and counts itself (`capture::HELPERS`); test `dropped_captures_leave_no_helper_threads_behind` drops 8 captures and waits for the count to return. Not fixed further: `Close` cannot be cancelled.
- Microphone timing: the root cause was in the code, not only the test. Windows used each packet's QPC stamp as is, and that stamp is the audio engine's wake-up time, which jittered by 4-7 ms under load; the mixer turned that into slips. Blocks are now placed back to back and follow the stamps at 1/32 per block (`audio::block_start`, shared with Linux); a device-flagged discontinuity, or an unflagged stamp more than 20 ms past the previous packet (loopback sends nothing during silence), starts a new run. Full-suite mic test failures: 3 of 4 runs before, 0 of 8 after, 0 in the merged full run.
- Compositor checks: randomized oracle tests for soft-compositor dirty rects with moving overlays, BGRA->NV12 (BT.709) and YUY2->NV12 (601->709) against the plain formulas, at odd widths and extreme input. No bug found; mutation checks fail them.
- Audit fixes merged: camera picture buffers alternate (no per-frame allocation, Windows); Linux camera frame pool and reused MJPEG output; X11 damage list reused and the cursor image fetched only on an XFixes cursor-change event; resvg/usvg deduplicated to 0.49 (shared with Slint, -88 Cargo.lock lines; image hrefs still refused, test covers text/href/entities); bench crate clippy-clean. Dropped: X11 row-by-row read into the frame (slower in WSL: 1.03 ms vs 0.19 ms at 400x300), `preadv` (25-40 % faster only on large partial areas, not worth the batching code).
- Full Windows suite at the merge of the above: 278 passed, 6 ignored.
- Benchmark campaign, dev (8ec6c7f) against v0.1.2, same laptop, synthetic scenes; numbers in BENCHMARKS.md ("The development version against v0.1.2"). Live 1080p30: same bit rate and sharpness, 0 missing pictures in both; hardware memory +30 MB. Offline: equal except AMD flash-and-beep +28 % (type-0 chroma siting, `20939f8`, only colour differs) and typing +8 % (long-term references). 4K offline measured for dev only.
- Memory: long-term references about 21 MB; target textures created with initial data about 5 MB, now filled from one seed texture by a copy (`5e8af37`, 147 -> 142 MB). The remaining few MB from `f2a7005` are not explained yet.
- Bench: `liveproc.py` ignored stale parent ids after process-id reuse (`a55e535`); one run had counted an unrelated process.
- Revisited the hardware memory (AMD, 1080p desktop, peak private MB, 3 runs each, same session): current 140-143; no long-term references 120-122; one long-term slot 124-134; no encoder self-test 128; self-test on a throwaway encoder, then a fresh one 132-152 (worse: the driver keeps what the first encoder allocated); self-test with 2 frames, or without the flush, unchanged. Without the self-test, and with one slot, the savings overlap, so most of the gap to v0.1.2 is the driver's long-term reference buffers, which the self-test's frames make it allocate early. Kept as is: the self-test protects encoders that ignore the quantiser, and the second slot is what keeps alt-tab back and forth (`refs.rs`). Asking for the slots after the self-test was tried (2026-12-20, compression.md 10.2): about 4 MB less with H.264, a driver crash with AV1, so not used.
- AV1 long-term references (Windows, AMD only): every frame decodes, 13.5 % smaller on the A/B scene at equal PSNR (compression.md 10.2). Other AV1 encoders stay without them until measured.
- Adaptive-engine review (2026-12-20, [adaptive-engine.md](research/adaptive-engine.md)): driver-keyed caching of the encoder self-test measured and not built (40-70 ms, hidden by the default countdown, and it would remove the CPU fallback for encoders that fail at encode time); D3D12 AV1 palette found on the 780M only, intra block copy on neither GPU, so a D3D12 backend stays deferred until an offline palette measurement shows a gain.
