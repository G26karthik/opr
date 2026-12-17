# OPR competitor survey

Compared 2026-12-18 from public docs, READMEs and release pages. Nothing here was installed or run by us.

**Evidence labels.** V = verified by us (OPR only: README.md, DESIGN.md, our tests). C = competitor documentation or source, read by us, including vendor claims. M = measured by a third party. A = assumption or inference. "?" = the pages read are silent; it does not mean the product lacks the feature. We found no M-grade data for any product, so no cell carries M. A cell with no label is from the same source as the cell to its left in that row.

## Capability matrix

| Capability | OPR | OBS 33 | ObsLite | GPU Screen Recorder | Cap | Recordly | Screen Studio | CleanShot X | Camtasia | Bandicam |
|---|---|---|---|---|---|---|---|---|---|---|
| Max resolution / fps | 1080p30 benchmarked; max not measured (V) | configurable (A) | native, 60 default (C) | 4K60 AV1 shown, 144 fps in example (C) | export 4K60 (C) | ? | export 4K60 (C) | 4K (C) | record 4K60 (C) | 4K, up to 480 fps (C) |
| HDR | no (V) | HEVC/AV1 10-bit PQ since 28.0 (C) | ? | HEVC/AV1 HDR (C) | ? | ? | ? | ? | ? | ? |
| Codecs | H.264 + AAC in MP4; Opus on Linux (V) | many; MKV, MP4 (C) | H.264 + AAC, MP4 only (C) | H.264, HEVC, AV1, VP8/9 (C) | H.264 via ffmpeg (C) | MP4, GIF export (C) | MP4, GIF (C) | MP4, GIF (C) | ? | H.264, HEVC; MP4, AVI (C) |
| Quality presets / size target | Automatic, Compact, High; no size target (V) | bitrate, CRF/CQP, presets (C) | presets (C) | very high, ultra, CBR (C) | Balanced, Ultra, bits per pixel (C) | quality, resolution presets (C) | export presets, no bitrate listed (C) | ? | ? | ? |
| Camera shapes | round, other fixed, own SVG/PNG, border; drag and resize live (V) | ? | one webcam, shape ? (C) | webcam, shape ? (C) | round, square, full (C) | circle, rounded rectangle (C) | 5 layouts, shape ? (C) | bubble, shape ? (C) | own track, shape ? (C) | size, position, border (C) |
| Cursor / click / keystroke effects | no (V) | ? | ? | ? | ? | click ripple, cursor smoothing (C) | click effects, shortcut display (C) | click highlight, keys (C) | cursor effects (C) | click, cursor highlight (C) |
| Auto-zoom | no (V) | ? | ? | ? | zoom (C) | yes (C) | yes (C) | yes (C) | ? | Smart Zoom (C) |
| Annotations | no (V) | ? | ? | ? | ? | yes (C) | ? | markup (C) | yes (C) | draw while recording (C) |
| Noise suppression | no (V) | RNNoise, Speex, NVIDIA (A) | RNNoise (C) | external tools (C) | ? | ? | on-device (C) | ? | one-click (C) | ? |
| Separate audio tracks | no (A) | multiple (C) | ? | multiple (A, third-party article) | ? | mic, system on own tracks (C) | ? | ? | yes (C) | separate WAV (C) |
| Replay buffer | no (V) | yes (A) | yes (C) | yes (C) | ? | ? | ? | ? | ? | ? |
| Trim / GIF / clipboard | copy file to clipboard; no trim, no GIF (V) | no editor (A) | none (C) | none (C) | trim, zoom (C) | trim, speed, GIF (C) | trim, GIF (C) | trim, GIF (C) | full editor (C) | trim (C) |
| Captions | no (V) | ? | ? | ? | yes (C) | local captions (C) | transcript editing (C) | ? | closed captions (C) | ? |
| CLI / hotkeys | global shortcuts, none on Wayland; no CLI (V) | CLI flags (A) | global hotkeys (C) | CLI, IPC socket (C) | ? | custom shortcuts (C) | one start/stop shortcut (C) | URL scheme with record-screen (C) | ? | scheduled start/stop, SDK (C) |
| Crash-safe recording | killed app leaves a playable file: tested on Linux and macOS; Windows not listed in README (V) | MKV survives; Hybrid MP4 fragmented; open finalize bugs (C) | fragmented MP4, repaired at next start (C) | needs FFmpeg 8.1+ (C) | Instant mode fragmented; freeze issue #2606 (C) | ? | ? | ? | recovery (A, search snippet) | ? |
| Linux | X11, Wayland tested in VMs; AppImage from v0.1.1 (V) | yes (C) | Flatpak (C) | X11, Wayland (C) | crates present (C) | yes (C) | no, macOS only (C) | no, macOS only (C) | not listed (C) | not listed (C) |
| Install size | 6.4 MB Windows x64 zip, 6.5 MB macOS arm64 dmg, v0.1.0 (V) | 185 MB Windows (C) | 3.3 MB MSI (C) | ? | ? (no GitHub assets) | 222 MB Windows (C) | ? | ? | ? | ? |
| Price / account / telemetry | free; no account; no network use (V) | free, GPL-2.0 (C) | free, MIT; update check against GitHub (C) | free, GPL-3.0; telemetry ? | AGPL; commercial use paid; sign-in step (C) | AGPL; free for personal use; sharing needs sign-in (C) | $9 to $29 a month; analytics on by default (C) | $35 once; cloud optional (C) | subscription; sign-in (C) | about $33 once (C) |

## Where competitors outperform OPR

- Post-production: auto-zoom, cursor and click effects, annotations, captions and editors in Recordly, Cap, Screen Studio, CleanShot X, Camtasia (C).
- Hardware ceilings: HEVC, AV1, HDR and 120 fps or more in OBS, GPU Screen Recorder, Bandicam (C). OPR is H.264 only.
- Audio: separate tracks and noise suppression in OBS, Camtasia, Recordly, ObsLite (C).
- Replay buffer and CLI in GPU Screen Recorder and ObsLite (C).
- Size: ObsLite's Windows MSI is 3.3 MB (C); OPR v0.1.0's Windows x64 zip is 6.4 MB (V).
- Camera: Cap and Recordly document shapes too, so OPR's shapes are not unique; background removal exists in Camtasia, Bandicam, Screen Studio (C).
- Where OPR does well: no account, no network, measured small files (README benchmarks, one laptop), Linux and Wayland coverage that the commercial tools do not list (A: no commercial tool found with Linux support; Cap and Kap not fully checked).

## Next for OPR

Merged from both reports' top-10 lists. The order is our judgement (A): value per engineering cost.

1. Prove crash recovery on Windows (kill the app mid-recording, check the file plays), then say so in the README. Other tools show open finalize bugs (OBS #13374, #14169, #14320; OpenScreen #1726).
2. Size and fps choices: a target size or bitrate, 60 fps, later 120 fps.
3. Separate tracks for mic and system sound.
4. Click highlight and keystroke overlay.
5. Mic noise suppression (RNNoise class).
6. CLI: start, stop, output path, duration.
7. Camera extras: shadow, mirror, corner snap; background blur later.
8. Trim and GIF export next to the existing copy-to-clipboard.
9. Replay buffer.
10. Auto-zoom from cursor and click data (largest cost).

Later, high cost: HEVC or AV1 on the hardware path, then HDR. Left out on purpose: cloud links and AI features, which conflict with DESIGN.md requirement 1.

## Sources

OBS: https://obsproject.com/kb/system-requirements, https://obsproject.com/kb/standard-recording-output-guide, https://obsproject.com/kb/hybrid-mp4, https://github.com/obsproject/obs-studio/releases/tag/30.2.0
Open source: https://git.dec05eba.com/gpu-screen-recorder/about/, https://github.com/25Dark25/ObsLite, https://github.com/CapSoftware/Cap, https://cap.so/pricing, https://github.com/webadderallorg/Recordly, https://github.com/getopenscreen/openscreen, https://github.com/michaelshimeles/rec-rs, https://cadre.cam, https://github.com/SeaDve/Kooha, https://github.com/ShareX/ShareX, https://github.com/alyssaxuu/screenity, https://www.maartenbaert.be/simplescreenrecorder
Commercial: https://screen.studio/, https://screen.studio/pricing, https://screen.studio/privacy, https://www.techsmith.com/camtasia/features, https://www.techsmith.com/camtasia/system-requirements, https://www.techsmith.com/snagit/features/, https://cleanshot.com/, https://cleanshot.com/pricing, https://cleanshot.com/docs-api, https://www.bandicam.com/, https://www.bandicam.com/game-recorder/, https://www.bandicam.com/mac/, https://www.telestream.net/screenflow/overview.htm, https://www.focusee.ai/guide/record-video.htm, https://tella.com/, https://tella.com/pricing, https://www.descript.com/screen-recorder, https://www.nvidia.com/en-us/software/nvidia-app/, https://support.medal.tv/support/solutions/articles/48001159618
Loom: https://support.atlassian.com/loom/docs/loom-video-encoding-settings-by-platform/, https://www.atlassian.com/software/loom/pricing
Built in: https://support.apple.com/guide/mac-help/take-screenshots-or-screen-recordings-mh26782/mac, https://support.microsoft.com/en-us/windows/use-snipping-tool-to-capture-screenshots-00246869-1843-655f-f220-97299b865f6b

## Open-source survey from repo data (2026-12-12)

Snapshot 2026-12-12 (GitHub API). Stars and dates from `gh api repos/...`. Asset sizes are GitHub release assets as listed by the API. "Source" = read in the repo tree at HEAD; "claim" = repo description or README; "unverified" = not checked.

## 1. Main table

| project | URL | stars / last push | last release | licence | stack | platforms | webcam overlay, shapes | capture + encode | single pass or export? | installer (asset size) | issues (open unless noted) |
|---|---|---|---|---|---|---|---|---|---|---|---|
| OBS Studio | https://github.com/obsproject/obs-studio | 80,842 / 2026-12-12 | 33.0.3, 2026-11-22 | GPL-2.0 | C/C++ | Win, macOS, Linux | Video Capture Device source; no shape UI seen in source (unverified) | Win: libobs-winrt (WGC), win-capture hook/duplicator (source). Encode: libobs plugins x264, NVENC, QSV, AMF, VideoToolbox | single pass; Hybrid MP4 finalizes by soft-remux at stop, no re-encode (source) | Win x64 Installer.exe 193.8 MB | #14169 stall at 0 kbps, Stop never completes; #13374 Hybrid MP4 data corruption with time split; #14320 stop drops B-frames before last written frame |
| OpenScreen (active) | https://github.com/getopenscreen/openscreen | 9,363 / 2026-12-12 | v2.5.0, 2026-12-11 | MIT | TypeScript/Electron, Rust napi compositor (crates/compositor), WGC helper | Win, macOS, Linux (assets) | yes: electron/cameraPreview.ts; shapes not found in that file (unverified) | Win: WGC helper (build script). Linux: PipeWire (source). Compositor re-encodes at export; ffmpeg fetched by build script | two-stage: record, then export through compositor (re-encode) | Win x64 Setup.exe 179.9 MB | #1726 MP4 export aborts at audio, leaves .partial.mp4 without moov; #1740 WGC fails with 16 kHz Bluetooth HFP mic; #1693 second export takes ages |
| OpenScreen (archived) | https://github.com/siddharthvaddem/openscreen | 40,037 / 2026-10-17, archived | v1.5.0, 2026-06-06 | MIT | TypeScript | Win, macOS, Linux | not checked | not checked (superseded by getopenscreen fork) | not checked | Win Setup.exe 284.0 MB | not counted, archived |
| Cap | https://github.com/CapSoftware/Cap | 26,266 / 2026-12-12 | cap-v0.6.3, 2026-11-11 (no GitHub assets; desktop installers not on GitHub) | AGPLv3 for most code; cap-camera* and scap-* crates MIT (LICENSE) | Rust (desktop-gpui, enc-ffmpeg, scap-*), TypeScript (web, media-server) | Win, macOS, Linux (crates present) | yes: round / square / full shapes (apps/desktop-gpui/src/camera_window.rs) | Win: scap-direct3d (GraphicsCaptureItem, source). Encode: enc-ffmpeg h264_nvenc, then h264_vaapi, then libx264 on NVIDIA laptops (h264.rs). Also enc-mediafoundation | Instant: segmented fMP4, then Mp4Muxer writes output.mp4 at finish (instant_recording.rs). Studio: editor export re-encodes (inferred from apps/desktop-gpui/src/editor_export.rs name, not read) | not on GitHub; unverified | #2606 (closed) macOS panic freezes mid Instant recording; #3578 sleep during Studio recording leaves zombie state; #1761 Win11 export exhausts VRAM/RAM at 1080p/4K |
| Screenity | https://github.com/alyssaxuu/screenity | 19,056 / 2026-11-25 | v4.8.2, 2026-11-25 | GPL-3.0 | JavaScript, browser extension | Chromium browsers (OS-agnostic) | not checked | MediaRecorder (src/pages/Recorder/mediaRecorderUtils.js; capture API not read); remux in offscreen doc (ensureRemuxOffscreen.js) | needs remux step (source) | build.zip 11.9 MB (extension, not installer) | not checked |
| rec-rs | https://github.com/michaelshimeles/rec-rs | 142 / 2026-11-25 | v0.1.2, 2026-10-22 | Apache-2.0 | Rust, macOS | macOS only (description) | "camera recorder" (claim; shapes unverified) | "clean-room from OBS" (claim, not checked) | not checked | rec-rs-universal.dmg 19.7 MB | not checked |
| ObsLite | https://github.com/25Dark25/ObsLite | 453 / 2026-12-12 | v0.9.10, 2026-12-12 | MIT | Rust, eframe/egui UI | Win x64 (MSI, portable zip), Linux (Flatpak), macOS experimental | src/camera.rs; shapes not checked | Win: windows-capture crate (WGC) plus DXGI duplication fallback (src/win/capture.rs, duplication.rs). MF H.264 hardware (src/win/mf.rs, encoder.rs) | single pass: fragmented MP4 (fmp4.rs), defragmented in place on stop (mp4.rs) | MSI 3.49 MB; portable zip 3.89 MB | not checked |
| Cadre | https://cadre.cam (tap: https://github.com/ArthurBrioche/homebrew-cadre) | source repo 404; tap 1 star | v1.2.6, 2026-10-13 (cutro-releases) | not stated; source not found | not verifiable (closed as far as found) | macOS Apple Silicon only | unknown | claim: local screen recorder plus editor, local MCP | not checked | Cadre-1.2.6-arm64.dmg 223.4 MB | not checked |
| OpenClip | none found as a screen recorder | ganeshmshetty/openclip 909 (AGPL, macOS text popup); linzzzzzz/openclip 588 (MIT, AI highlight extraction from video) | - | - | - | - | - | - | - | - | - |
| Scap | https://github.com/CapSoftware/scap | 654 / 2025-08-05 | v0.1.0-beta.1, 2025-08-04 | MIT | Rust capture library | Win, macOS, Linux | no | capture only; no encoder | n/a | n/a (library) | not checked |
| Pinray | https://github.com/Itz-Agasta/pinray | 44 / 2026-12-10 | v0.2.9, 2026-11-01 | MIT | Rust capture library | PipeWire/X11, ScreenCaptureKit, DXGI/WGC/WASAPI (claim, from description) | no | capture only; "no ffmpeg" (claim) | n/a | n/a (library) | not checked |
| XCap | https://github.com/nashaofu/xcap | 1,049 / 2026-12-12 | v0.10.11, 2026-12-12 | Apache-2.0 | Rust capture library | Win, macOS, Linux (X11, Wayland) | no | screenshot; video recording marked WIP (description) | n/a | n/a (library) | not checked |

## 2. Other projects

| project | URL | stars / last push | last release | licence | stack | platforms | capture + encode | installer (asset) |
|---|---|---|---|---|---|---|---|---|
| windows-capture | https://github.com/NiiightmareXD/windows-capture | 536 / 2026-12-06 | none (404) | MIT | Rust, Python | Windows | WGC; library. ObsLite depends on it | n/a |
| Kooha | https://github.com/SeaDve/Kooha | 3,576 / 2026-12-07 | v2.3.2, 2026-06-05 | GPL-3.0 | Rust, GTK | Linux (Flatpak) | not checked | kooha-2.3.2.tar.xz 7.1 MB (source tarball) |
| wf-recorder | https://github.com/ammen99/wf-recorder | 1,338 / 2026-04-12 | v0.6.0, 2025-10-17 (no assets) | MIT | C++ | Linux, wlroots Wayland | not checked | n/a |
| Azayaka | https://github.com/Mnpn/Azayaka | 769 / 2025-08-26 | v1.4, 2024-12-17 | none declared (no LICENSE, API null) | Swift | macOS | ScreenCaptureKit (description) | Azayaka_1.4.zip 0.8 MB |
| ShareX | https://github.com/ShareX/ShareX | 42,149 / 2026-12-12 | v22.5.0, 2026-11-26 | GPL-3.0 | C# | Windows | not checked | setup-x64.exe 168.2 MB; portable zip 232.6 MB |

gpu-screen-recorder: GitHub repo dec05eba/gpu-screen-recorder returns 404 via API; only Flathub and COPR mirrors found. Not verified upstream.

## 3. Marketing claim vs seen in source

- OBS "Free and open source software for live streaming and screen recording": source confirms x264/NVENC/QSV/AMF/VT encoder plugins and Hybrid MP4 (below).
- OpenScreen "GPU-accelerated, no watermarks": export is a compositor pass; the GPU claim was not measured.
- Cap "Open source Loom alternative": README was not read in full; LICENSE is AGPLv3 for most code.
- ObsLite README: "single ~8 MB .exe". Release asset is a 3.49 MB MSI and a 3.89 MB zip. README RAM and CPU figures (idle ~100 MB, 1080p60 ~270 MB, CPU ~1.5%) were measured by its author on an RTX 4060 laptop with Quick Sync encoding; unverified here.
- rec-rs "clean-room from OBS Studio": not checked.
- Pinray "no ffmpeg, no wrappers": not checked.

## 4. OBS Hybrid MP4: implementation

- Selection: frontend/utility/SimpleOutput.cpp L242-246. `hybrid_mp4` maps to output id `mp4_output`; `hybrid_mov` to `mov_output`.
- Writer: plugins/obs-outputs/mp4-output.c. `mp4_mux_create` (L326) starts a fragmented write; log line "Writing Hybrid MP4/MOV file" (L330).
- Finalize: `mp4_mux_finalise` (L477) at stop, which writes the index and makes the file regular MP4. This is the "soft-remux": no re-encode. Debug option `skip_soft_remux` (L252).
- Muxer: plugins/obs-outputs/mp4-mux.c. Fragmented-aware sample tables (`fragmented` flag in stts/stsc/stsz/stco), brand iso6 when fragmented.
- Official KB https://obsproject.com/kb/hybrid-mp4 (read via WebFetch summary, not verbatim): fragmented while recording, soft-remux on stop, file recoverable after crash except chapters.
- OBS 30.2.0 notes (github.com/obsproject/obs-studio/releases/tag/30.2.0): "Added Hybrid MP4 output format (BETA)"; default container changed to Hybrid MP4 in non-macOS beta builds.
- Not read: body of `mp4_mux_finalise`.

## 5. Default encoder and rate control

OBS (Simple output, source):
- Default `RecQuality` = "Stream" (frontend/widgets/OBSBasic.cpp L640): recording reuses stream encoder settings. Default `RecEncoder` = NVENC if NVIDIA detected, else x264 (L771).
- x264 plugin defaults (plugins/obs-x264/obs-x264.c L100-112): rate_control CBR, bitrate 6000 kbps, preset veryfast, crf 23 (used only in CRF mode).
- Quality presets (SimpleOutput.cpp L536-552): CRF 16 for "HQ", else 23, minus a resolution penalty up to 10 (CalcCRF, L419-434). NVENC, QSV and AMF use CQP/ICQ instead.

Cap (source):
- Default quality "Balanced"; "Compatibility" (bpp x0.5) if RAM < 16 GB (crates/recording/src/defaults.rs L110-115).
- Bitrate = pixels per second x bpp (`get_bitrate`, enc-ffmpeg h264.rs). Balanced bpp 0.3; Ultra 1.0; instant mode 0.15. Set as target bitrate with max 1.5x (h264.rs L611-619). Not CRF except capped multi-encoder exports.
- Preset: ultrafast (Balanced), medium (Ultra).
- Encoder order on NVIDIA laptops: h264_nvenc, h264_vaapi, libx264 (h264.rs ~L1834-1836).
- Hand calculation, not run: 1920x1080 at 60 fps x 0.3 bpp is about 37 Mbps, assuming pixels per second = w x h x fps.

## 6. Where a small native recorder can measurably win (evidence-backed)

1. Installer size. OBS 193.8 MB, OpenScreen 179.9 MB, ShareX 168.2 MB, against ObsLite's 3.49 MB MSI (same Windows target, same release API). ObsLite shows the size is reachable, so this is a benchmark target, not a claim about OPR.
2. Finalization and crash safety. Three projects hit the same failure class: OBS #13374, #14320, #14169; OpenScreen #1726 (no moov); Cap #2606. Test: kill -9 mid-record, then check for a playable file with all frames, and a stop that completes.
3. Export stage. OpenScreen #1693 and #1695 and Cap #1761 all trace to a second encode pass. A single-pass design removes that stage. Measure time from stop to shareable file.
4. Device robustness on laptops. OpenScreen #1740 (WGC fails with a 16 kHz Bluetooth mic) and Cap #3578 (zombie state after sleep). Both can be reproduced on this machine.

Not a gap: Cap already ships round/square/full webcam shapes, and ObsLite already ships the fragmented-then-defragment design with WGC and MF. OPR must match or beat these, not assume uniqueness.

## 7. Surprises and unknowns

- ObsLite is the closest prior art: Windows, Rust, WGC or DXGI, MF H.264, fragmented MP4, 3.49 MB. Read its src/win and src/fmp4.rs before designing OPR's muxer.
- siddharthvaddem/openscreen is archived; the active project is getopenscreen/openscreen.
- Cap GitHub releases carry no assets; desktop installer sizes are unverified.
- OpenScreen webcam shapes, Screenity and Cap webcam details beyond Cap's: not checked.
- OpenClip: no screen recorder found under that name.
- Cadre source is not public (404 under the tap owner's account); macOS only.
- Captura: last release 2018, though the repo was pushed 2026-05-25.
- No timing measurements were run for any project; no performance figure above is measured by this survey.
