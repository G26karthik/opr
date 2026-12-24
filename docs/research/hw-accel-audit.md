# Hardware acceleration audit (2026-12-23)

Read-only review of v1 (= release candidate b0f204c plus docs). Nothing was built or measured for this note; every
item is a lead with a measurement to run first. "Found" = in the code, "documented" = in other projects' docs,
"guess" = not yet shown.

## Pipelines as found
- Windows GPU path: the WGC texture is sampled directly (video/capture.rs), shaders write NV12 into encoder textures
  (compose.rs) for the Media Foundation hardware encoder (encode.rs); pixels never reach the CPU. Scaling or zoom adds
  one BGRA intermediate. The encoder is chosen by the capture adapter's LUID (device.rs, encode.rs): no cross-adapter
  copy. Fallback: WARP, staging Map, CPU conversion, Microsoft's software encoder (cpu.rs).
- Windows camera: Media Foundation reader without a D3D manager, a row copy, the bubble drawn on the CPU and uploaded;
  a separate camera file uses a second encoder fed through UpdateSubresource.
- Linux: Wayland with VA-API imports DMA-BUF, converts with VPP and encodes. Wayland shared memory and X11 XShm are
  CPU copies with vaPutImage. NVENC is always a CPU path (the portal is forced to shared memory). OpenH264 last.
- macOS: the ScreenCaptureKit NV12 surface goes to VideoToolbox directly only when sizes match and there are no layers;
  with a camera the whole frame is copied on the CPU.
- Decode: no H.264 decoding anywhere in recording, trim or replay; only MJPEG camera input is decoded.

| Platform | Codecs | Rate control and features |
|---|---|---|
| Windows | H.264, AV1 (no HEVC) | quality mode with per-frame QP, no B-frames, LTR where supported, ROI on NVIDIA, AQ not set; AMD low latency only at <= 30 fps and <= 2880x1800 |
| Linux VA-API | H.264 | CQP, one reference, ROI if supported; low-power entrypoint only when it is the only one |
| Linux NVENC | H.264 | P4, ultra-low latency, constant QP, AQ and lookahead off, LTR |
| macOS | H.264 | RealTime, no reordering, frame QP or quality |

## Leads, by expected benefit
1. Capture times are ignored: a frame's PTS is the loop's clock (session.rs), not WGC SystemRelativeTime or the
   PipeWire/ScreenCaptureKit time; only the newest frame is kept; the loop polls every step/8. Guess: jitter and
   replaced frames show up as loss and duplicates at 60 fps. Measure SystemRelativeTime against PTS per frame.
2. A still screen wakes the video loop 8 x fps times a second (240 at 30 fps), the camera-file loop the same, audio
   every 10 ms, the Windows camera preview every 16 ms. Waiting on FrameArrived with a deadline would save battery.
   Measure context switches and package power over 5 idle minutes.
   **Done for the Windows video loop without a camera or pointer log (2026-12-24):** it waits for FrameArrived and
   looks once per frame otherwise. Presenter harness, mostly still slides, 3 runs each, loaded machine, whole process
   including the harness and its fake audio: thread switches per second 504 -> 309 at 30 fps and 779 -> 409 at 60 fps
   (medians); processor time over 8 s 4.7 -> 3.9 and 4.7 -> 3.3 % of one core. Video at 30 and 60 fps: lost
   pictures, judder, timing error and processor time unchanged beyond noise. Package power was not measured. The
   camera, the audio threads and the other platforms still poll.
3. No GPU scheduling priority on Windows (only MMCSS "Capture"); OBS sets GPU thread priority except on Intel.
   Measure 60 fps under GPU load with and without it.
4. AMD at 60 fps: low latency off, four encoder slots, a 300 us poll when all are busy. Histogram the time in acquire;
   try 6 or 8 slots.
5. Camera overlay on Linux VA-API is GPU->CPU->GPU per layer per frame (vaGetImage, blend, vaPutImage); on macOS a
   full CPU copy. VPP or Metal blending, or at least reusing the VAImage.
6. Windows: a new GPU texture and view per camera picture (compose.rs), and the preview renders the camera again on
   the CPU. One dynamic texture, camera uploaded once.
7. Linux NVENC has no zero-copy path (CUDA external memory would be the route); on hybrid laptops encoding on the
   compositor's GPU is usually better anyway.
8. VA-API imports and destroys a surface every frame, two blocking vaSyncSurface calls, no LTR.
9. macOS scaled output falls back to CPU conversion; ScreenCaptureKit could deliver the output size in NV12.
10. Smaller: the WGC pool holds 4 BGRA buffers (OBS uses 2); LTR does a blocking GPU readback; HEVC or AV1 on more
    platforms would help small-file targets (patents and compatibility: docs/CODEC-PATENTS.md).

## Hybrid-GPU caveats
- The AV1 probe uses the first display adapter, not the recorded one; so does the camera file's first choice.
- Linux takes the first render node that can encode but DMA-BUF modifiers from the first node with video processing.
- NVENC always uses CUDA device 0.

Not checked: every line of the larger files, the audio encoders and muxer, the software converter's SIMD.

## Fallback to the other chip (2026-12-24)

Laptop: Ryzen 9 8945HS, Radeon 780M drives the display, RTX 4060 has none. Probes used generated pictures only.

| Encoder (1080p / 4K, D3D11 input, ms per picture, one run) | H.264 | AV1 |
|---|---|---|
| AMD Media Foundation | 2.9 / 10.3 | 4.8 / 17.9 |
| NVIDIA Media Foundation | does not open (0x8000FFFF) | does not open |
| NVIDIA NVENC through CUDA, no export needed | 4.2 / 15.2 | not tried |

Decoded streams matched their sources (luma PSNR 27.0-27.2 dB for every encoder that opened, at QP 24).

NVIDIA's transform opens only in a process that Optimus has put on the NVIDIA chip (`NvOptimusEnablement`, or
`SHIM_MCCOMPAT` in the environment at start; setting it later does nothing). That moves the display output to the
NVIDIA adapter in DXGI for the whole process, so it is not used. NVENC needs neither.

Now: display adapter's Media Foundation encoder; then, per other chip, NVENC (NVIDIA) or Media Foundation, fed one
NV12 readback of the picture composed on the display adapter; then the processor. A route that fails while recording
may be tried once more; failing again within 30 s it is left out for 5 minutes.

Flip-model harness (15 s, moving picture, synthetic camera and sound), 3 interleaved runs each, medians [range].
The machine was busy with other work (processor 49-97 %, RTX 4060 up to 100 % from another program). "Lost" counts
pictures lost without the output rate explaining it.

| Route | fps | Lost | Stale repeats | Processor, % of a core | Private memory peak, MB |
|---|---|---|---|---|---|
| AMD (as before) | 30 | 12 [0-18] | 0 | 17 [17-22] | 191 [176-198] |
| NVENC | 30 | 6 [2-8] | 0 | 20 [18-20] | 382 [380-383] |
| software | 30 | 17 [4-19] | 0 | 125 [125-126] | 259 [257-262] |
| AMD (as before) | 60 | 1 [1-5] | 0 [0-1] | 25 [24-27] | 197 [195-197] |
| NVENC | 60 | 6 [0-17] | 0 | 25 [23-26] | 381 [381-383] |
| software | 60 | 48 [17-64] | 0 [0-1] | 163 [156-200] | 397 [261-398] |

The NVENC route costs about 190 MB more than the AMD one. To try next: an NVENC session on a Direct3D device
instead of a CUDA context.

GPU thread priority 7, alone or with a frame latency of 1, under a generated compute load on the 780M (60 fps, 4
runs each): stale repeats 14 [7-17] without, 8.5 [5-19] with priority, 15 [7-27] with both; unexplained losses 10.5
[8-11], 9 [8-16], 15 [13-18]. No clear gain, so neither is set.

Not tried: a real driver stall (only an injected failure: the recording went AMD, AMD, NVENC, three files, no
dropped frames), Intel graphics, a display on the NVIDIA chip, an external GPU, a remote session, 4K live.
