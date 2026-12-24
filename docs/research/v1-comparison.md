# v1 branch against v0.1.3 and the 0.1.4 candidate

Measured 2026-12-24 on one laptop (Windows 11, Ryzen 9 8945HS, AMD 780M drives the display) with synthetic windows, camera
and sound only. Other work kept the processor at 41 to 96 % during the frame runs, so small differences are scatter.
`rc` is b0f204c, `v1` is 05e3d35 (the only later code change, 1e7b8fd, touches Linux only).

## Packaged app, screen only (1080p30, H.264, no camera or sound; two recordings a run, 4 runs, alternating)

| | v0.1.3 | rc | v1 |
|---|---|---|---|
| peak private MB while recording | 115.1 to 134.8 | 94.0 to 95.7 | 89.8 to 92.6 |
| private MB after a recording | 61.3 to 73.8 | 22.2 to 25.2 | 22.2 to 25.0 |
| frames in each file | 301 | 301 | 301, once 298 |

The rc to v1 difference is below the 5 MB that count as evidence between two programs (memory-camera-audio.md).

## Whole presenter session (test-device builds; camera, microphone and system sound in separate tracks; 3 runs each)

| | rc | v1 |
|---|---|---|
| peak private MB | 141.6, 141.6, 142.1 | 138.8, 137.2, 137.2 |
| face against sound at the start, ms (minus: picture late) | -31, -31, -13 | +14, +12, +13 |
| screen against sound, ms | not readable with this harness | -7, -7, -7 |
| text PSNR / SSIM | 42.5 / 0.998 | 42.7 / 0.998 |
| camera VMAF | 78.1 | 78.0 |
| speech SNR, dB | 35.8 | 35.7 |

The synthetic camera has no delay here; av-sync.md has the runs with one. In one of the 3 v1 runs 59 of 808 camera pictures
were shown twice and as many skipped; an earlier rc run had 34. Both programs do it when camera and recording tick in step.
v0.1.3 has no test devices.

## Frame delivery (flip-model source, 1080p, 4 runs, medians; rc engine with the new harness)

| scene, output, encoder | lost rc / v1 | repeats rc / v1 | motion errors rc / v1 | peak MB rc / v1 |
|---|---|---|---|---|
| video60, 60, AMD | 61.5 / 4.5 | 90.5 / 15.5 | 42 / 31.5 | 201 / 197 |
| video60, 30, AMD | 11.5 / 2.5 | 4.5 / 0.5 | 62 / 119.5 | 194 / 190.5 |
| video60, 60, software | 110.5 / 47.5 | 47 / 6.5 | 140.5 / 104.5 | 256 / 267.5 |
| code, 60, AMD | 0 / 0 | - | 51 / 26.5 | 198.5 / 197.5 |

Worse in v1: motion errors when a 60 a second source is recorded at 30, and memory with the software encoder. v0.1.3 has no
presenter and cannot run this. Processor time per picture is level (4.0, 6.4, 35 and 13 ms).

SHA-256: v1 opr.exe `520f0b8891de679fc5fbf807af786dd6377f1185de9e64aa815a7ee6d80e3895`, v1 presenter
`c4915db9076e5f445ff431a0b46da25e4071a9807ded2b0099ebdb5d2528a38d`, rc presenter with the new harness
`678a540614babacc19960b6c6e9588821950c327bb76fee6a4b2c0bf1541c629`.
