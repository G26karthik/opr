# Progress

Resume here. Update after every step.

## Done (on main)
- Research: docs/research/{competitors,windows,macos-linux,ui,compression}.md. Design: docs/DESIGN.md. Decisions: docs/ARCHITECTURE.md.
- Engine: timeline, scheduler (pacing, QP, bitrate cap), mixer, silence filter, hybrid MP4 with recovery, camera renderer,
  CPU canvas, session. Independently reviewed; every finding fixed with a regression test.
- Windows: complete. Hardware path (WGC, D3D11, Media Foundation) and CPU-only path, recorded on real hardware.
- Linux: X11 recorded under Xvfb; Wayland portal and V4L2 compiled only. macOS: type-checked and linted only, never run.
  Application: builds and runs on Linux (wt/linuxapp, see research/macos-linux.md), checks and lints for macOS.
- Application: complete on Windows. Packaging, CI and release workflows written, never run on GitHub.
- Benchmark tooling (crates/bench, scripts/live.py) incl. OBS 33.0.3 and ffmpeg; a first full matrix ran on 2026-12-13
  (worktree livebench, crates/bench/results/live_raw.csv, not committed: taken before pacing and silence changes).

## Running
| Branch | Content |
|---|---|
| wt/appfix | 15 reviewed application bugs |
| wt/linuxapp | application on Linux, type-check on macOS, shared platform code |

## Next
1. Merge both. 2. Repeat the live matrix on the final build (owner must be away, ~25 min of screen time), write
docs/BENCHMARKS.md and the README table. 3. Simplification pass with before/after numbers. 4. Final release build, portable zip.

## Conventions
- Build outside OneDrive: `CARGO_TARGET_DIR=~/.cache/opr-target/<name>`; at most 4 jobs, the owner uses this computer.
- No push, release or publication without the owner's approval. No AI attribution in commits.
