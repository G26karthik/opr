# Progress

Resume here. Update after every step.

## Done (on main)
- Research: docs/research/{competitors,windows,macos-linux,ui,compression}.md. Design: docs/DESIGN.md. Decisions: docs/ARCHITECTURE.md.
- Engine: timeline, scheduler (pacing, QP, bitrate cap), mixer, silence filter, hybrid MP4 with recovery, camera renderer,
  CPU canvas, session. Reviewed independently twice; every confirmed finding fixed with a regression test.
- Windows: complete. Hardware path (WGC, D3D11, Media Foundation) and CPU-only path, recorded on real hardware and, without a
  graphics card, on GitHub's Windows computer in every CI run.
- Linux: run in a virtual machine (Ubuntu 24.04) on three real desktops: GNOME 46 Wayland, KDE Plasma 5.27 Wayland, GNOME on Xorg.
  Cameras were virtual (vivid, v4l2loopback). The screen stays on while recording: on KDE a recording outlasted a lock time of
  one minute, on GNOME the session lists the request.
- macOS: recorded on hosted virtual Macs, macOS 15 and 26 (Apple silicon) and 15 (Intel): `.github/workflows/macos-recording.yml`,
  results in docs/research/macos-linux.md 1.7.
- CI green on Windows, Linux and macOS. The release workflow started by hand built all six downloads and publishes nothing; a
  version tag makes a draft release. The Linux x86_64 and Windows x64 files built there were run and recorded.
- Benchmarks of the final application against OBS 33.0.3 and ffmpeg: 158 live runs, docs/BENCHMARKS.md and the README table.

## Never verified
A real camera, a Retina display, several displays and the frame rate on a Mac; macOS 13 and 14; a real Linux computer and webcam;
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
- docs/research/linux-vaapi.md: coding-ready design for VA-API (DRM render node, run-time loaded,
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
  glibc ≤ 2.35), plus codec-licensing research (docs/research/codec-licensing.md).
- Done: Linux NVENC (`linux/nvenc.rs`, nv-codec-headers n11.1.5.3, layouts pinned by a C sizeof test).
  Encoded for real on the RTX 4060 through WSL at 640x360 and 1920x1080; ffmpeg decodes the 30-frame
  clip (luma PSNR ≈ 49 dB), slice QP follows the scheduler, IDR on demand. Order: VA-API → NVENC → OpenH264.
  Not run on a native Linux NVIDIA driver yet.
- Done: CI history classified (every failure of 2026-12-13 fixed since; run on 0d08bbc green); job
  timeouts, cache written only from main, docs-only pushes skip the build (main has no required checks).
- Codec research: docs/research/codec-licensing.md. Hardware paths (VA-API, NVENC) use the system's
  licensed drivers; the open questions remain the bundled OpenH264 and AAC on Linux (owner decision).
- Done: Linux release linked against glibc 2.35 with cargo-zigbuild; CI fails if any symbol needs more.
  Loads and starts in an Ubuntu 22.04 root (jammy libs, PipeWire 0.3.48); recording there not tested.
  docs/research/linux-glibc.md.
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

## Session 2026-12-18 (v0.1.1)
- Linux codec flows checked in WSL (Ubuntu 24.04): Cisco OpenH264 download with hash check in about 1 s, offline start
  fails cleanly with a download error, no file left without a library, Settings switch (`openh264.off`) honoured,
  a truncated library rejected, system libopenh264 2.6.0 used when present. Not on a real Linux computer.
- Opus in MP4 played in Windows Media Foundation, Edge, macOS 26.7 AVFoundation and ffmpeg. X, LinkedIn and WhatsApp
  guides name only AAC; not tested (needs accounts). Optional system AAC not added (codec-licensing.md section 6).
- NVENC crash under WSL no longer reproduces after the WSL VM restarted; `nvidia-smi` crashed in the same bad session,
  so it is read as the WSL GPU stack, not OPR (inferred). The proposed version check (branch `nvenc-segfault`) is not merged.
- Flaky tests fixed at the cause: session tests wait for frames in the new file instead of fixed sleeps (macOS 2/40 → 0/40,
  Linux Xvfb 1/40 → 0/40 in CI loops); X11 tests run one X client at a time (WSL 9/60 → 0/100).

## Next
1. Owner decisions: code signing (Windows) and an Apple developer certificate.
2. v0.1.1 with Linux downloads: branch `release-0.1.1`; release build, artifact checks and the owner's go-ahead to publish
   are left (PUBLISHING.md section 6).

3. The "Never verified" list, on real computers.

## Conventions
- Build outside OneDrive with `CARGO_TARGET_DIR`.
- Linux tests in WSL need an X server with its own socket directory: `XDG_SESSION_TYPE=x11 unshare -Urm bash -c
  'mount -t tmpfs none /tmp/.X11-unix && xvfb-run -a -s "-screen 0 1280x1024x24 -noreset" cargo test --workspace'`.
- Minutes of hosted Macs count ten times on a private repository: the Mac runs only for pull requests, tags and by hand.
- No release or publication without the owner's approval. No AI attribution in commits.
