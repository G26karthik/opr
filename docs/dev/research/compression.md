# Compression strategy: measured results

Workstream: encoders. Machine: Ryzen 9 8945HS, Radeon 780M (AMF), RTX 4060 Laptop (NVENC), Windows 11 build 26300, ffmpeg 2025-06-26 gyan full build (libx264 core 165, libvmaf, AMF, NVENC, MF), openh264 crate 0.9.10 (Cisco OpenH264 built from source, BSD-2). All content is **synthetic** (generator in `crates/bench`), 1920x1080, 30 fps, 20 s per clip, 4:2:0 limited-range BT.709 unless stated. Measured 2026-12-12/13 while other agents kept the machine at 30-100 % CPU: bitrates and qualities are deterministic and reproducible, **timings are not** (see section 5).

## 0. Decisions (numbers are in the sections below)

1. **Rate control: constant QP / constant quality per tier. No CBR, VBR-peak, QVBR.** AMF vbr_peak/cbr needed 2-3.5x the bytes of x264 for the same text quality and collapse under VFR; NVENC cbr loses 0.08 SSIM-edge under VFR. A max-bitrate cap is an engine-side safety net (section 4), not the control loop.
2. **Variable frame rate (skip unchanged frames, true timestamps): ship it.** Static/typing content: 0.2-0.5x the bytes of 30 fps CFR at the same QP with HW encoders, same text quality (section 3a). Moving content: no gain, no loss. Never combine with CBR/VBR.
3. **GOP: max keyframe interval 10 s (Auto), 20 s (Compact), 5 s (High, Maximum, Custom), counted in frames; at most 30 s apart in time, so a still screen (one repeat about every 1.03 s) gets one about every 31 s (`schedule.rs` test).** On screen content almost all bytes are the keyframes: 2 s GOP costs 1.5-2.0x the bytes of 5 s; 20 s saves 24-42 % vs 5 s; text quality moves by <0.002 SSIM-edge (section 3c). Keep scene-cut keyframes.
4. **Encoder preference at equal text quality (edge-SSIM); bytes relative to x264 veryfast `-threads 1` (<1 = smaller)**, on codetyping+browserscroll (S2) and the four text scenes (S4): SVT-AV1 0.71x (S2, but 2-4x the CPU of x264 veryfast); NVENC p7 0.92x (S2); openh264 screen usage 0.97x (S2) but 1.34x (S4); NVENC p5 1.36x (S2), 1.18x (S4); AMF quality preset 1.39x (S2), AMF balanced 1.58x (S4); MF software 1.80x (S4); openh264 camera usage 1.86x (S4). **openh264 must use SCREEN_CONTENT_REAL_TIME.** NVENC wants the slowest preset: p7 halves the bytes of p5 on scrolling at the same QP (492 vs 913 kbps at QP 32). x264 is GPL: reference only, not shippable.
5. **Static refinement (high QP in motion, re-encode sharp after 200 ms): do not ship in v1.** (Measured again on the real hardware encoder in section 8: a refinement below the base quantiser after a hard cut gives 0.001-0.002 at rest for 4-12 % on slides and scrolling; not adopted. Automatic's quantiser is 24 now, section 8.3.) Helps hard-cut content (slides: 15-24 % fewer bytes at equal text quality, x264 and openh264), ~0 on local edits, negative or zero on scrolling (openh264 -23 %, x264 -3 %). Not testable on HW encoders through ffmpeg (no per-frame QP).
6. **Limited range (16-235) stays the default.** Full range costs +3-13 % bytes at the same QP and does not improve text metrics. 4:2:0 is the dominant text-quality loss (section 3d); nothing in H.264 High 4:2:0 fixes it.
7. **Pitfall found: x264 frame threading (default on many cores) doubles the bitrate on scrolling content at the same CRF** (1175 vs 551 kbps, equal quality, browserscroll). openh264 through the crate encodes single-threaded in practice (section 5).

## 1. Test content (crates/bench)

`opr-bench gen <scene> <w> <h> <fps> <seconds> --pix nv12|bgra|i420 [--range limited|full] [--threads N]` writes raw frames to stdout. The library API is pure: `Scene::new(kind, w, h, seed)`, `scene.render(frame_index, fps, &mut bgra, stride)`, `scene.dirty(frame_index, fps) -> Vec<Rect>` (deviation from the brief: `dirty` takes fps, scenes are time based). Fonts: JetBrains Mono and IBM Plex Sans, both SIL OFL 1.1, bundled with licences in `crates/bench/assets`. A unit test checks that every pixel that changes between two frames lies inside a reported dirty rect, for all 7 scenes, and that rendering is deterministic.

| scene | content | frames with any change (20 s, 30 fps) | mean dirty area when changed |
|---|---|---|---|
| staticdoc | document page, blinking caret | 6.2 % | 0.0 % (caret) |
| codetyping | dark editor, coloured Rust-like code, typing 7-14 cps, pauses, caret, scroll when full | 19.7 % | 2.9 % |
| slides | 6 slides (text, photo, code, chart, diagram, table), hard cut every 4.5-5.5 s, one 0.9 s fade | 4.8 % | 100 % |
| browserscroll | browser chrome + long page (text, photos, code, buttons), scroll bursts 0.45-1.1 s with 0.8-3.2 s pauses | 23.9 % | 92 % |
| desktop | wallpaper, 3 windows, window drag, context menu with hover, cursor | 52.1 % | 3.2 % |
| rapidmotion | panning gradients, 5 moving discs, per-frame sensor-like noise (sd about 3 levels) | 100 % | 100 % |
| webcamoverlay | codetyping + moving circular noisy camera view (sd about 12 levels) | 100 % | 4.6 % |

Generator cost at 1080p (single thread, measured while the machine was 30-100 % busy, so these are upper bounds): render median 2.6-6.7 ms per frame for the five UI scenes, 6-7 ms webcam, 12-13 ms rapidmotion (p99 up to 50 ms under load). BGRA to NV12 conversion is the expensive part (single thread 32-87 ms under load; 4 threads about 4 ms on a quiet machine, `gen --threads`). 1080p60 live display therefore needs BGRA output only, or the multi-threaded conversion. Not verified on an idle machine.

Webcam caveat: the noisy circle creates many "edge" blocks, so webcamoverlay text-metric values are lower and less meaningful than for the other scenes.

## 2. Metrics and matching

* **SSIM-edge, PSNR-edge, GMS-edge** (`metrics.rs`): luma blocks of 8x8 whose reference Sobel L1 gradient reaches 128 (a step of at least 32 levels) are "edge blocks" (text, icons, borders; on average 1.6 % of the frame for rapidmotion, 5.7-8.1 % slides/staticdoc, 11-19 % codetyping/browserscroll/desktop/webcam). SSIM (8x8 windows), PSNR and gradient-magnitude similarity (GMSD, c = 170) are computed only inside them, per frame, then averaged over **all 600 frames of the CFR timeline the viewer sees** (VFR streams are decoded with `fps=30`). `*_w5` columns are the mean of the worst 5 % frames.
* **SSIM (ffmpeg, all pixels) and VMAF** (`vmaf_v0.6.1`, every 5th frame). VMAF is reported but not trusted for screen content: it rates text-heavy clips 92-96 while edge-SSIM still moves 0.96-0.995, and it saturates at 100 for the MF encoder on rapidmotion although SSIM is 0.94. Full-range VMAF numbers are invalid (ffmpeg range tagging of the reference) and omitted.
* **Equal-quality bitrate**: each encoder gets 4-6 RD points per scene. Quality tiers are the x264 veryfast `-threads 1` points at CRF 30 / 26 / 22 (Compact / Auto / High). For every other encoder the bitrate at the same edge-SSIM (or VMAF) is interpolated log-linearly between its two neighbouring points; geometric mean over scenes and the 3 tiers. "-" means the measured range did not bracket the tier (not measured, not zero).
* Per-job rows: `crates/bench/results/*.csv` (rd, vfr, refine, refine_t1, refine_oh, gop, range, chroma, cpu).

## 3. Results

### 3.0 Equal-quality bitrate per encoder (rd.csv)

#### Relative bitrate at matched quality vs x264 veryfast -threads 1 (geometric mean over scenes x 3 quality tiers; <1 = smaller file; '-' = not measured on all scenes of the set)

| encoder | config | S2 ssim_edge | S2 vmaf | S4 ssim_edge | S4 vmaf | V ssim_edge | V vmaf |
|---|---|---|---|---|---|---|---|
| svtav1 | p10 | 0.71 | - | - | - | - | - |
| svtav1 | p12 | 0.71 | - | - | - | - | - |
| nvenc | cqp_p7 | 0.92 | 0.89 | - | - | - | - |
| oh264 | screen_q | 0.97 | 1.02 | 1.34 | 1.42 | 1.49 | - |
| av1_amf | cqp_bal | 0.98 | 1.00 | - | - | - | - |
| x264 | veryfast_t1 | 1.00 | 1.00 | 1.00 | 1.00 | 1.00 | 1.00 |
| x264 | medium_t1 | - | - | 1.04 | - | - | - |
| av1_nvenc | cqp_p5 | 1.18 | 1.06 | - | - | - | - |
| nvenc | cqp_p1 | 1.18 | - | - | - | - | - |
| nvenc | cqp_p5 | 1.36 | 1.23 | 1.18 | 1.14 | 0.90 | 0.63 |
| amf | cqp_qual | 1.39 | 1.46 | - | - | - | - |
| nvenc | vbr_cq_p5 | 1.50 | - | 1.29 | - | - | - |
| x264 | medium | 1.51 | 1.29 | 1.26 | 1.12 | 0.92 | 0.58 |
| x264 | veryfast | 1.59 | 1.54 | 1.26 | 1.24 | 1.04 | 1.04 |
| x264 | medium_still | 1.67 | - | - | - | - | - |
| mf | quality | 1.75 | 1.54 | 1.80 | 1.68 | 1.65 | 1.56 |
| mf | quality_remote | 1.75 | 1.54 | - | - | - | - |
| amf | cqp_bal | 1.85 | 2.00 | 1.58 | 1.69 | 1.20 | 1.58 |
| oh264 | camera_q | 1.88 | 2.50 | 1.86 | 2.02 | - | - |
| amf | cqp_ll | 2.57 | 2.77 | - | - | - | - |
| amf | vbr_peak | 3.53 | 3.31 | - | - | - | - |
| amf | cbr | - | - | - | - | - | - |
| amf | qvbr | - | - | - | - | - | - |
| nvenc | vbr_cq_p5_saq | - | - | - | - | - | - |
| x264 | ultrafast | - | - | - | - | - | - |


S2 = codetyping + browserscroll (all configs), S4 = staticdoc + codetyping + slides + browserscroll, V = desktop + rapidmotion + webcamoverlay (core configs only). Rows are comparable only within a column. "x264 veryfast" without `_t1` is ffmpeg default threading (24 threads here): it is 1.59x worse than `-threads 1` on S2 and about equal on non-scrolling scenes.

Kbps needed to match the x264 veryfast (-threads 1) CRF 26 text quality, per scene:

#### kbps needed to match x264 veryfast crf26 text quality (ssim_edge) per scene

| encoder | config | browserscroll | codetyping | desktop | rapidmotion | slides | staticdoc | webcamoverlay |
|---|---|---|---|---|---|---|---|---|
| svtav1 | p10 | 370 | 77 | - | - | - | - | - |
| svtav1 | p12 | 370 | 77 | - | - | - | - | - |
| nvenc | cqp_p7 | 483 | 103 | - | - | - | - | - |
| oh264 | screen_q | 506 | 105 | 234 | 2587 | 270 | 96 | 1744 |
| av1_amf | cqp_bal | 711 | 89 | - | - | - | - | - |
| x264 | veryfast_t1 | 550 | 103 | 202 | 1685 | 105 | 97 | 1044 |
| x264 | medium_t1 | - | 109 | - | - | 111 | 100 | - |
| av1_nvenc | cqp_p5 | 664 | 118 | - | - | - | - | - |
| nvenc | cqp_p1 | 679 | 116 | - | - | - | - | - |
| nvenc | cqp_p5 | 1008 | 103 | 179 | 1318 | 110 | 98 | 1293 |
| amf | cqp_qual | 864 | 124 | - | - | - | - | - |
| nvenc | vbr_cq_p5 | 1150 | 111 | - | - | 115 | 110 | - |
| x264 | medium | 1196 | 109 | 201 | 1482 | 116 | 100 | 1001 |
| x264 | veryfast | 1389 | 103 | 204 | 1818 | 104 | 97 | 1044 |
| x264 | medium_still | 1307 | 115 | - | - | - | - | - |
| mf | quality | 1562 | 109 | 244 | 3057 | 333 | 101 | 1830 |
| mf | quality_remote | 1562 | 109 | - | - | - | - | - |
| amf | cqp_bal | 1423 | 136 | 224 | 1615 | 170 | 102 | 1496 |
| oh264 | camera_q | 1644 | 122 | - | - | 283 | 121 | - |
| amf | cqp_ll | 1751 | 183 | - | - | - | - | - |
| amf | vbr_peak | 3369 | 163 | 308 | - | - | 161 | - |
| amf | cbr | - | 174 | - | - | - | - | - |
| amf | qvbr | - | - | - | - | - | - | - |
| nvenc | vbr_cq_p5_saq | - | 200 | - | - | - | - | - |
| x264 | ultrafast | 2063 | - | - | - | - | - | - |


Findings:
* **NVENC** constqp: p7 hq 0.92x, p1 ll 1.18x, p5 hq 1.36x on S2 (not monotonic: p5 is worse than p1 on scrolling); p5 is 1.18x on S4 and 0.90x on V. At the same QP p7 uses 46 % fewer bytes than p5 on scrolling with equal edge-SSIM; p7 was not run on slides/desktop. `vbr -cq` is 10-15 % worse than constqp (1.29x vs 1.18x on S4); spatial-AQ made it worse (1.8x on codetyping, 2 points only). Encode wall time for the 20 s clip was 4-12 s for every preset (dominated by file reads and machine load, so no preset cost is visible here).
* **AMF** is the weakest hardware H.264 here: cqp balanced 1.58x (S4); the quality preset (usage high_quality) recovers about 25 % of that (1.39x vs 1.85x on S2); lowlatency 2.57x; vbr_peak 3.53x; CBR is 1.7x on codetyping (the only scene run) and QVBR (3 points on codetyping, 83 kbps whatever the bitrate target, ssim_edge 0.976, **40 s to encode a 20 s clip**) did not reach the tiers. AMF CQP bitrate is nearly flat on static content (144 vs 146 kbps at QP 20 vs 24 on codetyping): bytes there are keyframes and per-frame overhead, so a higher QP saves little.
* **openh264 SCREEN_CONTENT_REAL_TIME**: 0.92x on scrolling (506 vs 550 kbps), 1.0x on typing, 2.6x on slides (270 vs 105 kbps; hard cuts and the fade), 1.5x on video-like content. **CAMERA usage costs 1.86x on S4 against 1.34x for screen usage** (screen usage is 28 % smaller overall; per scene 1.05x on slides, 1.16-1.26x on typing/doc, 3.2x on scrolling: 1644 vs 506 kbps). In screen mode the library switches adaptive quant and background detection off (it prints warnings).
* **MF (Microsoft software H.264 MFT, `-hw_encoding 0`)**: 1.80x on S4; scenario display_remoting changes nothing. Last-resort fallback only.
* **AV1 references** (screen-content tools on): SVT-AV1 0.71x on S2 (the best number measured), av1_amf 0.98x, av1_nvenc 1.18x. SVT-AV1 preset 10 and preset 12 produced bit-identical files at every point (suspicious, unverified why). SVT-AV1 costs 2-4x the CPU of x264 veryfast (section 5).

### 3a. Variable frame rate (vfr.csv)

Same encoder settings, input either all 600 frames (CFR 30 fps, duplicates for static frames) or only frames that differ (ffmpeg `mpdecimate=hi=0:lo=0:frac=0` with `-fps_mode vfr`; it keeps exactly the frames the generator's dirty rects mark, 119 of 600 on codetyping). Scenes: staticdoc, codetyping, slides, browserscroll. Ratio below 1 = VFR smaller.

#### VFR (skip unchanged frames) vs CFR 30 fps: bitrate ratio and quality change, per encoder/config (median over scenes x points)

| encoder | config | n | kbps vfr/cfr median | min..max | d ssim_edge median | d vmaf median |
|---|---|---|---|---|---|---|
| amf | cbr | 8 | 0.25 | 0.14..0.37 | -0.0211 | -6.59 |
| amf | cqp_bal | 8 | 0.48 | 0.19..0.92 | -0.0004 | 0.85 |
| amf | vbr_peak | 8 | 0.25 | 0.14..0.37 | -0.0211 | -6.59 |
| mf | quality | 8 | 0.60 | 0.21..0.91 | -0.0005 | 1.02 |
| nvenc | cbr_p5 | 8 | 0.17 | 0.06..0.26 | -0.0798 | -15.51 |
| nvenc | cqp_p5 | 8 | 0.41 | 0.20..0.82 | -0.0011 | -0.05 |
| nvenc | vbr_cq_p5 | 8 | 0.44 | 0.17..0.78 | -0.0035 | -0.13 |
| x264 | veryfast | 12 | 0.57 | 0.30..1.01 | 0.0040 | 1.25 |


* Constant-QP modes: median 0.41-0.60x bytes, 0.2x on staticdoc/codetyping, 0.8-1.0x on browserscroll; text quality unchanged (-0.001 SSIM-edge for NVENC/AMF, **+0.004 for x264**, cause not investigated).
* **CBR/VBR-peak + VFR is harmful**: NVENC cbr -0.08 SSIM-edge, AMF -0.02 (rate control no longer sees a constant frame rate).
* Caveat: x264 numbers for browserscroll use default threading (inflated baseline). Players that assume CFR (some editors) may need a CFR re-mux; not tested.

### 3b. Static refinement (refine*.csv)

Mechanism: frames whose dirty area is >0 are "motion" and coded at QP_motion; once content has been unchanged for the hold time (200 ms = 6 frames unless noted) one frame is re-encoded at QP_refine; all other frames keep their QP. Compared against a curve of constant QPs on the same stream; quality = time-weighted mean over the 600 viewer frames; saving = 1 - kbps / (constant-QP kbps at the same quality). "a15" = only frames with at least 15 % of the screen dirty count as motion.

How it was driven: x264 through `-x264-params zones=...` (per-frame forced QP; `qpfile` is CLI-only and is rejected by libx264 in ffmpeg), aq off, mbtree off, no B-frames, GOP 150; and **through the openh264 crate** per frame with `SetOption(ENCODER_OPTION_SVC_ENCODE_PARAM_EXT)` (RC-off mode with min/max/layer QP re-pinned before every frame; no IDR is forced; in RC quality mode later QP changes are silently ignored, found by bit-identical outputs). Hardware encoders: not tested (per-frame QP is not reachable through ffmpeg; the native APIs allow it, unverified).

openh264 (SCREEN_CONTENT_REAL_TIME, shippable), QP_motion 36 / QP_refine 24, hold 200 ms; "a15" equals plain on slides and scrolling (every change there is large) and removes the loss on small-edit scenes (typing, document):

| scene | strategy | kbps | ssim_edge | saving @ssim_edge | @gms_edge | @vmaf | @psnr_edge | worst-5% frames ssim_edge: strategy vs constant QP at same kbps |
|---|---|---|---|---|---|---|---|---|
| browserscroll | a15_m36_r24_h200 | 605 | 0.9904 | -23% | -17% | -5% | -10% | 0.962 vs 0.990 |
| browserscroll | m36_r24_h200 | 605 | 0.9904 | -23% | -17% | -5% | -10% | 0.962 vs 0.990 |
| codetyping | a15_m36_r24_h200 | 116 | 0.9930 | +0% | +0% | +0% | +0% | 0.993 vs 0.993 |
| codetyping | m36_r24_h200 | 123 | 0.9846 | -32% | -30% | -38% | -23% | 0.951 vs - |
| desktop | a15_m36_r24_h200 | 281 | 0.9961 | +2% | +2% | +3% | +2% | 0.994 vs 0.995 |
| desktop | m36_r24_h200 | 242 | 0.9956 | +13% | +14% | +13% | +13% | 0.992 vs 0.992 |
| slides | a15_m36_r24_h200 | 232 | 0.9914 | +23% | +27% | +34% | +35% | 0.951 vs 0.971 |
| slides | m36_r24_h200 | 232 | 0.9914 | +23% | +27% | +34% | +35% | 0.951 vs 0.971 |
| staticdoc | a15_m36_r24_h200 | 110 | 0.9971 | +0% | +0% | +0% | +0% | 0.997 vs 0.997 |
| staticdoc | m36_r24_h200 | 118 | 0.9964 | -10% | -10% | -10% | -9% | 0.993 vs 0.996 |

x264 veryfast `-threads 1` (valid x264 baseline), same strategy, browserscroll and slides only:

| scene | strategy | kbps | ssim_edge | saving @ssim_edge | @gms_edge | @vmaf | @psnr_edge | worst-5% frames ssim_edge: strategy vs constant QP at same kbps |
|---|---|---|---|---|---|---|---|---|
| browserscroll | a15_m36_r24_h200 | 670 | 0.9908 | -3% | -1% | +8% | +2% | 0.960 vs 0.984 |
| browserscroll | m36_r24_h200 | 670 | 0.9908 | -3% | -1% | +8% | +2% | 0.960 vs 0.984 |
| slides | a15_m36_r24_h200 | 104 | 0.9916 | +23% | +29% | +5% | +31% | 0.954 vs 0.976 |
| slides | m36_r24_h200 | 104 | 0.9916 | +23% | +29% | +5% | +31% | 0.954 vs 0.976 |

(The first x264 run used default threading and showed +23 % on browserscroll; that was the frame-threading artefact above and is withdrawn; its rows stay in refine.csv.) Other strategies tried (motion QP 32-44, refine QP 20-26, hold 100/400/600 ms) are in the CSVs; none changed the picture. Conclusion: +23 % on slides (both encoders), ~0 with the a15 gate on typing and document scenes (-10 to -32 % without it), +13 % on the desktop scene without the gate (+2 % with), -23 % for openh264 and -3 % for x264 -threads 1 on scrolling. Scene-dependent; not worth shipping in v1; revisit as "refine only after full-screen cuts" and verify per encoder.

### 3c. GOP length (gop.csv)

Bitrate relative to GOP 150 (5 s), same setting, median over codetyping, slides, browserscroll, desktop (x264 browserscroll has the threading issue, effect direction unchanged):

#### GOP length: bitrate relative to GOP 150 (5 s) at the same encoder setting (median over scenes)

| encoder | config | GOP 2 s (60) | 5 s (150) | 10 s (300) | 20 s (600) | d ssim_edge 60/600 | d vmaf 60/600 |
|---|---|---|---|---|---|---|---|
| amf | cqp_bal | 1.53 | 1.00 | 0.83 | 0.76 | 0.0001/-0.0003 | 0.03/-0.09 |
| nvenc | cqp_p5 | 1.82 | 1.00 | 0.73 | 0.58 | 0.0001/-0.0009 | 0.18/-0.34 |
| nvenc | vbr_cq_p5 | 1.75 | 1.00 | 0.75 | 0.66 | 0.0004/-0.0018 | 0.25/-0.63 |
| x264 | medium | 1.99 | 1.00 | 0.79 | 0.69 | 0.0005/-0.0009 | 0.15/-0.19 |
| x264 | veryfast | 1.96 | 1.00 | 0.79 | 0.71 | 0.0013/-0.0019 | 0.31/-0.65 |

per scene, x264 veryfast crf26 and nvenc cqp p5 qp28: kbps by GOP (60/150/300/600)

```
browserscroll  nvenc  cqp_p5        1538     1207     1096     1031
browserscroll  x264   veryfast      1466     1176     1210     1126
codetyping     nvenc  cqp_p5         275      127       77       52
codetyping     x264   veryfast       224      103       63       43
desktop        nvenc  cqp_p5         497      232      148      106
desktop        x264   veryfast       431      204      132       97
slides         nvenc  cqp_p5         232      154      127      108
slides         x264   veryfast       190      105       99       99
```

Text quality is flat (±0.002 SSIM-edge). Seek cost is not measured: worst case is decoding GOP/2 frames on average (150-300 frames at 10 s), well under 1 s on a desktop CPU (unverified on a student laptop).

### 3d. Range and chroma (range.csv, chroma.csv)

Full range, same QP, text metrics against a same-range reference (ignore the VMAF columns: invalid for full range, see section 2):

#### Limited (16-235) vs full (0-255) range, same encoder settings (metrics vs same-range reference)

| scene | encoder | point | kbps lim | kbps full | ratio | ssim_edge lim | full | psnr_edge lim | full | vmaf lim | full |
|---|---|---|---|---|---|---|---|---|---|---|---|
| browserscroll | nvenc cqp_p5 | qp24 | 1668 | 1806 | 1.08 | 0.9974 | 0.9979 | 40.1 | 39.5 | 97.7 | 86.8 |
| browserscroll | nvenc cqp_p5 | qp30 | 1070 | 1156 | 1.08 | 0.9924 | 0.9939 | 35.7 | 35.6 | 96.4 | 85.8 |
| browserscroll | x264 veryfast | crf22 | 1663 | 1880 | 1.13 | 0.9944 | 0.9952 | 36.0 | 36.1 | 96.0 | 85.7 |
| browserscroll | x264 veryfast | crf28 | 966 | 1090 | 1.13 | 0.9836 | 0.9862 | 31.4 | 31.2 | 92.8 | 82.7 |
| codetyping | nvenc cqp_p5 | qp24 | 147 | 156 | 1.06 | 0.9968 | 0.9967 | 41.0 | 40.3 | 95.1 | 65.3 |
| codetyping | nvenc cqp_p5 | qp30 | 115 | 122 | 1.06 | 0.9926 | 0.9931 | 38.5 | 38.2 | 93.4 | 64.5 |
| codetyping | x264 veryfast | crf22 | 126 | 130 | 1.03 | 0.9944 | 0.9946 | 38.6 | 38.7 | 94.9 | 64.2 |
| codetyping | x264 veryfast | crf28 | 93 | 96 | 1.04 | 0.9849 | 0.9844 | 35.2 | 34.8 | 91.3 | 62.4 |
RGB error caused by the conversion itself (no codec), mean of 7 scenes, 3 frames each; "edge" = text-edge pixels, "coloured edge" = edge pixels with saturation >= 64:

| variant | PSNR all (dB) | PSNR edge | PSNR coloured edge | mean abs error coloured edge (levels) | coloured-edge pixels with any channel error > 16 |
|---|---|---|---|---|---|
| 4:4:4 limited | 56.4 | 54.1 | 52.5 | 0.4 | 0 % |
| 4:4:4 full | 57.1 | 55.1 | 53.5 | 0.3 | 0 % |
| 4:2:0 limited (nearest chroma upsample) | 44.4 | 30.7 | 23.6 | 9.6 | 40 % |
| 4:2:0 limited (bilinear) | 43.7 | 30.2 | 22.7 | 13.4 | 68 % |
| 4:2:0 full | same as limited to 0.1 dB | | | | |

Full range changes edge PSNR by -0.7 to +0.1 dB after coding; chroma subsampling costs 23 dB (text edges) to 29 dB (coloured text edges) before any compression. Per-scene rows in chroma.csv. 4:4:4 H.264 (High 4:4:4 Predictive) was not encoded: no hardware decode guarantee, unverified.

## 4. Recommended defaults

Settings that reach the text quality of x264 CRF 30 / 26 / 22 (median over text scenes, interpolated; ssim_edge matching; range over scenes in brackets):

#### Setting that matches the x264 veryfast text quality tiers (median over text scenes; [min..max]); ssim_edge matching

| encoder | config | Compact (=crf30) | Auto (=crf26) | High (=crf22) | n scenes |
|---|---|---|---|---|---|
| amf | cqp_bal | 31.5 [30..33] | 28.1 [26..29] | 24.2 [22..25] | 5 |
| amf | cqp_ll | 30.1 [28..32] | 25.9 [24..28] | - | 2 |
| amf | cqp_qual | 31.7 [30..34] | 27.6 [26..29] | 23.7 [22..25] | 2 |
| av1_amf | cqp_bal | - | 128.2 [113..143] | 97.4 [82..113] | 2 |
| av1_nvenc | cqp_p5 | - | 122.6 [103..142] | - | 2 |
| mf | quality | 49.0 [46..54] | 62.1 [61..65] | 75.2 [74..80] | 5 |
| mf | quality_remote | 50.1 [46..54] | 62.8 [61..65] | 77.4 [75..80] | 2 |
| nvenc | cqp_p1 | 36.1 [36..36] | 31.8 [32..32] | 27.0 [27..27] | 2 |
| nvenc | cqp_p5 | 37.4 [35..40] | 32.5 [31..34] | 29.1 [27..29] | 5 |
| nvenc | cqp_p7 | - | 32.4 [32..32] | 27.6 [27..28] | 2 |
| nvenc | vbr_cq_p5 | - | 34.4 [34..36] | 30.6 [30..32] | 4 |
| oh264 | camera_q | 31.7 [30..32] | 27.9 [26..29] | 23.6 [23..26] | 4 |
| oh264 | screen_q | 31.5 [30..33] | 28.2 [26..30] | 24.1 [23..28] | 5 |
| svtav1 | p10 | - | 57.0 [56..58] | 46.8 [46..48] | 2 |
| svtav1 | p12 | - | 57.0 [56..58] | 46.8 [46..48] | 2 |
| x264 | medium | 32.6 [31..34] | 29.1 [27..30] | 25.2 [23..26] | 5 |
| x264 | medium_still | - | 27.4 [27..28] | 22.7 [23..23] | 2 |
| x264 | medium_t1 | 33.4 [32..34] | 29.1 [29..29] | 25.3 [24..25] | 3 |
| x264 | ultrafast | - | - | 28.8 [27..31] | 2 |
| x264 | veryfast | 29.9 [28..30] | 26.0 [24..26] | 22.0 [20..22] | 5 |
| x264 | veryfast_t1 | 30.0 [30..30] | 26.0 [26..26] | 22.0 [22..22] | 5 |

Proposed defaults (H.264, 4:2:0 limited BT.709, CQP, VFR, scene-cut keyframes on). GOP = max keyframe interval.

| encoder | Compact | Auto | High Quality | notes |
|---|---|---|---|---|
| NVENC H.264 | constqp QP 37, p7 hq | QP 32, p7 hq | QP 28, p7 hq | Compact QP from p5 matching, Auto/High from p7; p7 not measured on slides/desktop; B-frames and lookahead left at defaults |
| AMF H.264 | cqp QP 32, usage high_quality + quality preset | QP 28 | QP 24 | balanced and quality presets need about the same QP; the quality preset is about 25 % smaller; expect 1.4-1.9x the bytes of x264 -threads 1 |
| openh264 | screen usage, QP 32 | QP 28 | QP 24 | RC-off / quality mode with min = max QP; encoder is effectively single-threaded |
| MF software | quality 49 | quality 62 | quality 75 | last resort, +80 % bytes |
| x264 (reference only, GPL) | veryfast CRF 30 | CRF 26 | CRF 22 | -threads 1 |
| GOP (all) | 20 s | 10 s | 5 s | counted in frames; at most 30 s apart, about 31 s on a still screen |
| mean-bitrate cap at 1080p30 (scale with pixels x fps) | 3 Mbit/s | 6 Mbit/s | 12 Mbit/s | about 2x the measured means of the noisy video-like scenes at that tier (AMF/openh264: Compact 1.3-2.7, Auto 2.3-3.3, High 4.1-5.7 Mbit/s); peaks not measured, unverified |

How to enforce the cap: raise QP by 2 when a 1-s window exceeds the cap (engine-side), because AMF/NVENC rate-control modes cost more bytes at equal quality (vbr -cq about +10-15 % on NVENC, AMF vbr_peak 3.5x).

## 5. Rough CPU cost of the software encoders

1080p30, 600 frames from a pre-generated NV12 file (generation excluded), pinned to 2 or 4 logical CPUs on distinct physical cores (affinity 0x5 / 0x55), 3 repetitions, median [min..max]. cpu-s = user+kernel seconds of the encoder for the 20 s clip, fps = 600 / encoder wall time. **The machine was 30-90 % busy with other work throughout, so wall-clock fps varies 2-5x between repetitions; cpu-s varies about +-40 %.** Treat as order of magnitude. kbps shows what the thread count does to compression (x264 frame threading).

#### Software encoder cost at 1080p30 (600 frames), median of reps [min..max]; fps = 600 / encoder wall time

| scene | encoder | config | threads (affinity) | cpu-s | fps | kbps | load% at start | reps |
|---|---|---|---|---|---|---|---|---|
| browserscroll | mf | quality65_sw | 2 | 16.6 [15.7..18.9] | 69 [61..72] | 1650 | 31 | 3 |
| browserscroll | mf | quality65_sw | 4 | 18.5 [18.4..20.2] | 119 [110..121] | 1650 | 23 | 3 |
| browserscroll | oh264 | camera_rt_med | 2 | 6.0 [3.6..6.9] | 84 [57..176] | 1885 | 63 | 3 |
| browserscroll | oh264 | camera_rt_med | 4 | 5.0 [3.2..7.0] | 113 [84..180] | 1885 | 64 | 3 |
| browserscroll | oh264 | screen_rt_low | 2 | 12.9 [7.9..13.1] | 43 [25..75] | 571 | 69 | 3 |
| browserscroll | oh264 | screen_rt_low | 4 | 11.5 [10.1..14.2] | 43 [41..58] | 571 | 44 | 3 |
| browserscroll | oh264 | screen_rt_med | 2 | 13.5 [8.0..14.0] | 41 [18..63] | 579 | 68 | 3 |
| browserscroll | oh264 | screen_rt_med | 4 | 13.7 [10.9..14.4] | 41 [30..52] | 579 | 78 | 3 |
| browserscroll | svtav1 | p12 | 2 | 33.8 [30.8..37.1] | 22 [12..31] | 763 | 78 | 3 |
| browserscroll | svtav1 | p12 | 4 | 34.5 [19.3..38.9] | 55 [49..115] | 763 | 54 | 3 |
| browserscroll | x264 | faster | 2 | 22.8 [15.4..33.6] | 47 [22..73] | 566 | 36 | 3 |
| browserscroll | x264 | faster | 4 | 30.4 [26.5..30.7] | 60 [46..75] | 726 | 57 | 3 |
| browserscroll | x264 | medium | 2 | 25.8 [17.0..33.1] | 41 [14..67] | 624 | 62 | 3 |
| browserscroll | x264 | medium | 4 | 32.5 [27.7..34.0] | 55 [41..69] | 786 | 67 | 3 |
| browserscroll | x264 | superfast | 2 | 16.1 [10.2..19.0] | 65 [52..111] | 834 | 72 | 3 |
| browserscroll | x264 | superfast | 4 | 21.4 [16.2..23.9] | 88 [59..130] | 1064 | 70 | 3 |
| browserscroll | x264 | ultrafast | 2 | 11.2 [8.4..16.2] | 96 [49..132] | 1391 | 59 | 3 |
| browserscroll | x264 | ultrafast | 4 | 14.8 [13.2..15.3] | 126 [115..131] | 1532 | 66 | 3 |
| browserscroll | x264 | veryfast | 2 | 17.9 [11.6..21.5] | 59 [48..96] | 552 | 62 | 3 |
| browserscroll | x264 | veryfast | 4 | 19.5 [17.1..23.7] | 92 [60..108] | 690 | 42 | 3 |
| rapidmotion | mf | quality65_sw | 2 | 21.3 [21.3..25.8] | 54 [45..55] | 4989 | 34 | 3 |
| rapidmotion | mf | quality65_sw | 4 | 27.2 [25.1..27.6] | 85 [84..93] | 4989 | 28 | 3 |
| rapidmotion | oh264 | camera_rt_med | 2 | 15.7 [14.5..18.0] | 37 [33..39] | 3974 | 74 | 3 |
| rapidmotion | oh264 | camera_rt_med | 4 | 18.0 [16.4..18.5] | 32 [31..37] | 3974 | 63 | 3 |
| rapidmotion | oh264 | screen_rt_low | 2 | 14.7 [11.0..15.2] | 39 [32..52] | 3786 | 76 | 3 |
| rapidmotion | oh264 | screen_rt_low | 4 | 14.0 [13.6..14.2] | 41 [38..43] | 3786 | 62 | 3 |
| rapidmotion | oh264 | screen_rt_med | 2 | 16.6 [16.5..20.8] | 34 [28..36] | 3823 | 78 | 3 |
| rapidmotion | oh264 | screen_rt_med | 4 | 19.9 [18.5..23.5] | 29 [18..31] | 3823 | 60 | 3 |
| rapidmotion | svtav1 | p12 | 2 | 43.2 [38.7..44.6] | 24 [24..29] | 849 | 71 | 3 |
| rapidmotion | svtav1 | p12 | 4 | 44.4 [43.5..49.9] | 47 [39..49] | 849 | 61 | 3 |
| rapidmotion | x264 | faster | 2 | 56.4 [55.8..62.2] | 16 [15..17] | 1683 | 68 | 3 |
| rapidmotion | x264 | faster | 4 | 56.4 [52.3..63.5] | 19 [19..21] | 1679 | 74 | 3 |
| rapidmotion | x264 | medium | 2 | 73.1 [69.3..77.1] | 14 [13..14] | 1388 | 64 | 3 |
| rapidmotion | x264 | medium | 4 | 76.7 [72.5..99.7] | 18 [5..20] | 1383 | 76 | 3 |
| rapidmotion | x264 | superfast | 2 | 29.6 [15.5..31.2] | 33 [14..68] | 2849 | 51 | 3 |
| rapidmotion | x264 | superfast | 4 | 28.8 [25.7..34.2] | 47 [40..50] | 2828 | 77 | 3 |
| rapidmotion | x264 | ultrafast | 2 | 15.8 [10.2..15.9] | 63 [19..113] | 3192 | 32 | 3 |
| rapidmotion | x264 | ultrafast | 4 | 19.1 [16.5..20.4] | 95 [89..112] | 3184 | 57 | 3 |
| rapidmotion | x264 | veryfast | 2 | 45.2 [41.5..48.0] | 18 [17..18] | 1687 | 46 | 3 |
| rapidmotion | x264 | veryfast | 4 | 47.9 [44.9..52.6] | 21 [19..22] | 1680 | 62 | 3 |

Reading (medians): x264 veryfast on 2 cores uses 18 cpu-s per 20 s clip on scrolling (about 0.9 core, 59 fps) and 45 cpu-s on the noisy rapidmotion (2.3 cores, 18 fps, below real time); on 4 threads 20 / 48 cpu-s, 92 / 21 fps, and **bitrate rises 25 % on scrolling (690 vs 552 kbps) because of frame threading**. x264 ultrafast is 11-16 cpu-s and 96-126 fps on scrolling but 2.5x the bytes (1391 vs 552 kbps). openh264 screen mode: 13-14 cpu-s and 41 fps on scrolling, 17-20 cpu-s and 29-34 fps on rapidmotion (borderline real time on one core of this Zen 4 part), no gain from 4 threads (single slice); camera usage is 2.5x cheaper (5-6 cpu-s) but 2.9x the bytes on scrolling. MF software: 17-19 cpu-s, 69-119 fps on scrolling, 21-27 cpu-s on rapidmotion. SVT-AV1 preset 12: 34-44 cpu-s, 22-55 fps. A student laptop will be slower than this Zen 4 part by an unmeasured factor (unverified): when the real-time ratio would fall under about 1.5x, drop to openh264 low complexity or a hardware encoder; do not use x264-style frame threading on scrolling content.

## 6. Unknowns and next experiments

* Real screen recordings (not synthetic) and real webcam footage: the generator is a model; absolute bitrates will differ, the ranking is what is claimed.
* HW encoder per-frame QP (NVENC NV_ENC_PIC_PARAMS rcParams, AMF per-frame properties) and ROI/dirty-rect QP maps are untested; static refinement and "encode only dirty regions at high quality" need them.
* NVENC and AMF B-frame/lookahead/preanalysis settings, AMF pre-encode and VBAQ, were left at defaults except where listed; AMF's large deficit may be partly settings (try preanalysis, high_quality + vbaq, 2-pass).
* Seek latency, fMP4 fragment boundaries versus keyframes, and crash recovery with a 10-20 s GOP are not measured.
* Peak (not mean) bitrate under the proposed caps, and cap enforcement through QP feedback, are not measured.
* SVT-AV1 identical output for presets 10 and 12 should be investigated before drawing AV1 conclusions.
* 4K and 60 fps scaling is not measured (all runs 1080p30).

## 7. Reproduce

```
set CARGO_TARGET_DIR=C:\Users\<you>\.cache\opr-target\encoders
cd crates\bench && cargo build --release && cargo test --release
set PYTHONUTF8=1
python scripts\run_experiments.py rd --set core --scenes staticdoc,codetyping,slides,browserscroll
python scripts\run_experiments.py rd --set lite --scenes desktop,rapidmotion,webcamoverlay
python scripts\run_experiments.py rd --set extra2 --scenes codetyping,browserscroll
python scripts\run_experiments.py rd --set prio            # x264 -threads 1 anchor + QP 40 points
python scripts\run_experiments.py refine|refine_t1|refine_oh|vfr|gop|range|chroma|cpu
python scripts\analyze.py rd|tiers|vfr|refine|refine_oh|gop|range|chroma|cpu
```
Environment overrides: `FFMPEG`, `OPR_BENCH_BIN`, `OPR_BENCH_WORK` (work dir for 1.8 GB NV12 reference files). Finished job ids are skipped, so interrupted runs resume. `opr-bench plan|dirty|metric|chroma|oh264|affinity|speed` are documented by `opr-bench` without arguments.

Sources used: openh264 crate 0.9.10 and openh264-sys2 source (SetOption behaviour, RC modes), ffmpeg encoder help for the AMF/NVENC/MF/SVT-AV1 option names, x264 zones syntax (libx264 via ffmpeg `-x264-params zones=`). All numbers above come from the CSVs in `crates/bench/results`; anything marked unverified was not measured.

## 8. Quantiser of Automatic, measured without a screen

Measured 2026-12-13 on the machine of the header (Radeon 780M drives the display and encodes; RTX 4060 Laptop second; Microsoft software encoder). Question: Automatic (QP 28) saved bytes where they are cheap and lost sharpness that costs almost nothing, so can it be sharper, and where do the bytes have to be saved?

### 8.1 Method

`crates/bench/scripts/offline.py` renders a scene (`opr-bench gen`, 1920x1080, 30 fps, 20 s, with the frame marker the live player draws), feeds the pictures to the engine's real `Scheduler` on a virtual clock (changed = the picture differs from the previous one) and to its real Windows encoder (the ignored test `offline` in `crates/engine/src/platform/windows/video/offline.rs`: the compositor's shader conversion and the Media Foundation encoder of the AMD or NVIDIA adapter, or `SoftwarePath` with the Microsoft encoder), decodes the stream with ffmpeg and compares what a viewer sees with the exact picture (`opr-bench metric --pts`: a frame stays on screen until the next one, 600 comparisons per clip). "Rest" is the pictures that have not changed for at least 0.5 s; "worst 5 %" is the mean of the lowest 5 % of the 600 pictures. The comparison encoder is ffmpeg's `h264_amf` at CQP 24 for every one of the 600 pictures ("OBS-like"). Its sharpness is within 0.0003 of the live OBS numbers on the five text scenes and 0.001 on fast motion; its files are 10-27 % smaller than the live OBS files on the text scenes and 3 % larger on fast motion, so it is a close but not identical stand-in. All kbit/s below are video only, over 20 s, without container.

Check against the live benchmark (live: 15 s file, SSIM averaged over the recorded pictures; offline: the video stream, SSIM averaged over the recorded pictures, column `ssim_coded`), kbit/s / SSIM-edge:

| scene | live Automatic | offline Automatic | live High | offline High |
|---|---|---|---|---|
| staticdoc | 41 / 0.9946 | 21 / 0.9946 | 47 / 0.9974 | 26 / 0.9974 |
| codetyping | 50 / 0.9859 | 31 / 0.9858 | 60 / 0.9936 | 40 / 0.9935 |
| slides | 197 / 0.9858 | 139 / 0.9869 | 291 / 0.9912 | 213 / 0.9919 |
| browserscroll | 1268 / 0.9924 | 1237 / 0.9928 | 1796 / 0.9959 | 1745 / 0.9962 |
| desktop | 125 / 0.9937 | 129 / 0.9936 | 212 / 0.9971 | 205 / 0.9970 |
| rapidmotion | 2106 / 0.9695 | 2100 / 0.9698 | 3837 / 0.9753 | 3872 / 0.9754 |

The sharpness agrees within 0.0011 on all twelve pairs (0.0004 or better on ten). Scrolling, desktop and fast motion agree within 3 % in size. The document and typing are 19-21 kbit/s smaller offline, slides 27-29 %: the live file also holds the audio packets (2.6 kbit/s of silence), the container (about 10 kbit/s), and the first picture of the scene, which weighs more in 15 s than in 20 s. A live run of the final build (below) reproduces the High numbers of the old run: 46 / 0.9974, 60 / 0.9936, 282 / 0.9912, 1843 / 0.9959, 213 / 0.9971, 3862 / 0.9753 (old: 47, 60, 291, 1796, 212, 3837, same sharpness).

**The live benchmark averages over the recorded pictures, which penalises frame skipping.** A recorder that writes every picture counts a fade of 27 pictures 27 times; OPR writes each once, and the sharp picture that stays for seconds also once. Slides for Automatic (before): 0.9869 offline by that average, 0.9918 by the time each picture is on screen, 0.9923 at rest. `live.py` now also writes `ssim_edge_t` and `psnr_edge_t`, weighted by the time each picture is shown, and `video_kbps` and `audio_kbps`, which separate the two tracks of the file.

### 8.2 Automatic before and now, against OBS-like CQP 24

kbit/s / SSIM-edge over the whole timeline (AMD):

| scene | OBS-like CQP 24 | Automatic before (QP 28) | Automatic now | High | Compact |
|---|---|---|---|---|---|
| staticdoc | 99 / 0.9974 | 21 / 0.9946 | 26 / 0.9974 | 26 / 0.9974 | 19 / 0.9876 |
| codetyping | 114 / 0.9936 | 31 / 0.9858 | 40 / 0.9935 | 40 / 0.9935 | 25 / 0.9736 |
| slides | 256 / 0.9951 | 139 / 0.9918 | 187 / 0.9947 | 213 / 0.9949 | 97 / 0.9837 |
| browserscroll | 1855 / 0.9967 | 1237 / 0.9937 | 1330 / 0.9954 | 1745 / 0.9967 | 938 / 0.9868 |
| desktop | 234 / 0.9969 | 129 / 0.9936 | 163 / 0.9970 | 205 / 0.9970 | 98 / 0.9860 |
| rapidmotion | 3863 / 0.9755 | 2100 / 0.9698 | 2133 / 0.9699 | 3872 / 0.9754 | 1682 / 0.9592 |
| webcamoverlay | 3980 / 0.9875 | 2593 / 0.9718 | 2609 / 0.9750 | 4010 / 0.9874 | 1190 / 0.9376 |
| avsync | 33 / 0.9999 | 32 / 0.9998 | 32 / 0.9998 | 32 / 0.9998 | 36 / 0.9971 |

SSIM-edge of the pictures at rest:

| scene | OBS-like CQP 24 | Automatic before | Automatic now | High |
|---|---|---|---|---|
| staticdoc | 0.99736 | 0.99463 | 0.99737 | 0.99737 |
| codetyping | 0.9936 | 0.98581 | 0.99349 | 0.99349 |
| slides | 0.99538 | 0.99226 | 0.99522 | 0.99519 |
| browserscroll | 0.99687 | 0.9941 | 0.9961 | 0.99693 |
| desktop | 0.99691 | 0.99364 | 0.99703 | 0.99699 |

Before, Automatic was 0.003 to 0.008 softer than CQP 24 on every text scene at rest and saved 18-37 % of the bytes of High (21 against 26 kbit/s on the document, 129 against 205 on the desktop): little in absolute terms, a lot in sharpness. Now it is within 0.0003 of CQP 24 at rest on the document, typing, slides and desktop, and smaller than the OBS-like file on every scene (by 27-74 % on the text scenes, 3 % on the flash scene).

### 8.3 H1: High's quantiser when little changes, 28 only while much changes

Automatic starts at QP 24. A second debt with the mechanism of the cap, but at 1/8 of its rate (0.78 Mbit/s at 1080p30; the same burst of half a second, one step per further third of a second), adds up to 4 steps while the picture is settling. When it has settled, the existing refinement returns to QP 24. Compact and High are unchanged (same sizes and sharpness on all eight scenes). Grid, kbit/s / SSIM-edge over the timeline:

| setting | slides | scrolling | fast motion | webcam over code |
|---|---|---|---|---|
| base (today, QP 28) | 139 / 0.9918 | 1237 / 0.9937 | 2100 / 0.9698 | 2593 / 0.9718 |
| QP 24, no ease | 213 / 0.9949 | 1734 / 0.9967 | 3866 / 0.9754 | 3963 / 0.9874 |
| ease rate 1/2 cap | 213 / 0.9949 | 1635 / 0.9960 | 3260 / 0.9748 | 3343 / 0.9827 |
| 1/4 | 207 / 0.9948 | 1475 / 0.9957 | 2182 / 0.9702 | 2649 / 0.9753 |
| 1/8 (chosen) | 187 / 0.9947 | 1330 / 0.9954 | 2133 / 0.9699 | 2609 / 0.9750 |
| 1/16 | 178 / 0.9946 | 1316 / 0.9954 | 2116 / 0.9698 | 2598 / 0.9749 |
| 1/8, 5 steps | 184 / 0.9947 | 1253 / 0.9950 | 2013 / 0.9676 | 2227 / 0.9695 |
| 1/8, 6 steps | 182 / 0.9946 | 1200 / 0.9947 | 1978 / 0.9653 | 1894 / 0.9631 |

- QP 24 alone restores the sharpness but almost doubles fast motion (3866 against 2100 kbit/s): the cap of 6 Mbit/s is far above what these scenes need, so it never acts. A rate of 1/2 or 1/4 of the cap comes too late for scrolling (QP 24: 17 Mbit/s over half a second, 4.4 Mbit/s over 2 s).
- At 1/8 and 4 steps fast motion keeps today's size (+1.6 %, same SSIM) and so does the webcam scene (+0.6 %, 0.003 sharper). Scrolling is 7.5 % larger and 0.0017 sharper over the timeline (0.0020 at rest), where the line between today's Automatic and High would give 0.0006 for that size. Slides are 12 % smaller than with QP 24 alone (the fade between slides takes the steps), 0.0002 less sharp. 1/16 gives nearly the same.
- 5 or 6 steps shrink the heavy scenes further, but sharpness falls faster than size (fast motion -0.0022 for -4 %), because noisy content has a steep curve. 4 steps is QP 28, the value Automatic used there before.

The same code on NVENC (effort 100) and on the Microsoft software encoder, kbit/s / SSIM-edge (NVENC and software "now" were measured with the same parameters in a build with temporary knobs; on AMD that build and the final code gave identical results):

| scene | NVENC before | NVENC now | NVENC High | software before | software now | software High |
|---|---|---|---|---|---|---|
| staticdoc | 22 / 0.9950 | 26 / 0.9975 | 26 / 0.9975 | 24 / 0.9947 | 29 / 0.9974 | 29 / 0.9974 |
| codetyping | 30 / 0.9868 | 40 / 0.9940 | 40 / 0.9940 | 38 / 0.9867 | 46 / 0.9939 | 46 / 0.9939 |
| slides | 126 / 0.9926 | 169 / 0.9953 | 189 / 0.9955 | 157 / 0.9912 | 204 / 0.9948 | 236 / 0.9949 |
| browserscroll | 430 / 0.9937 | 532 / 0.9966 | 580 / 0.9967 | 430 / 0.9919 | 515 / 0.9953 | 578 / 0.9958 |
| desktop | 128 / 0.9939 | 158 / 0.9970 | 200 / 0.9970 | 167 / 0.9934 | 192 / 0.9968 | 233 / 0.9969 |
| rapidmotion | 1804 / 0.9710 | 1836 / 0.9712 | 2780 / 0.9765 | 2661 / 0.9651 | 2687 / 0.9653 | 4891 / 0.9735 |
| webcamoverlay | 2858 / 0.9754 | 2881 / 0.9783 | 4421 / 0.9898 | 2772 / 0.9738 | 2791 / 0.9767 | 4296 / 0.9892 |
| avsync | 32 / 0.9999 | 32 / 0.9999 | 33 / 0.9999 | 80 / 0.9984 | 82 / 0.9994 | 83 / 0.9995 |

Text at rest comes out at 0.9939-0.9975 on both, heavy scenes within 2 % of the size before. Scrolling is 24 % (NVENC) and 20 % (software) larger than before: at QP 24 those encoders need only 580 kbit/s there, far below the ease rate, which is absolute and cannot act, so the scene gets High's sharpness at a small absolute cost. Software avsync is 80 kbit/s against 32 on the hardware encoders: the Microsoft encoder writes about 260 bytes where AMD writes 105 for every picture of the growing bar.

### 8.4 H2: a deeper refinement after a hard cut

Tried: when the picture comes to rest after a frame larger than a threshold (key frames and the refinement excluded), encode it once more N steps below the base quantiser. A throwaway implementation (largest frame since the picture last rested, in bits per pixel; not in the repository). kbit/s / SSIM-edge at rest:

| refinement | document | typing | slides | scrolling | desktop |
|---|---|---|---|---|---|
| no refinement (chosen) | 26 / 0.9974 | 40 / 0.9935 | 187 / 0.9952 | 1330 / 0.9961 | 163 / 0.9970 |
| 3 steps, frames above 0.02 bit/pixel | 26 / 0.9974 | 40 / 0.9935 | 199 / 0.9966 | 1377 / 0.9972 | 174 / 0.9973 |
| 4 steps, 0.04 | 26 / 0.9974 | 40 / 0.9935 | 203 / 0.9969 | 1393 / 0.9974 | 163 / 0.9970 |
| 6 steps, 0.04 | 26 / 0.9974 | 40 / 0.9935 | 210 / 0.9976 | 1431 / 0.9979 | 163 / 0.9970 |
| 4 steps, 0.04, only after one frame at the base quantiser | - | 40 / 0.9935 | 204 / 0.9970 | 1407 / 0.9975 | 163 / 0.9970 |

It costs 6-12 % on slides and 3.5-7.6 % on scrolling for 0.0011-0.0024 at rest, about three times the sharpness per byte of lowering the base quantiser (QP 28 to 24 on slides: +53 % for +0.0029), and leaves typing and the document alone. On High (QP 24, no ease) the same refinement, 4 steps above 0.04 bit per pixel, takes slides from 213 to 229 kbit/s and from 0.9952 to 0.9969 at rest (OBS-like 0.9954), scrolling by +2.8 % (0.9969 to 0.9976), and changes nothing on typing, the document and the desktop. It was **not adopted**: with H1 the picture at rest is within 0.0002 of CQP 24 (slides 0.9952 against 0.9954), the extra is in the third decimal, and what made slides look softer than OBS in the live table is the average over recorded pictures (above), which a deeper refinement hardly changes (0.9899 to 0.9913 by that average). Two things the first version got wrong: the encoder returns the bytes of a frame during later calls, so a frame size seen by `Scheduler::spent` belongs to a frame up to two calls old (the first key frame was counted for the second picture and refined the document); and gating on the previous quantiser (only after one frame at the base quantiser) is not cheaper.

### 8.5 H3: the flash scene

Video of the scene (avsync: the whole screen is white for two pictures once a second, a bar grows in between) costs OPR 32 kbit/s offline and 30.4 kbit/s in the live run (Automatic; High 32.4 and 30.8), against 33 for the OBS-like encoder and 51 for the live OBS file. The flash is two pictures per second of 530 and 610 bytes; OBS-like writes 532, 75 and 630 (the 75 bytes is the repeated white picture, which OPR does not write because it is identical); the 28 other pictures of the second are 100-110 bytes each. The live 172 kbit/s is the audio: `ffprobe` on the live file gives 128.2 kbit/s of AAC for Automatic (160.3 for High) and 30.4 of video, and the OBS file has no audio. That is the full bit rate of the track (`audio.rs`), so the packets are not replaced by the 6-byte silent packet that costs 2.6 kbit/s in every other scene, although a beep of 50 ms per second should leave most of them silent; why was not found (not measured: the samples of the loopback). The old live difference between High and Automatic, 32.6 kbit/s, equals the AAC bit rates (160 and 128), the video differs by 0.4. No change to the video side helps here, and nothing in the flash is shared with real content except that a picture of which only a bar changed costs 100 bytes (software encoder 260).

### 8.6 Not measured, and what the numbers do not show

- NVENC through the engine's encoder opens only in a process that exports `NvOptimusEnablement` (section 1 of docs/dev/research/windows.md); the test executable does, the product does not. Where the display of such a laptop is driven by the NVIDIA GPU this matters; not measured.
- QP 24 is Automatic's quantiser for every encoder now, also OpenH264 on Linux and VideoToolbox on macOS, which were not measured here.
- A first live run of the final build (one repetition of 15 s) agrees with the offline numbers. Automatic: document 46 / 0.9974, typing 60 / 0.9936, slides 261 / 0.9891 (0.9934 by time shown), scrolling 1355 / 0.9936, desktop 156 / 0.9971, fast motion 2138 / 0.9698; software encoder: slides 277 / 0.9885, typing 65 / 0.9940, scrolling 842 / 0.9931, fast motion 2718 / 0.9661 with 50 pictures missing. Four runs of the software encoder on the desktop scene (SSIM 0.45-0.59, `marker_unknown` 64-77) are void: another benchmark on the same computer was showing its own scene on the display, and the recorded pictures were that scene.
- No other resolution, 60 fps, 4K, real recordings or content other than the seven synthetic scenes.

### 8.7 Rerun

```
set CARGO_TARGET_DIR=C:\build\opr
cargo test -p opr-engine --no-run
cd crates\bench && cargo build --release && cd scripts
python offline.py run --scenes all --encoder amd --quality automatic --setting now
python offline.py run --scenes all --encoder ffmpeg-amf --quality 24 --setting obs-like
python offline.py table
```

`--encoder nvidia` needs a test executable that exports the symbol: `set RUSTFLAGS=-C link-arg=/EXPORT:NvOptimusEnablement,DATA`, `cargo test -p opr-engine --no-run --target x86_64-pc-windows-msvc`, then `set OFFLINE_EXE=...\opr_engine-<hash>.exe`. `--encoder soft` uses the Microsoft encoder. Eight scenes take about 80 s on a hardware encoder. A run is deterministic: Compact and High gave the same sizes and sharpness before and after the change.

## 9. Camera layer: temporal noise reduction, and region QP per backend

### 9.1 Temporal noise reduction of the camera sprite

`crates/engine/src/camera/denoise.rs`, called from `CameraRenderer::render` after the sprite is sampled and before the shape mask. Per byte (B, G, R; alpha stays 255): the new value is blended with the previous filtered sprite, weight of the old value `192/256` where the two differ by 0, falling linearly to 0 at a difference of 16 or more (integer maths, vectorises). A moving edge or face differs by far more than 16, so those pixels are the camera's own picture, not blended: the unit test `a_moving_edge_is_not_smeared` (60-level step moving 4 px per picture) checks the filtered output equals the camera picture exactly. `static_noisy_input_converges_toward_the_clean_picture` checks the error against the clean picture falls below 0.6 of the raw error (3.17 to 1.96 with the first, per-pixel-maximum version, which is why it was replaced).

**Cost** (real laptop CPU, 16 cores, shared with other jobs, median of alternating frames with the filter off and on, 3 runs): +0.21 to +0.27 ms per frame at 640x360, +0.72 to +0.87 ms at 1280x720, +0.13 to +0.15 ms at 576x324 (a 1280x720 camera drawn at size 0.3 on 1080p). The rest of `render` costs about 3 ms at 360p and 12-15 ms at 720p (before this change).

**Quality and bytes** (synthetic content, software OpenH264 through `opr-bench oh264 ... --plan` with every frame pinned to one QP, camera sprite only as the whole video, 30 fps, 2 s (720p: 1 s); PSNR is luma against the noise-free source, measured with ffmpeg `psnr` on the decoded stream; scene: face-like gradient plus Gaussian noise sigma 3 (chroma sigma/2), still or a disc crossing at 4 px/frame; `crates/engine/examples/denoise.rs` makes the clips). Pre-encode luma PSNR, raw to denoised: 360p still 38.55 to 42.14 dB, 360p moving 38.56 to 41.99, bubble still 46.49 to 50.76, bubble moving 46.50 to 49.67 (sigma 3); sigma 2 and 4 in the same direction.

| case | scene | QP | clean B/s | raw B/s | denoised B/s | change | luma PSNR vs clean raw / denoised dB |
|---|---|---|---|---|---|---|---|
| 360p | moving | 16 | 18 991 | 1 648 954 | 227 118 | -86 % | 37.0 / 38.2 |
| 360p | moving | 22 | 11 828 | 491 528 | 34 239 | -93 % | 37.8 / 39.2 |
| 360p | moving | 26 | 7 296 | 12 097 | 7 780 | -36 % | 40.1 / 39.9 |
| 360p | moving | 30 | 5 641 | 4 986 | 4 784 | -4 % | 40.4 / 40.3 |
| 360p | still | 16 | 6 875 | 1 554 223 | 112 742 | -93 % | 37.0 / 38.1 |
| 360p | still | 22 | 2 912 | 459 219 | 20 001 | -96 % | 37.8 / 39.0 |
| 360p | still | 26 | 1 358 | 6 042 | 2 876 | -52 % | 40.4 / 40.2 |
| 360p | still | 30 | 1 243 | 1 364 | 1 287 | -6 % | 41.0 / 40.9 |
| 720p | moving | 16 | 66 654 | 6 865 630 | 1 657 072 | -76 % | 37.0 / 38.3 |
| 720p | moving | 22 | 32 592 | 2 245 137 | 219 195 | -90 % | 37.8 / 39.4 |
| 720p | moving | 26 | 24 252 | 55 650 | 33 642 | -40 % | 40.4 / 40.2 |
| 720p | moving | 30 | 19 847 | 17 710 | 17 151 | -3 % | 40.7 / 40.6 |
| 720p | still | 16 | 32 636 | 6 677 854 | 1 242 908 | -81 % | 37.0 / 38.2 |
| 720p | still | 22 | 8 402 | 2 181 269 | 162 513 | -93 % | 37.8 / 39.4 |
| 720p | still | 26 | 5 302 | 31 805 | 16 970 | -47 % | 40.5 / 40.4 |
| 720p | still | 30 | 4 784 | 5 177 | 4 915 | -5 % | 41.0 / 41.0 |
| bubble 576x324 | moving | 16 | 20 678 | 64 909 | 27 991 | -57 % | 40.0 / 39.9 |
| bubble 576x324 | moving | 22 | 11 757 | 9 604 | 9 949 | 4 % | 40.1 / 39.9 |
| bubble 576x324 | moving | 26 | 7 396 | 6 478 | 6 605 | 2 % | 40.1 / 39.9 |
| bubble 576x324 | moving | 30 | 5 442 | 4 769 | 4 988 | 5 % | 40.5 / 40.2 |
| bubble 576x324 | still | 16 | 5 733 | 35 265 | 6 861 | -81 % | 40.1 / 40.0 |
| bubble 576x324 | still | 22 | 2 662 | 1 679 | 1 701 | 1 % | 40.2 / 40.2 |
| bubble 576x324 | still | 26 | 1 251 | 1 263 | 1 265 | 0 % | 40.3 / 40.3 |
| bubble 576x324 | still | 30 | 1 135 | 1 155 | 1 152 | -0 % | 40.9 / 40.9 |

Realistic bubble (576x324 sprite), sigma 2 and 4:

| scene | sigma | QP | raw B/s | denoised B/s | change |
|---|---|---|---|---|---|
| moving | 2 | 22 | 9 607 | 10 377 | 8 % |
| moving | 2 | 26 | 6 532 | 6 972 | 7 % |
| moving | 4 | 22 | 11 073 | 10 212 | -8 % |
| moving | 4 | 26 | 6 461 | 6 606 | 2 % |
| still | 2 | 22 | 1 612 | 1 789 | 11 % |
| still | 2 | 26 | 1 260 | 1 265 | 0 % |
| still | 4 | 22 | 2 549 | 2 045 | -20 % |
| still | 4 | 26 | 1 273 | 1 268 | -0 % |

What this shows, and what it does not:

- Where the sprite is near the camera's resolution (360p, 720p) and the noise is sigma 3 or more, the filter cuts the bitrate 36-96 % at QP 16-26 and raises PSNR vs the clean picture by 1.2-1.4 dB at QP 16-22. At QP 30 it saves 3-6 %.
- At the size the bubble really has (the camera is scaled down by 2-4 times, which already averages the noise), the denoised stream is within about +-8 % of the raw one at QP 22-30, mostly slightly larger and 0.2-0.3 dB lower in PSNR vs clean in the moving scene. The saving appears only at QP 16 (-57 % to -95 %) and at sigma 4, QP 22 (-8 % to -20 %). QP 16 is the "settled" re-encode of a screen at rest; whether a live camera frame ever reaches it was not measured.
- Because of that the filter is **off by default** (`CameraRenderer::set_denoise(true)` turns it on); the numbers did not show a clear saving at the usual size and QP 26. Nothing in the app calls `set_denoise`; no setting was added.
- Not measured: a real webcam (its noise is not white Gaussian: it is spatially correlated and varies with brightness), the Media Foundation or a hardware encoder (a rate-controlled encoder at a target bit rate turns bytes into QP, not into fewer bytes), the screen and the camera in one picture, ghosting by eye on a real face (only the moving-edge test and the moving-band PSNR: 360p moving, sigma 2/3/4: 42.67 to 43.84, 39.26 to 40.63, 36.82 to 37.92 dB near the moving disc; bubble: 49.48 to 49.16 and 46.72 to 47.32). A re-render of the same camera frame (a drag of the bubble) advances the filter state once more toward the same noisy frame, so the reduction is a little weaker while dragging.

Rerun: `cargo build --release --example denoise -p opr-engine`, then `denoise <outdir> 60` writes the NV12 clips; encode with `opr-bench oh264 staticdoc W H 30 SECS --ref clip.nv12 --rc off --plan plan.txt --usage camera --out x.h264` (plan.txt: lines `i I|P qp`; `--qp-min/--qp-max` do nothing with `--rc off`, which is why the first run of this experiment gave identical sizes for every QP). The ffmpeg check: `ffmpeg -i x.h264 -f rawvideo -pix_fmt nv12 -s WxH -i clean.nv12 -lavfi "[0:v]format=nv12[a];[1:v]format=nv12[b];[a][b]psnr" -f null -`.

### 9.2 Region QP (ROI) for the camera rectangle, per backend

Question: can the camera's rectangle get its own QP (the layout knows the rectangle each frame: `CameraLayout`, size and position, in output pixels)? The camera could then take a coarser QP (to save the bits sensor noise costs) or a finer one, without changing the screen's QP. The table is from headers and documentation, except the Media Foundation row, which was exercised on the AMD 780M (below).

| backend | mechanism | needs | camera region own QP? |
|---|---|---|---|
| Media Foundation (Windows) | `CODECAPI_AVEncVideoROIEnabled` (VT_UI4, default 0) set through `ICodecAPI`; then `MFSampleExtension_ROIRectangle`, a BLOB holding `ROI_AREA { RECT rect; INT QPDelta }`, on each input sample | Windows 8.1 or later. `QPDelta` is relative to the rest of the frame, positive means lower quality; H.264: -25 to +25; the rectangle need not be macroblock aligned; applies to that input sample only, so it is set on every sample. The attribute is ignored unless the property was accepted. | Yes in principle, one `ROI_AREA` per sample (the docs name one rectangle; whether a BLOB of several is honoured was not found). `docs/dev/research/windows.md` section A: `ICodecAPI::IsSupported(ROIEnabled)` returns yes on the AMD and NVIDIA encoder MFTs, not exercised; the row for the Microsoft software encoder lists only DirtyRectEnabled. **Measured on the AMD 780M MFT: the property is accepted, the delta changes nothing. Measured on the NVIDIA 4060 MFT: honoured, if set before the output type (both below); implemented for NVIDIA H.264.** |
| VA-API (Linux) | `VAEncMiscParameterTypeROI` buffer holding `VAEncMiscParameterBufferROI { num_roi; max_delta_qp; min_delta_qp; VAEncROI *roi; roi_value_is_qp_delta }`, each `VAEncROI { VARectangle roi_rectangle; int8_t roi_value }` | Query `VAConfigAttribEncROI` (`num_roi_regions`, `roi_rc_priority_support`, `roi_rc_qp_delta_support`) with `vaGetConfigAttributes`; the buffer applies to the current frame only, so it is sent every frame. In `VA_RC_CQP` `roi_value` is always a delta QP and the delta is always supported; in other rate controls it is a delta QP or a priority, depending on the two support bits. The driver maps the rectangle to macroblocks. | Yes where the driver reports `num_roi_regions > 0`: the camera rectangle as one `VAEncROI` with a delta QP, in CQP, which is what the VA-API path in `linux/vaapi.rs` uses (slice QP is set per slice there). Whether the Intel or Mesa drivers report it was not checked (WSL has no /dev/dri). From /usr/include/va/va.h, libva 1.20.0. **Implemented in `linux/vaapi.rs` (one rectangle, delta -6, sent only when the driver reports `num_roi_regions > 0` and the frame QP is above the base QP); compiled and layout-tested only, never run against a driver.** |
| NVENC (Windows MFT or Linux direct) | `NV_ENC_RC_PARAMS::qpMapMode` = `NV_ENC_QP_MAP_DELTA` and `NV_ENC_PIC_PARAMS::qpDeltaMap` (int8 per macroblock for H.264, per CTB HEVC, per SB AV1, raster order) with `qpDeltaMapSize` = macroblocks wide x high; or `NV_ENC_QP_MAP_EMPHASIS` with levels 0-5 (H.264 only; capability `NV_ENC_CAPS_SUPPORT_EMPHASIS_LEVEL_MAP`) | Direct NVENC API (the Linux path, `platform/linux/nvenc.rs`, already declares `qp_map_mode` and `qp_delta_map` in its structures; the Windows path goes through the MFT, and no such map was found in its documentation). The delta is applied on top of the QP rate control chose and overrides it, so it may break the bitrate or VBV limits; emphasis maps are not supported with spatial or temporal AQ. | Yes on the direct API: the map is 0 outside the rectangle and the delta inside, rebuilt per frame (1920x1080 is 8160 macroblocks, 8 KB). Not found on the Windows MFT path. Header read: nv-codec-headers, NVENC API 13.1; whether the engine's 11.1 structures and the drivers in use accept it was not tested at the time of writing. **Implemented in `linux/nvenc.rs` and measured on the RTX 4060 through WSL (section 10.1).** |
| VideoToolbox (macOS) | none found. The `VTCompressionProperties.h` and `VTCompressionSession.h` of the 11.3 SDK contain no region, ROI, quantisation-map or QP key | - | No, from the 11.3 headers only; newer SDKs and any private or undocumented keys were not checked. Only the whole-frame quality and bit-rate properties exist there. |
| OpenH264 (software, Linux and the bench) | none: `codec_app_def.h` and `codec_api.h` of openh264 2.7 (the vendored `openh264-sys2` 0.9.10) have no ROI or QP-map field, only frame-wide `iMinQp`/`iMaxQp` and `bEnableAdaptiveQuant` (internal, not steerable) | - | No. Without a ROI interface the camera region cannot get its own QP; the alternative is x264's `AVRegionOfInterest`-style offsets, which would need another encoder, which the project does not ship. |

#### Measured: Media Foundation ROI on the AMD 780M (physical hardware, AMD Radeon 780M, H.264 MFT)

The engine's Windows pipeline was extended for one run: `CODECAPI_AVEncVideoROIEnabled` = 1 set before `SetOutputType` (right after the rate-control mode, `S_OK`), then a `ROI_AREA { RECT, QPDelta }` written with `IMFSample::SetBlob(MFSampleExtension_ROIRectangle, ..)` on every input sample (`SetBlob` returned `S_OK`; the rectangle was the camera sprite, 1400,700 to 1880,970 in a 1920x1080 frame, inside the picture). Input: 8 frames of textured moving content with a textured 480x270 sprite pasted in, one key frame then P frames, per-frame `AVEncVideoEncodeQP` = 34 (CQP). Decoded with ffmpeg, luma PSNR against the BT.709 limited-range Y of the source, split into the sprite rectangle and the rest.

| QPDelta in the rectangle | bytes | rect PSNR | rest PSNR |
|---|---|---|---|
| ROI not set | 49 286 | 28.97 dB | 30.65 dB |
| -4 | 49 286 | 28.97 dB | 30.65 dB |
| -8 | 49 286 | 28.97 dB | 30.65 dB |
| -12 | 49 286 | 28.97 dB | 30.65 dB |
| -25 | 49 286 | 28.97 dB | 30.65 dB |
| +25 | 49 286 | 28.97 dB | 30.65 dB |
| QP 42, ROI not set / -8 | 16 048 / 16 048 | 27.98 / 27.98 dB | 29.96 / 29.96 dB |

The QP itself is followed (QP 26, 30, 34, 42 without ROI: 448 295, 216 333, 49 286, 16 048 bytes). With ROI, every stream was byte-identical in size and PSNR to the one without, even at the extremes of the H.264 range (-25, +25): the encoder accepts the property and the attribute and does nothing with them in CQP. A second run with the rate-control mode left at its default (no CQP, the engine's fallback `CommonQuality` path, 611 651 bytes at the same setting) was also identical for -25 and +25. So on this encoder there is no ROI route to a better camera region; it was **not implemented** in the engine.

Not measured: the NVIDIA and Intel MFTs (no such hardware here), other AMD drivers or generations, other rate-control modes (CBR, VBR), the asynchronous event path with a different sample type, and several rectangles in one BLOB. A test of `IsSupported` alone, as in `windows.md` section A, does not show that the encoder honours the delta. The measuring code was a temporary ignored test (a noisy scene, a sprite, a PSNR split by rectangle, not kept in the tree); to repeat it, set the property and the blob as above and compare sizes first: if they are equal to the byte, the delta is ignored.

#### Measured: Media Foundation ROI on the NVIDIA RTX 4060 Laptop (physical hardware, synthetic content, 2026-12-18)

Same method as the AMD run (8 frames, key frame then P frames, 1920x1080 textured moving background, 480x270 noise sprite at 1400,700, fixed `AVEncVideoEncodeQP`, ffmpeg decode, luma PSNR inside and outside the sprite), encoder "NVIDIA H.264 Encoder MFT". `IsSupported`: ROIEnabled S_OK (0x0), DirtyRectEnabled E_NOTIMPL (0x80004001, not supported). The content differs from the AMD run (more bytes per frame), so compare the columns inside one table, not across the two GPUs.

**NVIDIA honours the delta, but only if `ROIEnabled` is set before `SetOutputType`.** Set after the stream started, `SetValue` returns S_OK and the output is byte-identical to no ROI for every delta. ROI enabled with no rectangle on the samples, and a rectangle with delta 0, are byte-identical to ROI never enabled, and the time per frame did not change (0.8-0.9 ms in every case).

| QP | delta | bytes | inside dB | outside dB |
|---|---|---|---|---|
| 34 | none or 0 | 538 164 | 28.06 | 35.20 |
| 34 | -4 | 668 202 | 31.79 | 35.24 |
| 34 | -6 | 734 808 | 33.69 | 35.26 |
| 34 | -8 | 808 765 | 35.49 | 35.27 |
| 34 | -12 | 969 589 | 39.07 | 35.29 |
| 34 | -25 | 1 898 764 | 48.41 | 35.30 |
| 34 | +4 | 405 010 | 24.07 | 35.18 |
| 34 | +8 | 276 806 | 19.85 | 35.17 |
| 34 | +25 | 73 001 | 14.57 | 35.15 |
| 42 | none | 243 249 | 19.86 | 33.79 |
| 42 | -4 | 372 326 | 24.07 | 33.79 |
| 42 | -8 | 506 230 | 28.02 | 33.82 |
| 42 | -12 | 634 225 | 31.66 | 33.84 |
| 42 | -25 | 1 157 946 | 42.58 | 33.87 |
| 42 | +4 | 76 461 | 15.02 | 33.79 |
| 42 | +25 | 43 971 | 14.58 | 33.77 |
| 30 | none / -6 | 760 707 / 975 245 | 31.80 / 37.08 | 37.49 / 37.54 |

The sprite is noise, the worst case for bytes, so the inside PSNR and the byte cost of a real camera frame will differ; the direction (finer inside, outside unchanged to 0.1 dB) is the result. Delta -6, the Linux value, gives +5.6 dB inside for +37 % bytes at QP 34 on this content.

Implemented (`windows/video/encode.rs`): for the hardware H.264 encoder on an NVIDIA adapter only, `ROIEnabled` is set before the output type; the camera rectangle (`soft::camera_rect`, passed by `Pipeline::encode`) goes on each sample as one `ROI_AREA` with delta -6, only while the frame's quantiser is above the finest seen (the Linux rule; replaced by 9.3), clipped to the picture. AMD is skipped (ignores it), AV1 and Intel were not measured and are left alone. Through the product path (`roi_probe` at QP 34: none 538 164 bytes, -6 734 808, -12 969 589) the numbers equal the table. Caveats: the product does not export `NvOptimusEnablement`, so on this hybrid laptop it records through the AMD MFT and this path acts only where the NVIDIA MFT starts (NVIDIA-driven machines); a recording whose quantiser never rises above its finest never sends a rectangle, so it costs nothing and gains nothing; the probe is `roi_probe` in `crates/engine/src/platform/windows/video/offline/roi.rs` (ignored; build as in section 10; since removed: the results here are the record, the code is in git history at b0f204c).

Reading: a per-region QP for the camera is possible on Media Foundation (where the encoder honours it), on VA-API (driver-dependent) and on the direct NVENC API; not on VideoToolbox (as far as the 11.3 headers show) and not on OpenH264. It would be three backend-specific paths for one rectangle, each needing a hardware test first; the temporal filter above works on every backend and needs none. Unknown for all three: the effect on the screen content next to the camera rectangle (macroblock edges at the boundary), and whether the saving is worth it, since at the usual bubble size the filter itself saved nothing at QP 26.

Sources: Microsoft Learn, "MFSampleExtension_ROIRectangle attribute" and "CODECAPI_AVEncVideoROIEnabled property" (learn.microsoft.com/en-us/windows/win32/medfound/, updated 2021-01-07); `ROI_AREA`, `CODECAPI_AVEncVideoROIEnabled`, `MFSampleExtension_ROIRectangle` in the `windows` crate 0.62.2 `Win32/Media/MediaFoundation/mod.rs`; /usr/include/va/va.h (libva 1.20.0); nvEncodeAPI.h from FFmpeg/nv-codec-headers (API 13.1); VideoToolbox headers of MacOSX11.3.sdk (phracker/MacOSX-SDKs); `codec_app_def.h` and `codec_api.h` in `openh264-sys2` 0.9.10 (openh264 2.7).

### 9.3 How the region delta and the camera-only quantiser combine (2026-12-23)

The rule below still holds; the offset of 4 became 2 after the measurement in 9.4.

Since 9.2 a frame that only the camera changed has been coded 4 steps coarser (`CAMERA_QP`). That made its quantiser "raised", so the encoders with a region delta coded the camera at base + 4 - 6: finer than the base. Decoded macroblock quantisers on NVENC (`ffmpeg -debug qp`): frame 28, camera 22, in 1522 of 1800 frames. Now the scheduler sets the delta (`FrameHint::camera`): the camera is coded at base + 4 in every frame, at most 6 steps finer than the screen, and at the base quantiser of a fixed quality the delta is 0.

Clip: `crates/bench/scripts/presenter.py`, 60 s of 1080p30, mostly still text with 3 s of typing and 3 s of scrolling every 15 s, a 384 px bubble (correlated noise, sigma 3, slow motion). Luma PSNR per frame, camera inside the circle, screen outside its square. Rows in `camera-qp.csv`; the strategies other than the kept one were run with temporary switches that are not in the code. NVENC is the RTX 4060 through WSL (Linux path); AMD is the 780M Media Foundation encoder, which ignores regions.

| NVENC strategy | bytes | screen dB | camera dB | camera dB std |
|---|---|---|---|---|
| neither | 10 634 800 | 42.05 | 40.31 | 0.36 |
| camera-only +4 | 9 187 457 | 41.99 | 39.75 | 0.24 |
| region -6 when raised | 13 402 946 | 42.05 | 40.99 | 0.70 |
| both (before) | 16 781 147 | 42.00 | 41.62 | 0.51 |
| to base + 4, only when raised | 9 190 686 | 41.99 | 39.76 | 0.20 |
| **to base + 4 in every frame (kept)** | **9 040 580** | **41.99** | **39.75** | **0.06** |

AMD: neither 9 361 162 bytes (screen 41.92, camera 40.05, std 0.25), camera-only +4 7 553 902 (41.81, 39.58, 0.22), the kept code the same within 0.02 % (no region). Frames came at every tick in all runs (largest gap 33.3 ms); encode time did not rise with the delta map.

**Camera-only bytes and the cap.** They do not feed the screen's rate debts, so nothing held them to the cap: a 1040 px bubble with sigma 8 at 1080p60 wrote 24.7 Mbit/s in camera-only frames (cap 12.4), 22.4 Mbit/s over 30 s on the AMD encoder, for as long as it ran. They now have a debt of their own at the same cap, which raises only the camera's quantiser: the same 30 s came out at 16.2 Mbit/s. This is not a hard cap: a frame where the screen also changed counts against the screen's debt, and on AMD (no region) codes the camera at the screen's quantiser.

Not measured: the NVIDIA Media Foundation path (its encoder did not start while another process filled the GPU; 9.2 measured that it honours positive and negative deltas), VA-API on a driver, a real camera.

### 9.4 The offset chosen on camera-like content: CAMERA_QP is 2 (2026-12-23)

9.3 used one synthetic head, where +4 lost 1.9 dB of camera PSNR against the old code. Measured again with VMAF and photographs.

Provenance: dev b9034df plus a temporary environment switch for the offset (`OPR_OFFLINE_CAMQP`, not committed), debug test binaries, RTX 4060 Laptop NVENC through WSL (Linux path) and Radeon 780M Media Foundation (Windows offline harness), one run per cell, 60 s of 1080p30, the screen of 9.3. Content (`CONTENT` of `presenter.py`, seeded): `head` is the clip of 9.3; `photo` is two Windows wallpapers (ThemeC/img29, Screen/img102, 30 s each, rendered landscapes, not committed) seen as a 720p webcam (4:3 view, centre square scaled into the bubble, slow sway and zoom) with noise of sigma 3 over 2x2 pixels (grey levels, at camera size); `lowlight` is the same at 35 % brightness with sigma 9 over 3x3 and colour blotches (a harsh case: the noise is clearly visible). Cells: file size, mean camera VMAF (vmaf_v0.6.1, the square inscribed in the bubble), camera PSNR ± its standard deviation over frames. In `photo` and `lowlight` most of the deviation is the difference between the two photographs. Screen PSNR outside the camera was 41.22 to 42.06 dB in all 54 runs, within 0.5 dB across strategies of a clip. All rows, with the 5th percentile of VMAF, are in `camera-qp.csv`. "old (both)" is the code before 9.3 (+4 on camera-only frames and -6 whenever raised). AMD ignores regions, so there the offset reaches camera-only frames only.

| NVENC: content, bubble | +0 | +2 | +4 | +6 | old (both) |
|---|---|---|---|---|---|
| head, 384 | 11.4 MB, 93.8, 40.5±0.06 | 9.4 MB, 92.3, 40.0±0.05 | 9.0 MB, 90.5, 39.8±0.06 | 9.1 MB, 88.2, 39.5±0.08 | 16.8 MB, 95.2, 41.6±0.51 |
| head, 540 | 14.3 MB, 93.7, 40.6±0.05 | 10.7 MB, 92.1, 40.1±0.04 | 9.5 MB, 90.3, 39.9±0.05 | 9.4 MB, 88.3, 39.7±0.06 | 24.2 MB, 95.0, 41.7±0.49 |
| photo, 384 | 11.0 MB, 92.8, 40.9±1.00 | 10.1 MB, 91.1, 40.3±1.36 | 9.7 MB, 88.8, 39.4±1.74 | 9.6 MB, 85.9, 38.6±2.07 | 13.4 MB, 94.2, 41.6±0.82 |
| photo, 540 | 14.2 MB, 92.5, 40.6±0.71 | 11.6 MB, 90.7, 40.0±1.00 | 10.6 MB, 88.2, 39.3±1.36 | 10.1 MB, 85.4, 38.7±1.69 | 20.6 MB, 94.0, 41.4±0.72 |
| lowlight, 384 | 37.8 MB, 86.8, 38.5±0.09 | 29.2 MB, 81.9, 36.8±0.08 | 22.6 MB, 75.2, 35.2±0.09 | 16.5 MB, 66.0, 33.9±0.10 | 45.1 MB, 89.0, 39.6±1.28 |
| lowlight, 540 | 61.8 MB, 87.0, 39.0±0.48 | 49.1 MB, 82.2, 37.6±0.10 | 38.6 MB, 75.5, 36.1±0.09 | 29.2 MB, 67.2, 34.8±0.10 | 65.7 MB, 87.0, 39.3±1.49 |

| AMD: content, bubble | +0 | +2 | +4 | +6 |
|---|---|---|---|---|
| head, 384 | 9.4 MB, 92.3, 40.0±0.24 | 8.1 MB, 91.1, 39.8±0.18 | 7.6 MB, 90.1, 39.6±0.22 | 7.4 MB, 88.6, 39.4±0.29 |
| head, 540 | 11.7 MB, 92.1, 40.1±0.25 | 9.3 MB, 90.9, 39.9±0.17 | 8.3 MB, 89.9, 39.7±0.20 | 7.9 MB, 88.4, 39.6±0.26 |
| photo, 384 | 9.4 MB, 91.6, 40.5±1.24 | 8.7 MB, 90.3, 40.0±1.37 | 8.3 MB, 89.0, 39.5±1.57 | 8.0 MB, 87.1, 39.0±1.84 |
| photo, 540 | 12.5 MB, 91.1, 40.2±0.96 | 10.5 MB, 89.7, 39.8±1.05 | 9.6 MB, 88.4, 39.4±1.22 | 9.0 MB, 86.6, 39.0±1.45 |
| lowlight, 384 | 29.0 MB, 78.0, 36.3±0.92 | 24.4 MB, 73.4, 35.5±0.62 | 20.4 MB, 68.6, 34.7±0.68 | 16.8 MB, 63.4, 34.0±0.95 |
| lowlight, 540 | 46.1 MB, 75.0, 36.5±1.10 | 39.0 MB, 70.2, 35.7±0.65 | 33.5 MB, 65.7, 35.0±0.68 | 28.1 MB, 60.5, 34.4±0.95 |

VMAF differences under 1 to 2 points are not visible. NVENC, per step of 2:

* 6 to 4: +2.1 to +2.9 VMAF in normal light for 0 to 5 % more bytes, so 6 saves almost nothing there.
* 4 to 2: +1.8 to +2.5 VMAF for 4 to 12 % more bytes; in low light +6.7 to +6.8 (visible) for 27 to 30 %.
* 2 to 0: +1.5 to +1.8 VMAF, at the limit of visibility, for 9 to 34 % more bytes; in low light +4.8 to +4.9 for 26 to 29 %.

The knee in normal light is 2. Low light has no knee (bytes and VMAF move together down to 0): there the offset is a choice of rate, and VMAF counts lost noise as loss, so it probably overstates what a viewer misses (not tested with viewers). On AMD 2 buys +1.0 to +1.3 VMAF over 4 in normal light (hardly visible) for 5 to 12 % and +4.5 to +4.7 in low light for 17 to 20 %; one constant serves both, a per-encoder rule would gain little.

Still lost at 2 against the old code on NVENC: 2.9 to 3.3 VMAF in normal light and 7 (384) / 5 (540) in low light, for 25 to 56 % fewer bytes. The old code coded the camera finer than the screen's base.

Not measured: a real webcam and a human face, VA-API, the NVIDIA Media Foundation path, HEVC or AV1, viewers' judgement.

## 10. Long-term reference frames on the Windows H.264 MFTs (physical hardware, 2026-12-18)

Question: when the screen returns to a picture seen before (alt-tab back, a slide deck going back), can the encoder predict from a kept reference instead of coding a near-intra frame? Probed with `ltr_probe` and `ltr_end_to_end` in `crates/engine/src/platform/windows/video/offline/ltr.rs` (since removed: the results here are the record, the code is in git history at b0f204c; both `#[ignore]`, need OPR_LTR_DIR; OPR_LTR_GPU=AMD or NVIDIA). Scene: two synthetic text-like 1080p pictures A and B, 30 frames each, A B A B A B, a 64x64 random block changing on every frame, 180 frames; the streams decode in ffmpeg (180/180, no errors) in every run below. Synthetic content: real screens will differ.

Properties (`ICodecAPI`): `CODECAPI_AVEncVideoLTRBufferControl` (static, set before the output type; value = slots | trust << 16, trust 1), `MarkLTRFrame` (the slot for the next frame), `UseLTRFrame` (bitmap | flag << 16; the flag must be 1, NVIDIA returns E_INVALIDARG for 0).

| GPU, encoder | LTR support | Baseline bytes | Same scene, kept picture used on each return |
|---|---|---|---|
| AMD Radeon 780M, "AMDh264Encoder" | IsSupported S_OK for all three; the range query gave 4294967295..15 for Mark and 0..65535 for Use | 6 431 091 | 5 411 318 when the returns ask for the slot holding the picture; 4 380 280 when both slots are allowed |
| NVIDIA RTX 4060 Laptop, "NVIDIA H.264 Encoder MFT" | IsSupported S_OK for all three, no ranges | 6 405 700 | 2 504 463 (-61 %); the four return frames cost 3 124 / 3 141 / 3 127 / 3 131 bytes against 918 027 / 994 695 / 917 835 / 994 756 |

Findings:
* NVIDIA keeps both slots and uses the one in the bitmap. A mark with no use changes nothing (bytes equal the baseline on both GPUs).
* AMD: a `UseLTRFrame` drops every long-term frame not in its bitmap (a bitmap naming an empty slot drops all). After using A the slot of B is gone, so the next return to B costs a full frame again (987 102 bytes against the baseline 945 602); marking again after the return changed nothing (5 411 326 bytes). Bitmap of every slot: one picture is found, the other is not. 4 slots behaved like 2; 8 was worse.
* A key frame forgets the references: forcing one between the marks and the returns gave 7 367 057 bytes on AMD (no saving) and 5 392 589 on NVIDIA (slot 0 lost, slot 1 still used, which was not explained). The engine treats a key frame as clearing every slot; a wrong belief costs bytes, never stream validity.
* The NVIDIA MFT does not start (0x8000FFFF) in a process that does not export `NvOptimusEnablement` while the AMD GPU drives the display (windows.md section 1). The product does not export it, so on this laptop the product records through the AMD MFT; the NVIDIA numbers come from a test executable linked with `-C link-arg=/EXPORT:NvOptimusEnablement,DATA` (`cargo rustc -p opr-engine --lib --profile test -- ...`).

End to end (`ltr_end_to_end`: real `Scheduler` at Automatic, the product's `Refs` in `crates/engine/src/refs.rs`, thumbnails read from the screen texture, 1 key frame each):

| GPU | Without long-term references | With | Return frames A, B, A, B without, with |
|---|---|---|---|
| AMD 780M | 5 699 660 bytes, PSNR 34.33 dB | 4 189 863 bytes (-26 %), PSNR 37.06 dB | [815 630, 788 571, 776 760, 756 997], [2 796, 852 436, 2 761, 852 445] |
| NVIDIA 4060 | 5 728 230 bytes, PSNR 35.79 dB | 2 513 347 bytes (-56 %), PSNR 38.16 dB | [828 976, 840 362, 758 090, 805 190], [2 834, 6 650, 2 962, 6 665] |

The scheduler picks the quantiser, so the two runs are not at one quality; the run with references is also the higher PSNR one. AMD saves on every second return only (the rule above). Thumbnail cost (64x18 luma, 18 one-row copies into a staging texture and a map): 1.4 ms per look on the AMD device and 2.9 ms on NVIDIA in a debug build, so a look is made only on a big change (more than 1/64 of the picture) and once when a picture has been stable for 5 frames, and at most 4 times in a row during continuous motion.

Not measured: Intel (no hardware here), real screen content, the CPU (software) MFT, more than 2 slots in the product, the effect on a recording of a normal Automatic session on the AMD MFT with video playing.

### 10.1 Linux NVENC: long-term references and the camera's quantiser delta (RTX 4060 through WSL, 2026-12-18)

Label: NVENC in WSL is physical NVIDIA hardware (RTX 4060 Laptop) through the WSL driver, not a native Linux desktop. Debug build, Ubuntu in WSL, `libnvidia-encode.so.1` from `/usr/lib/wsl/lib`, direct NVENC API (`crates/engine/src/platform/linux/nvenc.rs`) with the same `refs.rs` as Windows. Both tests are `#[ignore]` (`OPR_NVENC_DIR=<dir> cargo test -p opr-engine --lib -- nvenc --include-ignored --nocapture --test-threads=1`); every stream was decoded with ffmpeg (no errors, every frame decoded). The slot count is asked of the driver first (`NV_ENC_CAPS_NUM_MAX_LTR_FRAMES`), 2 slots are used, `enableLTR` and `ltrNumFrames` go in the H.264 config, Mark and Use go in the picture parameters; the 64x18 mean-luma thumbnail is taken from the NV12 frame on the CPU. A failing long-term call turns long-term references off for the recording with one message, as on Windows.

Long-term references, `long_term_references_save_bytes_on_returns`: the scene of section 10 (two 1080p text-like pictures A B A B A B, 30 frames each, a 64x64 block changing every frame, 180 frames, QP 26, one key frame).

| run | bytes | return frames A, B, A, B | decoded | PSNR min / mean |
|---|---|---|---|---|
| without | 6 092 324 | 951 288, 879 782, 951 155, 880 053 | 180/180 | 35.02 / 37.48 dB |
| with | 2 342 858 (-61.5 %) | 2 581, 2 557, 2 564, 2 556 | 180/180 | 35.10 / 37.62 dB |
| with, QP 26 and 30 alternating every 3 frames (a reconfigure each time) | 2 307 316 (-62 %) | 2 594, 2 555, 2 571, 2 552 | 180/180 | 35.10 / 37.61 dB |

Both slots are used (the kept pictures survive a QP change by reconfigure); unlike the AMD MFT, nothing is dropped by a use. Synthetic content, one run each.

Quantiser delta over the camera, `the_camera_keeps_quality_at_a_raised_qp`: 1080p scrolling text, the camera rectangle 384x208 at 1472,768 and an equal control region at 64,768, both a gradient with fresh noise every frame (video-like); frames 0-9 at QP 24, frames 10-39 at QP 36 (the raise). With the map, the camera's macroblocks get -6 (`qpMapMode` = delta, switched on by a reconfigure with the first raised frame; one signed byte per 16x16 macroblock). Luma PSNR against the source over frames 10-39:

| run | bytes (40 frames) | camera region | control region |
|---|---|---|---|
| no map | 82 635 | 26.62 dB | 26.61 dB |
| map, -6 on the camera | 444 616 | 31.73 dB (+5.1) | 26.61 dB (+0.0) |

The delta does what it says (the quantiser follows inside the rectangle only, 40/40 frames decode, including the frame where the map is switched on), and it is not cheap: this camera is noise, which costs bits at any quantiser, so the file grew 5.4 times here. The size of the effect on a real camera and real screen is not known; `CAMERA_DELTA` (-6) was not tuned. An earlier scene with a well-predicted camera (static, scrolling text) changed only +0.4 dB and 1 100 bytes, so the delta matters where the camera region is expensive anyway.

Not measured: native Linux NVENC (a desktop with the Linux driver), other GPUs and driver versions, HEVC or AV1, the VA-API region (no /dev/dri in WSL: its structures are pinned by a unit test against the C layout, the driver's response is untested), real screen and camera content, the effect on the scheduler's bit-rate decisions. Base QP is learned (the lowest QP the encoder has been given), so a recording that starts at a raised QP gives the camera nothing until the scheduler first reaches its base.

### 10.2 AV1, and asking for the slots after the self-test (Windows, AMD 780M, 2026-12-20)

Physical hardware, AMD Radeon 780M (its hardware AV1 and H.264 MFTs, driver 32.0.22042.8003), debug build, synthetic scenes. AV1 had been left out of long-term references by an H.264-only check since they were added, never measured.

AV1, `ltr_end_to_end` with `OPR_LTR_CODEC=av1` (the scene of section 10, real `Scheduler` at Automatic, ffmpeg `-f obu`, cropped to 1080 rows because this encoder codes 1082):

| run | bytes | return frames A, B, A, B | decoded | PSNR mean |
|---|---|---|---|---|
| without | 1 632 432 | 124 246, 257 924, 124 225, 257 990 | 180/180, no errors | 52.60 dB |
| with | 1 411 565 (-13.5 %) | 2 556, 268 029, 2 594, 268 034 | 180/180, no errors | 52.62 dB |

The AMD rule of section 10 holds for AV1 too (a use drops the other slot, so every second return is full). Long-term references are now on for AV1 on AMD only; NVIDIA and Intel AV1 through Media Foundation are not measured, so they stay off there.

Memory and the late request (scratch probe, 6 frames at 1080p: a busy picture marked, 3 flat, the busy picture again with a use; one adapter per process; private bytes after the run, 3 runs):

| run | private MB | the returning frame |
|---|---|---|
| H.264 without | 83-85 | 40 502 bytes |
| H.264, slots asked before the output type (the product) | 94-96 | 93 bytes |
| H.264, slots asked after the self-test | 88-92 | 93 bytes |
| AV1 without | 84-86 | 35 949 bytes |
| AV1, slots before the output type | 96 | 127 bytes |
| AV1, slots after the self-test | crash (0xC0000005 in the driver during the next encode) | - |

Not used: asking after the self-test saved about 4 MB with H.264 on this driver, but Media Foundation documents the buffer control as set before the output type, and the same request crashes the process with AV1 on the same driver. A crash loses the recording; 4 MB does not justify that. Try again only with a driver vendor that documents it.

## 11. Quantiser and bytes at 2160p against 1080p (physical hardware, synthetic scenes, 2026-12-19)

Question: does Automatic spend too many bytes at native 4K or high DPI (base QP 24 at every size, cap linear in pixels)? Method: the offline MFT test (`OPR_OFFLINE_SIZE`, `crates/bench/scripts/offline.py`) with the real scheduler, Automatic, 30 fps, 8 s clips; scenes scale with `sc(h) = h/1080`, so a 2160 render is a high-DPI screen. AMD Radeon 780M and NVIDIA RTX 4060 Laptop (test exe exporting `NvOptimusEnablement`). kbit/s, edge-SSIM of the decoded stream, one run per cell:

| scene | AMD 1080 | AMD 2160 | NVIDIA 1080 | NVIDIA 2160 |
|---|---|---|---|---|
| staticdoc | 60.0, .99736 | 128.4, .99805 | 59.8, .99745 | 127.9, .99802 |
| codetyping | 68.7, .99356 | 155.0, .99685 | 69.0, .99389 | 153.7, .99688 |
| slides | 63.9, .99420 | 163.0, .99482 | 65.3, .99484 | 166.0, .99540 |
| browserscroll | 1079.5, .99580 | 3491.2, .99467 | 339.3, .99645 | 2186.9, .99465 |
| rapidmotion | 2202.9, .96974 | 8259.3, .96890 | 1953.3, .97122 | 7190.2, .97217 |

2160 costs 2.1 to 2.5 times the bytes on still content and 3.2 to 6.4 times on moving content, for the same or a slightly higher edge-SSIM on still scenes and a slightly lower one on scrolling. The caps are not reached: the highest rate seen is 14.0 Mbit/s (rapidmotion, 2160p60) against 49.8 at 0.1 bit per pixel, so a sublinear cap changes nothing on these scenes; no heavy-motion scene at 4K was measured, so the cap itself is untested.

Variant tried: base QP raised at 2160 (a temporary switch in `Scheduler::new`, removed again), QP +2 / +4 / +6, bytes against base 24:

| scene | AMD +2 | AMD +4 | AMD +6 | NVIDIA +2 | NVIDIA +4 |
|---|---|---|---|---|---|
| codetyping | -11 %, -.0014 | -20 %, -.0033 | -29 %, -.0065 | -13 %, -.0011 | -24 %, -.0035 |
| browserscroll | -17 %, -.0018 | -30 %, -.0034 | -39 %, -.0057 | -17 %, -.0016 | -29 %, -.0033 |
| rapidmotion | -8 %, -.0052 | -18 %, -.0116 | -23 %, -.0197 | -7 %, -.0040 | -15 %, -.0090 |

(change in bytes, change in edge-SSIM.) The variant only moves along one rate-quality curve: every 2 QP buys 10 to 17 % of bytes and costs 0.001 to 0.005 SSIM, and no single offset equals the 1080 quality on every scene (+4 matches it on codetyping, .99352 against .99356, but leaves browserscroll at .99081 against .99613 on AMD and staticdoc at .99602 against .99736). That is a choice of quality when the 2160 picture is seen at its own pixels, so that comparison alone left Automatic unchanged. Not measured: real screen content, HEVC. The next two subsections compare at the size the picture is viewed at and re-check the encoders' own adaptive quantisation.


### 11.1 Compared at the viewed size (physical hardware, synthetic scenes, 2026-12-19)

A 2160 recording of a 200 % screen is looked at at half its size, so the fair comparison is a 2160 encode at base QP +k scored after a 2x2 box downsize to 1080, against the 1080 encode the recorder would make instead (the 2160 scene area-downscaled to 1080, encoded at base QP 24). Scoring against the 1080 scene render is not valid: it is a different render (even a lossless 2160 stream downscaled scores edge-SSIM 0.567 against it). So `opr-bench metric --view` box-downsizes the 2160 reference and the decode identically (control: lossless 2160 gives edge-SSIM 1.00000), and `--view half` scores the 1080 alternative against that same view. Automatic, 30 fps, 8 s, AMD Radeon 780M and NVIDIA RTX 4060 Laptop (test exe exporting `NvOptimusEnablement`), debug build, one run per cell. Cells are kbit/s, viewed-size edge-SSIM (the 1080 column also edge-PSNR in dB):

| scene | AMD 1080 | AMD 2160 +0 | +4 | +6 | +8 |
|---|---|---|---|---|---|
| staticdoc | 59.3, .9974, 39.85 | 128.4, .99964 | 107.2, .99922 | 93.9, .99879 | 84.3, .99821 |
| codetyping | 67.2, .99345, 41.14 | 155.0, .99881 | 123.8, .99774 | 109.7, .99653 | 95.9, .99479 |
| slides | 49.2, .99673, 40.58 | 163.0, .99899 | 86.2, .99849 | 71.6, .99803 | 63.6, .99738 |
| browserscroll | 1615, .99547, 38.14 | 3491, .99896 | 2445, .99832 | 2113, .99779 | 1853, .99695 |
| rapidmotion | 2695, .98102, 38.17 | 8259, .99206 | 6784, .98870 | 6369, .98618 | 5745, .98255 |

| scene | NVIDIA 1080 | NVIDIA 2160 +0 | +4 | +6 | +8 |
|---|---|---|---|---|---|
| staticdoc | 59.3, .99747, 39.72 | 127.9, .99967 | 104.6, .99928 | 92.7, .99895 | 84.0, .99844 |
| codetyping | 67.4, .99394, 41.15 | 153.7, .99897 | 117.4, .99760 | 102.3, .99623 | 88.8, .99421 |
| slides | 48.9, .99695, 41.23 | 166.0, .99921 | 87.5, .99868 | 73.2, .99831 | 64.3, .99779 |
| browserscroll | 1000, .99558, 38.19 | 2187, .99906 | 1563, .99843 | 1386, .99799 | 1218, .99730 |
| rapidmotion | 2234, .98306, 38.93 | 7190, .99285 | 6083, .99041 | 5712, .98819 | 5222, .98503 |

At the viewed size 2160 at +6 scores at or above the 1080 encode on every scene on both GPUs, in edge-SSIM and in edge-PSNR (+6 AMD codetyping .99653 against .99345, 43.16 dB against 41.14 dB; +8 passes too but its margin is thin: AMD codetyping 41.29 against 41.14 dB, NVIDIA codetyping .99421 against .99394). +6 saves against +0: AMD -27 / -29 / -56 / -39 / -23 %, NVIDIA -28 / -33 / -56 / -37 / -21 % (staticdoc / codetyping / slides / browserscroll / rapidmotion). It still spends more than the 1080 alternative (AMD staticdoc 93.9 against 59.3 kbit/s, rapidmotion 6369 against 2695), because it keeps the detail a 200 % screen has.

Cost if that 2160 picture is seen at its own pixels (a 4K display at 100 %): the +6 rows of the table above, AMD edge-SSIM down up to .0065 (codetyping), .0057 (browserscroll), .0197 (rapidmotion); +4 on NVIDIA down .0035 and .0090. The display's scale is the only thing the recorder knows about that, so the rule is applied only when it reads 2x or more.

**Applied:** `Scheduler::viewed_at(scale)` adds 6 to Automatic's base QP when the display scale is at least 2.0. Windows hardware H.264 only, when the recording is at the screen's own size (a capped picture is not seen at half size); the scale comes from `GetDpiForMonitor` through `VideoPath::display_scale` (default 1.0: software, AV1, Linux and macOS are unchanged). High, Compact and Maximum are unchanged (not measured). A window source on a 200 % monitor with an output at the window's size is treated like the screen. Not measured: a live capture on a real 200 % display, release-build numbers, Intel.

### 11.2 The encoders' own adaptive quantisation at 2160 (physical hardware, synthetic scenes, 2026-12-19)

`IsSupported` through the MFT's ICodecAPI: AMD answers yes to AVEncAdaptiveMode, AVEncVideoROIEnabled and AVEncVideoContentType's neighbour AVScenarioInfo, no to content type, display content type, dirty rect, mean absolute difference and film content. NVIDIA answers yes to ROIEnabled, MeanAbsoluteDifference and ScenarioInfo; AdaptiveMode is rejected (0x80070057 on set). Set before the first frame, Automatic at 2160, kbit/s (edge-SSIM of the whole stream), one run per cell:

| GPU | setting | codetyping | rapidmotion |
|---|---|---|---|
| AMD | off | 155.0, .99685 | 8259, .9689 |
| AMD | AdaptiveMode 1 | 155.0, .99685 | 8259.3, .9689 |
| AMD | AdaptiveMode 2 | 155.0, .99685 | 8292.0, .96888 |
| AMD | ScenarioInfo 1 | 155.0, .99685 | 8292.0, .96888 |
| AMD | ROIEnabled 1, no rectangles | 155.0, .99685 | 8259.3, .9689 |
| NVIDIA | off (= ROIEnabled 1) | 153.7, .99688 | 7190.2, .97217 |
| NVIDIA | ScenarioInfo 1 | 155.5, .99661 | 7339.9, .97173 |

No setting moves bytes or quality in a useful direction (identical, +0.4 %, or +1.2 / +2.1 % bytes with slightly lower SSIM on NVIDIA's scenario). This agrees with windows.md section G (1080): the engine encodes in CQP with an explicit QP per frame, so the encoder has no rate decision left to adapt. **No change.** The one open path is ROIEnabled with our own rectangles (a QP map that lowers QP on text regions); it is supported on both GPUs but was not tried here.
