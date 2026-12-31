# An adaptive, hardware-aware engine: what was tried, what was kept (2026-12-20)

This note answers the "adaptive, hardware-aware recording engine" brief. Each section says what OPR does now, what was measured on this
laptop, and what is still open. Hardware: Ryzen 9 8945HS, Radeon 780M (drives the display, driver 32.0.22042.8003),
RTX 4060 Laptop (driver 32.0.16.2147), Windows 11 build 26300. Every number below is from that one machine; nothing here
is a claim about other hardware.

## 1. Encoder selection

- Windows: the hardware Media Foundation encoder of the adapter that owns the display, chosen in `open_video`
  ([video/mod.rs](../../../crates/engine/src/platform/windows/video/mod.rs)). AV1 that fails to open falls back to H.264 on the
  same chip; any GPU failure other than a closed source or a refused permission falls back to the CPU path
  (`WgcCpu` plus the software MFT, `SoftwarePath`), and the reason is kept for the log.
- The NVIDIA encoder MFT refuses to open (0x8000FFFF) in this Optimus process, which does not export
  `NvOptimusEnablement`, so the AMD encoder is used. Opening NVENC directly on Windows was not done; Linux already has a
  direct NVENC path ([nvenc.rs](../../../crates/engine/src/platform/linux/nvenc.rs)).
- Not done, and why: picking the encoder by load (the idle GPU, the one with free memory). The display adapter needs no
  copy across GPUs; an encoder on the other GPU would add a cross-adapter copy per frame, and no measurement here shows
  it pays. Next experiment if wanted: NVENC-direct on the RTX with a shared texture, measuring copy time and power.

## 2. Long-term references

- H.264 on every vendor, AV1 on AMD only (`long_term()` in [encode.rs](../../../crates/engine/src/platform/windows/video/encode.rs)).
  AMD AV1 A/B scene: 1,632,432 to 1,411,565 bytes (-13.5 %), 180 of 180 frames decode, PSNR 52.60 to 52.62 dB.
  H.264: 5,699,660 to 4,189,863 bytes, 34.33 to 37.06 dB ([compression.md](compression.md) 10.2).
- Delayed allocation (ask for the slots only after the self-test): H.264 peak memory 94 MB early, 90 MB late, 83 MB with
  none; AV1 with a late request crashed the driver (0xc0000005). Not used: 4 MB is not worth a path that crashes one codec.
- What decides when a slot is kept and used is [refs.rs](../../../crates/engine/src/refs.rs): a big change (by damage area)
  checks a thumbnail against the kept pictures, so alt-tab back and forth reuses a reference instead of a key frame.

## 3. Screen-content tools in hardware (palette, intra block copy)

D3D12 video encode exposes AV1 screen-content tools through `D3D12_FEATURE_VIDEO_ENCODER_SUPPORT1` and the AV1 codec
configuration flags. A scratch probe (`CheckFeatureSupport`, not part of OPR) found:

| GPU | AV1 supported flags | Palette | Intra block copy |
|---|---|---|---|
| Radeon 780M | 0x809900 | yes | no |
| RTX 4060 Laptop | 0x1099400 (required 0x11400) | no | no |

- The Media Foundation AV1 MFT that OPR uses has no switch for either tool, so palette is reachable here only through a
  D3D12 encode backend, and on one of the two GPUs.
- Chromium's D3D12 AV1 delegate
  ([d3d12_video_encode_av1_delegate.cc](https://chromium.googlesource.com/chromium/src/+/main/media/gpu/windows/d3d12_video_encode_av1_delegate.cc))
  carries the screen-content and intra-block-copy flags into the frame header when the driver reports them; how it
  drives palette was not visible in what was read. Background:
  [Chrome D3D12 video encoding](https://developer.chrome.com/blog/d3d12-video-encoding),
  [D3D12 AV1 encoding spec](https://microsoft.github.io/DirectX-Specs/d3d/D3D12_Video_Encoding_AV1.html),
  [driver docs](https://learn.microsoft.com/windows-hardware/drivers/display/video-encoding-d3d12-av1),
  [AV1 tool description](https://aomedia.org/docs/AV1_ToolDescription_v11-clean.pdf).
- Decision: a D3D12 backend stays deferred under the criteria in [native-pipelines.md](native-pipelines.md) (a capability
  log from real machines plus a measured win in a prototype). The capability half now exists for two GPUs; the win does
  not. Next experiment, cheap and offline: encode the bench clips with a software AV1 encoder with and without its
  screen-content tools (palette on, intra block copy off, to match the 780M) and measure bytes at equal quality. Only a
  clear gain justifies the D3D12 work.

## 4. Damage-aware capture

| Platform | Source of changed regions | Used for |
|---|---|---|
| Windows | WGC `DirtyRegionMode::ReportOnly` (whole picture still rendered), up to 64 rectangles merged across skipped frames, cut to the crop | the copy into OPR's own texture when the pool surface cannot be sampled (changed boxes only, a full recopy every `REFRESH`); the change area |
| Linux X11 | XDamage | CPU conversion of dirty rectangles only; change area |
| Linux Wayland | PipeWire `SPA_META_VideoDamage` (16 rectangles), periodic full copy | copy and conversion; change area |
| macOS | `SCStreamFrameInfoDirtyRects`: measured on a hosted Mac (scale 1) to be in the delivered picture's pixels, scaled with it and relative to a region; a Retina display is not measured | change area on the NV12 surface path; CPU conversion of changed rectangles only on the BGRA path, full conversion every 5 s |

The change area feeds the scheduler ([schedule.rs](../../../crates/engine/src/schedule.rs): a small change can take a
finer quantiser) and the long-term references (above). The windows.md measurement still holds for a dirty-region GPU
composition: at 1:1 the conversion is 0.6 to 0.8 ms, so there is little left to cut there.

## 5. Caching the encoder self-test by driver version

`Encoder::test()` encodes a few frames right after open. It catches an encoder that opens and then produces nothing (that
open then fails, and `open_video` falls back to the CPU path), and it decides whether the encoder honours the
quantiser (`cqp`; if not, quality is set by scale and the name says so).

Measured (AMD, 1080p60): `open_video` 264 to 359 ms; on the critical path the encoder open is 132 to 202 ms and the
self-test 40 to 70 ms, running beside capture and composer setup (62 to 82 ms). A cache key from `GetDesc1` and the
driver version costs about 0.4 ms.

Not built:
- The saving is at most 40 to 70 ms, and only when the 3 s countdown is off (it is on by default and hides the whole open).
- It removes the only check that routes an encoder failing at encode time to the CPU path. A failure mid-recording
  reopens through the same `open_video`, so with a cached "good" entry it would reopen the broken encoder until the
  reopen timeout and lose that part of the recording.
- Making it safe needs a file, invalidation on any encode failure, and storing `cqp`: more code and more ways to be
  wrong than 70 ms is worth. Prewarming an encoder while idle was also rejected: it holds about 90 MB of GPU memory and
  costs power while nothing records.
- Revisit if: a driver is seen with a self-test far slower than this one, or a no-countdown start becomes the default.

## 6. Defaults and the software fallback

- Defaults ([settings.rs](../../../crates/app/src/settings.rs)): H.264, 30 fps, automatic quality, 3 s countdown. H.264 plays
  everywhere; AV1 is smaller on this AMD chip but its default is an owner decision, not one made here.
- Software fallback: the CPU path converts BGRA to NV12 with AVX2 and dirty rectangles where the platform reports them,
  and uses up to 4 threads only above 6 Mpx. Not measured: machines without AVX2, or with only WARP.
