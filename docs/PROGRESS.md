# Progress

Resume here. Update after every step.

## Done (on main)
- Research: docs/research/{competitors,windows,macos-linux,ui,compression}.md. Design: docs/DESIGN.md. Decisions: docs/ARCHITECTURE.md.
- Engine: timeline, scheduler (pacing, QP, bitrate cap), mixer, silence filter, hybrid MP4 with recovery, camera renderer,
  CPU canvas, session. Independently reviewed; every finding fixed with a regression test.
- Windows: complete. Hardware path (WGC, D3D11, Media Foundation) and CPU-only path, recorded on real hardware.
- Linux: the application records X11 under Xvfb (AppImage 10.2 MB); Wayland portal and V4L2 compiled only. macOS: type-checked
  and linted only, never run.
- Application: complete on Windows. Packaging, CI and release workflows written, never run on GitHub.
- Benchmark tooling (crates/bench, scripts/live.py) incl. OBS 33.0.3 and ffmpeg; results/live_raw.csv holds a first full matrix
  of 2026-12-13, taken before the pacing and silence changes.

## Running
| Branch | Content |
|---|---|
| wt/simpengine | simplification pass over crates/engine |
| wt/simpapp | simplification pass over crates/app, packaging, CI, bench/src |

Before the pass (main at a53c1a9): 17589 source and 4191 test lines without blanks and comments (Rust, Slint, Python, YAML), 274
crates in the Windows tree, opr.exe 11.56 MB.

## Next
1. Merge both. 2. Repeat the live matrix on the final build (owner must be away, ~25 min of screen time; CARGO_TARGET_DIR and
LIVE_WORK must be set), write docs/BENCHMARKS.md and the README table. 3. Final release build, portable zip, checksums.

## Conventions
- Build outside OneDrive: `CARGO_TARGET_DIR=~/.cache/opr-target/<name>`; at most 4 jobs, the owner uses this computer.
- No push, release or publication without the owner's approval. No AI attribution in commits.
