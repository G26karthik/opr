# Architecture

A modular monolith in Rust: one engine library, one desktop application, one benchmark crate.

```text
crates/engine   capture, composition, encoding, MP4; no UI
  session.rs    threads, clock, output file; the only place that knows all parts
  timeline.rs   host time -> media time, pauses and system sleep cut out
  schedule.rs   which ticks need a frame (static screens cost nearly nothing)
  camera/       shape masks, cropping, borders -> one premultiplied sprite
  soft/         CPU-only path: NV12 canvas, dirty rectangles, sprite blending
  audio.rs      mixer on the media timeline: gaps, drift, limiter
  mp4/          crash-tolerant hybrid MP4 writer and recovery
  platform/     one module per OS, all with the same functions
crates/app      user interface, settings, floating camera preview
crates/bench    deterministic workloads, quality metrics, competitor harness
```

## Data flow

```text
screen --+                    (video thread, one tick per frame interval)
camera --+-> VideoPath: adopt newest picture -> blend layers -> encode --+
                                                                         +-> bounded queue -> writer thread -> file
mic -----+                    (audio thread, every 10 ms)                |
system --+-> Mixer (media timeline) -> AAC ------------------------------+
```

## Contracts

- **Clock.** Every capture stamps data with the OS monotonic clock (`platform::now`). Only `Timeline`
  converts it to media time. Pauses and system sleep are cut there, once, for all streams.
- **Frames.** `FrameView` is a borrow, valid during the call that lends it. Strides are in bytes.
  NV12 is BT.709 limited range with even dimensions.
- **Layers.** Every overlay is a premultiplied BGRA sprite at an output position. Compositors only blend
  sprites in order, so new overlay kinds (annotations, privacy masks) need no compositor change. The
  floating camera preview shows the same sprite that is recorded.
- **Backpressure.** The video thread is a synchronous loop: adopt newest, compose, encode. A slow machine
  skips ticks and records fewer frames at an even pace; no raw frame is ever queued. The only queue
  holds encoded packets and is bounded.
- **Packets.** H.264 Annex B without B-frames (pts == dts); raw AAC packets of 1024 samples.
- **Output size** is fixed when the recording starts. A resized window is scaled to fit.
- **Failure.** Explicitly chosen devices must open, or the start fails with a clear message. After the
  start, nothing short of a full disk ends a recording: lost audio devices turn into silence and are
  reopened, a reset graphics driver continues in a second file.

## Decisions

