<a href="README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="media/strip-dark.svg"><img src="media/strip-light.svg" width="176" alt="All OPR documentation"></picture></a>

# Architecture

A modular monolith in Rust: one engine library, one desktop application, one benchmark crate. Capture, blend the camera in, encode with what the system has, write an MP4 that survives a crash.

**On this page:** [Layout](#layout) · [Data flow](#data-flow) · [Contracts](#contracts) (what every part may rely on) · [Decisions](#decisions) (with their evidence and what was rejected)

## Layout

- `crates/engine`: capture, composition, encoding, MP4; no UI
  - `session.rs`: threads, clock, output file; the only place that knows all parts
  - `timeline.rs`: host time to media time, pauses and system sleep cut out
  - `schedule.rs`: when a frame is needed and at which quality (static screens cost nearly nothing)
  - `camera/`: shape masks, cropping, borders, into one premultiplied sprite
  - `soft/`: CPU-only path: NV12 canvas, dirty rectangles, sprite blending
  - `audio.rs`: mixer on the media timeline: gaps, drift, limiter
  - `voice.rs`: optional levelling of the voice at the microphone
  - `mp4/`: crash-tolerant hybrid MP4 writer, recovery, and cuts at any frame
  - `preview.rs`: the floating camera bubble; its window is in `platform/`
  - `platform/`: one module per OS, all with the same functions
- `crates/app`: user interface, settings
- `crates/bench`: deterministic workloads, quality metrics, competitor harness

## Data flow

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="media/flow-dark.svg">
    <img src="media/flow-light.svg" width="560" alt="Screen and camera go to the video thread, which adopts the newest picture, blends the layers and encodes. Microphone and system sound go to the audio thread, which every 10 ms mixes them on the media timeline and encodes AAC or Opus. Both feed one bounded queue; the writer thread writes it to the file.">
  </picture>
</p>

## Contracts

- **Clock.** Every capture stamps data with the OS monotonic clock (`platform::now`). Only `Timeline`
  converts it to media time. Pauses and system sleep are cut there, once, for all streams.
- **Frames.** `FrameView` is a borrow, valid during the call that lends it. Strides are in bytes.
  NV12 is BT.709 limited range with even dimensions.
- **Layers.** Every overlay is a premultiplied BGRA sprite at an output position. Compositors only blend
  sprites in order, so new overlay kinds (annotations, privacy masks) need no compositor change. The
  floating camera preview shows the same sprite that is recorded.
- **Own windows.** Windows and macOS keep the application's windows out of the recording (`platform::can_hide_windows`).
  X11 and Wayland cannot: there the camera bubble does not exist, and the toolbar sits outside the recorded area or
  starts minimised. Wayland offers no window or area choice, the portal's dialog picks the source. On macOS the
  bubble is a non-activating panel on the main thread. ScreenCaptureKit's application filter leaves it out only
  if the process had a window when the recording began (measured on a hosted Mac), so the panel is also marked as
  not to be shared.
- **Backpressure.** The video thread is a synchronous loop: adopt newest, compose, encode. Frames are taken when
  they appear, on average not faster than the chosen rate; a slow machine records fewer of them and no raw
  frame is ever queued. The only queue
  holds encoded packets and is bounded.
- **Packets.** H.264 Annex B without B-frames (pts == dts); raw AAC packets of 1024 samples (Linux: Opus packets of 960 samples at 48 kHz).
- **Output size** is fixed when the recording starts. A resized window is scaled to fit.
- **Failure.** Explicitly chosen devices must open and the file must be writable, or the start fails with a
  clear message. After the start, lost audio devices turn into silence and are reopened, and a reset
  graphics driver is given 60 s to return and continues in a second file, as does a stream whose parameters change. A full disk, a closed window or
  a driver that stays away end the recording; the file is completed in every case, at the latest 5 s after
  the stop even if a driver hangs.
- **Pointer log (opt-in).** Settings, Advanced -> "Mouse movements in a file" writes `name.pointer.csv`
  beside the recording, sampled in the video loop. The format is documented in `crates/engine/src/pointer.rs`: media-time
  ms (pauses not counted), output-video pixels after crop and scale, one row per change of position or of the left or right
  button. Windows reads GetCursorPos and GetAsyncKeyState, X11 XQueryPointer; Wayland offers no pointer position to a
  recorder, so there the file holds the header and sizes only. macOS code is written but has not been compiled. Cut writes the
  matching part of the log; rename and delete follow the recording.
- **Silence.** Packets that hold only digital silence are replaced with a 6-byte one (`audio::Silence`), which saves
  58 MB per hour while system audio is recorded and nothing plays.
- **Audio position.** Audio packets are numbered from media time 0 and the file exists before the first of them,
  so no sound can be lost or shifted by a slow video encoder.

## Decisions

### Shared engine, native adapters

**Hybrid: shared engine, thin native adapters.**

- Why: Zero-readback path costs 18% of one core at 1080p ([research note](dev/research/windows.md)); OS codecs need no bundled libraries
- Rejected: GStreamer/FFmpeg/libobs: tens of MB, LGPL/GPL obligations, no gain for this feature set

### No hardware encoder: shared CPU path

**Windows without a hardware encoder: capture to system memory, shared CPU path (soft.rs).**

- Why: Typing 42% of one core against 76%, moving camera 59% against 146% at 1080p30
- Rejected: Direct3D composition on the software device (WARP)

### Codecs come from the system

**OS encoders on Windows and macOS; on Linux VA-API/NVENC, else OpenH264 and Opus loaded at run time (nothing compiled in).**

- Why: Present on every system or loaded after the user agrees, licensed by the OS vendor or Cisco ([research note](dev/research/codec-licensing.md))
- Rejected: x264: GPL

### Which encoder is used

**Windows: the display adapter's hardware encoder, then another adapter's (NVENC on NVIDIA), then the processor; two quick failures leave one out for 5 minutes (video/routes.rs).**

- Why: A stalled driver or a chip without an encoder no longer means two cores of software encoding ([research note](dev/research/hw-accel-audit.md))
- Rejected: Running the whole GPU pipeline on the other adapter: NVIDIA's Media Foundation transform does not open there

### Own rate control

**The scheduler chooses the QP of every frame and holds its own bitrate cap by raising it. The cap is soft: a burst passes, the raise is limited (18 steps), and Maximum and Custom have none. An encoder that takes no QP per frame gets its nearest quality setting (Apple's software encoder: a bitrate).**

- Why: No hardware encoder honoured an 8 Mbit/s target on dense text (10.6-19.3 measured); bitrate modes cost 10-250% more bytes at equal text quality ([research note](dev/research/compression.md)); per-frame QP was exact on AMD and NVIDIA
- Rejected: Encoder rate control

### No refining of settled pictures

**No refinement of settled pictures unless the cap had made them coarser.**

- Why: It saves 23% on slides but costs 10-32% on typing and documents
- Rejected: Always refining

### Variable frame rate

**Variable frame rate, unchanged screens are not encoded.**

- Why: 0.41-0.60x the bytes of constant 30 fps at equal quality, about 0.2x on static and typing content
- Rejected: Constant frame rate

### Own MP4 writer

**Own hybrid MP4 writer.**

- Why: After a crash everything up to the last written fragment stays playable (about the last second is lost, about ten after a power cut), finishing needs no remux, same on all systems
- Rejected: Media Foundation / AVFoundation writers: no recovery, three behaviours

### One sprite renderer

**One sprite renderer for preview and recording.**

- Why: What is seen is what is recorded; GPU and CPU compositors only blend
- Rejected: Camera shaders per platform

### Slint, software renderer

**Slint with software renderer.**

- Why: 176 ms start, 6 MB private memory, works without OpenGL ([research note](dev/research/ui.md))
- Rejected: egui/glow: 387 ms, 68 MB, fails without OpenGL; egui/wgpu: 244 MB

### Licence

**MIT OR Apache-2.0 for our code.**

- Why: All engine dependencies are permissive. Slint is used under its royalty-free licence, which requires the AboutSlint notice in every binary
- Rejected: GPL
