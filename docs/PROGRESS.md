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

## Next
1. Decisions of the owner: code signing (Windows) and an Apple developer certificate, H.264 patents for the Linux build, when to
   publish.
2. The list above, on real computers.

## Conventions
- Build outside OneDrive with `CARGO_TARGET_DIR`.
- Linux tests in WSL need an X server with its own socket directory: `XDG_SESSION_TYPE=x11 unshare -Urm bash -c
  'mount -t tmpfs none /tmp/.X11-unix && xvfb-run -a -s "-screen 0 1280x1024x24 -noreset" cargo test --workspace'`.
- Minutes of hosted Macs count ten times on a private repository: the Mac runs only for pull requests, tags and by hand.
- No release or publication without the owner's approval. No AI attribution in commits.
