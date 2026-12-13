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
- Benchmark tooling (crates/bench, scripts/live.py) incl. OBS 33.0.3 and ffmpeg.
- Simplification pass (the "Bunite" skill of the brief is not installed, so an audit plus two line-by-line reviews took its place):
  source lines without blanks and comments 17589 -> 17538, tests 4191 -> 4168, although 30 lines of benchmark tooling were added;
  opr.exe 11.56 -> 11.59 MB (three profile entries that saved under 0.1% removed). Most of the code had been written compactly, so little was left.
- Release files in dist/ (not committed): Windows zip 5.9 MB (this build not started yet), Linux AppImage 10.3 MB (started, recorded, file decoded).

## Running
Final live benchmark on wt/livebench (`live.py run --seconds 15 --reps 3 --avsync 2 --budget-min 90`, CARGO_TARGET_DIR and
LIVE_WORK set). It waits until the owner is away for 5 minutes, repeats interrupted runs and continues where it stopped.

## Next
1. Write docs/BENCHMARKS.md and the README table from results/live.md. 2. Rebuild dist/ if code changed, SHA256SUMS.

## Conventions
- Build outside OneDrive: `CARGO_TARGET_DIR=~/.cache/opr-target/<name>`; at most 4 jobs, the owner uses this computer.
- No push, release or publication without the owner's approval. No AI attribution in commits.
