# Progress

Resume here. Update after every step.

## Done (on main)
- Research: docs/research/{competitors,windows,macos-linux,ui,compression}.md. Design: docs/DESIGN.md. Decisions: docs/ARCHITECTURE.md.
- Engine: timeline, scheduler (pacing, QP, bitrate cap), mixer, silence filter, hybrid MP4 with recovery, camera renderer,
  CPU canvas, session. Independently reviewed; every finding fixed with a regression test.
- Windows: complete. Hardware path (WGC, D3D11, Media Foundation) and CPU-only path, recorded on real hardware.
- Linux: run in a virtual machine (Ubuntu 24.04) on three real desktops: GNOME 46 Wayland, KDE Plasma 5.27 Wayland, GNOME on Xorg.
  Cameras were virtual (vivid, v4l2loopback). Faults found there and fixed: the dialog's time counted against the start limit,
  a shared window in a black full-size picture, "Stop sharing" not noticed, an unplugged camera frozen in the video, window
  height, KDE toolbar, "Desktop Icons" offered as a window, camera cut off in tall pictures, file lock kept by child processes.
- macOS: type-checked and linted only, never run. `.github/workflows/macos-recording.yml` records a runner's real screen
  and checks the file; it needs the repository on GitHub and has never run.
- Packaging, CI and release workflows written, never run on GitHub.
- Benchmarks: 118 live runs against OBS 33.0.3 and ffmpeg, docs/BENCHMARKS.md and the README table.
  They were measured before the last fixes (camera position, file lock, X11 window list), which do not touch capture or encoding on Windows.
- Release files in dist/ (not committed) with SHA256SUMS: Windows zip 6.4 MB, Linux AppImage 10.3 MB.

## Next
1. With the owner's approval: push to GitHub, run CI and the macOS recording workflow, fix what they show.
2. Real Linux hardware with a real webcam; Intel graphics; HDR; monitors with different scaling; system shutdown while recording.
3. Compression: slides and the flash scene are where OPR loses (docs/BENCHMARKS.md).

## Conventions
- Build outside OneDrive: `CARGO_TARGET_DIR=~/.cache/opr-target/<name>`; at most 4 jobs, the owner uses this computer.
- Linux tests in WSL need an X server with its own socket directory: `XDG_SESSION_TYPE=x11 unshare -Urm bash -c
  'mount -t tmpfs none /tmp/.X11-unix && xvfb-run -a -s "-screen 0 1280x1024x24 -noreset" cargo test --workspace'`.
- No push, release or publication without the owner's approval. No AI attribution in commits.
