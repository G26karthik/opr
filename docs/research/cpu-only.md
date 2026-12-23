# Recording without a hardware encoder, on 2 to 4 processors

Measured 2026-12-23. On Windows the software path is Windows.Graphics.Capture into a WARP device, BGRA to NV12
on the CPU (`soft.rs`) and Microsoft's H.264 Encoder MFT (`SoftMft`).

## Change

`SoftMft` already replaces the encoder once with one at the default speed setting when encoding is slow
(windows.md, G). "Slow" was more than three quarters of the frame interval; it is now **more than half**. At 1080p
on two processors reading, converting and compositing a scrolling screen took 19 ms of 33 (means: 14.1, 3.6 and
1.6 ms), and the encoder 21 ms: it did not fit, and the old limit (25 ms) never fired.

## Provenance and method

- Harness `crates/engine/examples/presenter.rs` (its own nearly transparent window, synthetic camera, spoken fake
  microphone), 20 s per run, `--software`. Build ea8b2ee plus the harness commit of this change; "after" adds the
  limit. Binary SHA-256: before `584eee82a78a919e`, after `3e1d5b69fc50a9ed`.
- Ryzen 9 8945HS (8 cores, 16 logical processors), Windows 11. "2", "4": process affinity 0x3, 0xF (one and two
  cores with both threads), inherited by the whole harness, which also draws the screen and the camera there.
  These are fast Zen 4 cores: a real cheap processor is slower per core. Priority was not lowered.
- Effective fps: painted pictures found in the file per second. Lost: pressure (the engine's dropped counter rose)
  or unexplained. CPU: percent of one core, drawing and camera threads excluded. PSNR/SSIM: luma, median over every
  5th picture of the file against the same picture drawn again (`--render`), the band from 1/3 to 7/12 of the
  height, which the camera never covers.
- Medians of 2 runs, before / after alternating. Other work on the laptop was not controlled.

## Before / after

| size, asked | scene | processors | effective fps | lost, pressure | lost, unexplained | dropped | CPU % | private MB | MB per 20 s | PSNR dB | SSIM |
|---|---|---|---|---|---|---|---|---|---|---|---|
| 1080p30 | code | 2 | 13.1 / 13.2 | 1 / 0 | 0 / 2 | 3 / 2 | 66 / 61 | 191 / 192 | 1.05 / 1.13 | 46.6 / 46.6 | 0.9993 / 0.9993 |
| 1080p30 | code | 4 | 13.2 / 13.2 | 0 / 0 | 2 / 2 | 0 / 0 | 60 / 62 | 191 / 191 | 1.05 / 1.06 | 46.6 / 46.6 | 0.9993 / 0.9993 |
| 1080p30 | code | all | 13.2 / 13.3 | 0 / 0 | 2 / 0 | 0 / 0 | 59 / 57 | 191 / 191 | 1.05 / 1.05 | 46.6 / 46.6 | 0.9993 / 0.9993 |
| 1080p30 | motion | 2 | 25.9 / 27.4 | 11 / 12 | 130 / 92 | 10 / 6 | 100 / 90 | 191 / 194 | 3.54 / 4.40 | 44.3 / 43.9 | 0.9966 / 0.9954 |
| 1080p30 | motion | 4 | 29.2 / 29.6 | 2 / 0 | 78 / 82 | 1 / 0 | 110 / 109 | 192 / 191 | 3.44 / 3.51 | 43.9 / 43.9 | 0.9961 / 0.9960 |
| 1080p30 | motion | all | 29.2 / 29.5 | 0 / 0 | 94 / 86 | 0 / 0 | 107 / 116 | 191 / 192 | 3.76 / 3.71 | 43.9 / 44.1 | 0.9959 / 0.9967 |
| 720p30 | code | 2 | 12.9 / 12.9 | 0 / 0 | 2 / 2 | 0 / 0 | 33 / 31 | 112 / 112 | 0.62 / 0.62 | 44.5 / 44.5 | 0.9989 / 0.9988 |
| 720p30 | code | 4 | 12.9 / 12.9 | 0 / 0 | 2 / 1 | 0 / 0 | 30 / 32 | 112 / 112 | 0.63 / 0.63 | 44.5 / 44.5 | 0.9988 / 0.9988 |
| 720p30 | code | all | 12.8 / 12.9 | 0 / 0 | 2 / 1 | 0 / 0 | 29 / 31 | 112 / 112 | 0.62 / 0.62 | 44.4 / 44.5 | 0.9988 / 0.9988 |
| 720p30 | motion | 2 | 28.4 / 27.8 | 6 / 0 | 148 / 236 | 3 / 0 | 54 / 53 | 112 / 112 | 2.70 / 2.82 | 41.9 / 41.9 | 0.9968 / 0.9968 |
| 720p30 | motion | 4 | 28.2 / 29.8 | 0 / 0 | 107 / 48 | 0 / 0 | 50 / 52 | 112 / 113 | 2.65 / 2.51 | 41.7 / 41.8 | 0.9968 / 0.9967 |
| 720p30 | motion | all | 29.9 / 29.6 | 0 / 0 | 69 / 76 | 0 / 0 | 52 / 48 | 113 / 113 | 2.55 / 2.49 | 41.8 / 41.8 | 0.9967 / 0.9968 |
| 1080p60 | code | 2 | 13.2 / 13.2 | 0 / 1 | 0 / 0 | 34 / 16 | 72 / 65 | 192 / 192 | 1.28 / 1.31 | 46.6 / 46.4 | 0.9994 / 0.9992 |
| 1080p60 | code | all | 13.2 / 13.2 | 0 / 0 | 1 / 0 | 0 / 0 | 84 / 80 | 191 / 191 | 1.13 / 1.13 | 46.7 / 46.7 | 0.9995 / 0.9994 |
| 1080p60 | motion | 2 | 31.1 / 31.1 | 228 / 218 | 122 / 141 | 172 / 178 | 98 / 99 | 194 / 194 | 4.67 / 4.71 | 44.6 / 44.1 | 0.9956 / 0.9949 |
| 1080p60 | motion | all | 43.4 / 43.5 | 0 / 0 | 187 / 185 | 0 / 0 | 157 / 169 | 191 / 192 | 4.77 / 4.77 | 45.2 / 45.1 | 0.9964 / 0.9966 |

Unexplained loss varies widely between runs (720p motion on 2 processors, where the change never fires: 124 to 258),
so single differences there mean nothing.

The one cell the change is aimed at, 1080p30 motion on 2 processors, over five pairs (the three extra ones with the
default speed setting forced from the start): effective fps 23.2, 22.5, 23.4, 26.1, 25.6 before against 26.9, 27.5,
24.9, 28.8, 26.1; dropped 12, 25, 12, 8, 11 against 4, 1, 3, 3, 8. Every pair moved the same way.

**Cost where it fires:** larger files (motion at 1080p on 2 processors about 25 to 35 %, typing up to 13 %) and up to
about 0.6 dB PSNR. It did not show on 4 or all processors at 30 fps, or at 720p. At 60 fps a computer now switches
above 8.3 ms per frame instead of 12.5.

## What else was tried

The real MFT on 120 rendered frames, 1080p scrolling, QP 24, ms per frame / bytes / PSNR:

| setting | 2 processors | all 16 | bytes | PSNR |
|---|---|---|---|---|
| speed 50 (normal) | 17.1 | 7.4 | 595514 | 48.55 |
| speed 0 or 33 (the fallback) | 13.0 to 13.8 | 5.6 to 6.1 | 672713 | 48.17 |
| 1 worker thread | 21.0 | 25.9 | 493410 | 49.05 |
| 4 worker threads | 16.4 | 9.8 | 529234 | 48.67 |
| low latency off | 14.6 (p95 34) | 3.9 | 493951 | 49.06 |
| CABAC off | 16.1 | 6.8 | 841838 | 48.55 |

- `AVEncNumWorkerThreads`: nothing over the default (as windows.md found). CABAC stays.
- **Low latency off** is the next candidate: 15 to 47 % less time (mean) and 17 to 35 % smaller files on scrolling,
  typing and video. Not taken: the encoder then holds frames back. How many was not measured; on a mostly still
  screen they could be seconds old, which matters for crash recovery and saved replays, and per-frame quantiser and
  key requests would have to be checked.
- Speed 100 gave a stream that compared at 7.9 dB (cause not looked into); OPR does not use it.
- A rule that lowers the frame rate was not added: the recording loop already skips to the newest picture when it is
  behind, at full resolution.
- Still on the table at 1080p: the WARP readback (14 ms mean, 25 ms p95 when scrolling on 2 processors; 4 ms at
  720p), which runs on the encoding thread. Overlapping it with the encode is the next thing to try. This laptop has a
  GPU composing the desktop, so the figure may differ on a computer without one.

## Not measured

A slower processor; a computer without a GPU; the packaged app; Linux (a Cisco `libopenh264-2.7.0` is present in
WSL, but the harness is Windows only); 1440p and 4K.

## Which software encoder can be shipped (codec-licensing.md)

- Microsoft's H.264 MFT is part of Windows; OPR distributes no encoder there. Windows N editions need the Media
  Feature Pack (background knowledge, not checked here).
- OpenH264: Cisco's royalty cover applies only to Cisco's own binary, downloaded separately to the user's device,
  which the user can turn off, with the notice "OpenH264 Video Codec provided by Cisco Systems, Inc." and the licence
  text shown. OPR's Linux build does this.
- x264 is GPL, which does not fit OPR's MIT or Apache-2.0 licence; not used.
