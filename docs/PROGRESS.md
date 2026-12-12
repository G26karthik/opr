# Progress

Resume here. Update after every step.

## Done (on main)
- Research: docs/research/{competitors,windows,macos-linux,ui}.md. Design: docs/DESIGN.md. Decisions: docs/ARCHITECTURE.md.
- Engine: timeline, scheduler with QP and bitrate cap, mixer, hybrid MP4 with recovery, camera renderer, CPU canvas, session.
- Windows: WASAPI, AAC, webcam, sources, screenshot, floating preview.
- Linux: X11 (XShm, XDamage, XFixes), Wayland portal + PipeWire, OpenH264, chelys-aac, PulseAudio protocol, V4L2.
- macOS: ScreenCaptureKit, VideoToolbox, AVFoundation, AudioConverter (type-checked and linted only, never run).

## Running (branches wt/<name>, worktrees in ~/.cache/opr-wt/<name>)
| Branch | Content |
|---|---|
| wt/winvideo | WGC + D3D11 + Media Foundation video path |
| wt/app | Slint application, redesign according to docs/DESIGN.md |
| main tree, crates/bench | encoder experiments, docs/research/compression.md |

## Next
1. Merge winvideo, then app. 2. Tune Scheduler QPs from compression.md. 3. Live recorder benchmark against OBS.
4. preview / source_rect / capture exclusion for macOS and X11 (contract: platform/mod.rs). 5. Independent review
(concurrency, unsafe, mp4), ponytail audit of the whole code base, simplification pass. 6. Packaging, CI, licences, README.

## Conventions
- Build outside OneDrive: `CARGO_TARGET_DIR=~/.cache/opr-target/<name>`; at most 4 jobs, the owner uses this computer.
- No push, release or publication without the owner's approval. No AI attribution in commits.
