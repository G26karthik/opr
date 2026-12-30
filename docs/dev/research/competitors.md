# Other recorders and adjacent fields (2026-12-23)

Read from source code and official docs on the web (a few points only through search summaries, marked). Nothing was
measured; nothing here is a comparison of OPR against them.

## What they do that bears on OPR's decisions
- Cap (Rust): 2 s key frames; 0.3 bits per pixel for quality, 0.15 for its instant mode; libx264 veryfast or ultrafast
  as fallback; skips encoders that crashed before; studio mode keeps screen, camera, microphone and system sound as
  separate tracks and the cursor as data; 2 s fragments for crash safety (CapSoftware/Cap: crates/enc-ffmpeg/src/video/h264.rs,
  crates/recording/src/studio_recording.rs, PR 2646).
- OBS simple mode: quality 16 or 23 (lower below a 2000 px diagonal); x264 veryfast, ultrafast for weak CPUs
  (frontend/utility/SimpleOutput.cpp). Ships RNNoise microphone noise suppression.
- GPU Screen Recorder: constant quality and variable frame rate by default. wl-screenrec: copies only on damage.
- wcap: a file-size or duration cap, Microsoft's software H.264 encoder for weak GPUs, gamma-correct resizing.
- Kooha: x264 ultrafast baseline, qp-max 17, no bitrate target.
- WebRTC screen share: repeats a still frame until its quality converges, then idles (frame_cadence_adapter.cc); the
  "text" content hint keeps resolution and drops frame rate. OPR's refine frame is the same idea.
- Sunshine (game streaming): NVENC P1, two-pass at quarter resolution, spatial AQ off: latency-oriented, little use for files.
- OpenH264's binary licence: a separate download the user can disable, with Cisco's notice shown. x264 is GPL and does
  not fit OPR's MIT/Apache licence.
- Screen Studio edits the camera's size, layout and position after recording (search summary).
- Loom free plan: 25 videos, 5 minutes, 720p (secondhand).

## Where OPR is behind
Precise trim; noise suppression; removing silences or middle parts; camera layout after recording; GIF export; size
targeting; any measurement on low-end or CPU-only computers; a comparison at equal perceptual quality.

## Opportunities, by expected benefit (each with a cheap first experiment)
1. Precise trim: on branch smart-cut-wip; cut real recordings at random points on AMD and NVIDIA, play in browsers and players.
2. Microphone noise suppression (RNNoise, e.g. the nnnoiseless crate): measure binary growth, CPU and SNR offline first.
3. Camera in low light: camera/denoise.rs exists but is off; compare size and quality at fixed QP on darker synthetic and
   natural textures before exposing it.
4. "Make it fit" after recording (docs/dev/research/trim-size-linux-camera.md).
5. Key frame spacing for seeking: OPR has 5-20 s in motion and about 31 s on a still screen; measure the byte cost of
   2, 5 and 10 s with long-term references on, and seek latency in browsers.
6. Sharper coloured text: a luma-aware chroma downsample stays player-compatible; test offline on red and blue text first.
7. CPU-only: OpenH264 against Microsoft's software encoder at 1080p30 on 2-4 cores; dropped frames, CPU and bytes at matched SSIM.
8. Camera layout after recording, from the separate camera file: mock with ffmpeg overlay before any UI.
