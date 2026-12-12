# macOS + Linux backends: feasibility (measured 2026-12-12)

Everything below was run or read from a cited source on 2026-12-12; "UNVERIFIED" marks the rest. Spikes (type-check only, never run on a Mac), under C:\opr-scratch\unix\ : `mac-spike` (4 files, 315 lines), `scratchpad/unix/linux-spike` (3 files, 188 lines, runs in WSL). Copy them into the repo if wanted.

## 0. Recommended stacks (ranked: least code, reliability, permissive licence)

| | Capture | Video enc | Audio capture | AAC | Camera |
|---|---|---|---|---|---|
| macOS | objc2-screen-capture-kit 0.3.2 (SCK) | objc2-video-toolbox 0.3.2 (VT HW H.264) | SCK capturesAudio (13+) + SCK captureMicrophone (15+) or AVCaptureAudioDataOutput | AudioToolbox AudioConverter (objc2-audio-toolbox) | objc2-av-foundation AVCaptureSession |
| Linux Wayland | ashpd 0.14.3 ScreenCast portal + pipewire 0.10.1 | VA-API (cros-codecs/cros-libva) or NVENC when present, else openh264 | cpal 0.18.2 (pulseaudio or pipewire host), sink monitor | chelys-aac 0.0.3 (MIT, pure Rust), see 2.4 | v4l 0.14 (or camera portal) |
| Linux X11 | x11rb 0.14 XShm + Damage + XFixes (pure Rust) | same | same | same | same |

Rejected for this project: `screencapturekit` 12.0.2 and `cidre` 0.30.1 (cannot even `cargo check` from Windows, 1.1); GStreamer/ffmpeg as the encoder layer (not dlopen-friendly, 2.3); fdk-aac (licence, 2.4); oxideav-aac encoder (0.29x realtime, 2.4).

## 1. macOS

### 1.1 Crates (crates.io API, 2026-12-12)
| crate | version / last release | licence | verdict |
|---|---|---|---|
| objc2 | 0.6.5 / 2026-10-05 | MIT | base, define_class! |
| objc2-{screen-capture-kit,video-toolbox,av-foundation,core-media,core-video,audio-toolbox,core-audio-types,core-foundation} | 0.3.2 / 2025-10-04 | Zlib OR Apache-2.0 OR MIT | USE. Generated from SDK headers, all default features compile |
| screencapturekit | 12.0.2 / 2026-12-10 | MIT OR Apache-2.0 | needs swift-bridge in build.rs: its dep `apple-metal 0.10.4` build script FAILED on Windows host |
| cidre | 0.30.1 / 2026-11-13 | MIT | build.rs needs a C compiler for darwin (`ToolNotFound: cc` on Windows). Might work with clang + SDK: UNVERIFIED |
| shiguredo_audio_toolbox | 2026.2.0-canary.2 | Apache-2.0 | canary, skip |

### 1.2 Cross type-check from this Windows host: PROVEN
`rustup target add aarch64-apple-darwin x86_64-apple-darwin`, then `cargo check --target <t>` in `mac-spike` (env `CARGO_TARGET_DIR=C:\opr-target\unix`): 0 errors, 0 warnings on both targets. Cold dependency build: aarch64 21-84 s over 4 runs, x86_64 56 s (25 crates, other agents loading the CPU); re-check of our crate alone 2-3 s. No Xcode, SDK or linker needed for `check`. Linking/running/signing still needs macOS (CI macOS runner); the spike is not run-tested: every behaviour claim below is from docs, not execution.
Spike covers: `SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler` -> `SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows` (excludes apps whose `processID == NSProcessInfo.processIdentifier`) -> `SCStreamConfiguration` (`setPixelFormat(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange)` = NV12, `setMinimumFrameInterval`, `setQueueDepth`, `setCapturesAudio`, `setExcludesCurrentProcessAudio`) -> `SCStream` with delegate = one `define_class!` type implementing `NSObjectProtocol + SCStreamOutput + SCStreamDelegate`, ivars hold Rust closures. `VTCompressionSession::create` (H.264, C callback) + `VTSessionSetProperty`: RealTime, AllowFrameReordering=false, ProfileLevel High_AutoLevel, AverageBitRate or Quality, `prepare_to_encode_frames`, `encode_frame`. `AudioConverterNew` PCM f32 -> AAC-LC (1024 frames/packet) + `kAudioConverterEncodeBitRate` + `AudioConverterFillComplexBuffer`. `AVCaptureSession` + `AVCaptureDeviceInput` + `AVCaptureVideoDataOutput` (NV12) with a `define_class!` sample-buffer delegate. Gotchas found by the compiler: free functions such as `VTCompressionSessionCreate` are deprecated aliases, use the new methods on `VTCompressionSession`; `NSString` is not `AsRef<CFType>` (toll-free bridge needs a pointer cast, see `frame_status` in sck.rs); `kMPEG4Object_AAC_LC` is `MPEG4ObjectID::AAC_LC.0`.
UNVERIFIED at runtime: H.264 `kVTCompressionPropertyKey_Quality` (Apple documents 0..1 quality generally, "some encoders such as JPEG"; test on a Mac, fall back to AverageBitRate), `kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder` (documented since 10.9) not wired in the spike.

### 1.3 Minimum macOS (Apple doc JSON, developer.apple.com/tutorials/data/documentation/...)
SCStream / SCContentFilter / SCFrameStatus.idle / pixelFormat / queueDepth 12.3; capturesAudio and excludesCurrentProcessAudio 13.0; SCShareableContent.getCurrentProcessShareableContent 14.4; captureMicrophone, SCRecordingOutput (writes file itself, not useful for our muxer), captureDynamicRange 15.0; AudioHardwareCreateProcessTap + NSAudioCaptureUsageDescription 14.2; CGPreflight/CGRequestScreenCaptureAccess 10.15. Floor for a single code path: **macOS 13** (SCK video+system audio); mic through AVFoundation instead of SCK so 13 still works. cpal macOS loopback needs 14.6+ (cpal README table), so use SCK audio, not cpal, on macOS.

### 1.4 Permissions
- Screen recording: no Info.plist key, no entitlement; TCC "Screen & System Audio Recording". `CGPreflightScreenCaptureAccess()` to check, `CGRequestScreenCaptureAccess()` to prompt once; denied SCK calls return an error. System audio via SCK rides the same permission. App must be restarted after the user grants it (commonly reported; UNVERIFIED).
- Camera/mic: Info.plist `NSCameraUsageDescription`, `NSMicrophoneUsageDescription` (required, Apple docs); with Hardened Runtime (needed for notarisation) add entitlements `com.apple.security.device.camera`, `com.apple.security.device.audio-input`. `AVCaptureDevice.requestAccess(for:)` since 10.14. Core Audio taps would add `NSAudioCaptureUsageDescription` (not needed with SCK).
- Sequoia (15): periodic re-approval prompts for apps that use screen capture outside the system picker (MacRumors: weekly in betas, reduced to monthly, 15.1 beta "fewer dialogs"; cannot be disabled permanently). Whether SCContentSharingPicker exempts us: UNVERIFIED. Plan: always show a "Screen recording expired, re-grant" state in the UI.

### 1.5 Behaviour
- Static screen: SCK emits `SCFrameStatus.idle` ("system didn't generate a new frame because the display didn't change", Apple doc) read from attachment `SCStreamFrameInfoStatus`. Engine must repeat/duplicate the last frame on the timeline (CFR output) and ignore idle buffers; whether idle buffers carry pixels: UNVERIFIED, guard `image_buffer()==None`. `SCStreamFrameInfoDirtyRects` is available for dirty-rect skipping.
- Excluding our own windows: `excludingApplications` (whole app, covers recorder UI, overlays, countdown); per-window via `exceptingWindows`/window filter. Excluding system audio of our process: `excludesCurrentProcessAudio`. Works on 12.3+/13.0+.
- Cursor: `setShowsCursor`; for post-hoc cursor effects capture without and draw ourselves.

### 1.6 Packaging / Gatekeeper (honest)
- Apple Silicon refuses unsigned arm64 code; Rust's linker ad-hoc signs by default (forum reports; UNVERIFIED here). Ad-hoc signing (`codesign -s -`) gives a stable TCC identity per build hash only: permission resets on every update unless signed with a real certificate. That alone is a UX reason to buy a Developer ID.
- Download from the web gets the quarantine attribute. Un-notarised app: Gatekeeper warning; user must go System Settings > Privacy & Security > Open Anyway (Apple support page: button "available for about an hour after you try to open the app", then password). Sequoia removed Control-click > Open as a bypass (MacRumors 2024-08-06). Realistic for "Download. Record. Share": a free-download user will hit this wall.
- Notarisation requires Developer ID + Apple Developer Program, USD 99/year (search result, developer.apple.com/programs). Free path: ship ad-hoc signed .dmg + README with the Open Anyway steps, plus `xattr -dr com.apple.quarantine`. Signing/notarising can run off-Mac with `apple-codesign` (rcodesign) 0.29.0, MPL-2.0, last release 2024-11-29 (stale; UNVERIFIED).
- Layout: `OPR.app/Contents/{MacOS/opr,Info.plist,Resources}`, `.dmg` via `hdiutil`/`create-dmg` on a macOS CI runner. Universal binary via `lipo` of the two checked targets.

## 2. Linux

### 2.1 Capture
- **Wayland**: xdg-desktop-portal ScreenCast (official page): sources MONITOR|WINDOW|VIRTUAL; cursor modes Hidden/Embedded/Metadata (since v2); `persist_mode` + one-shot `restore_token` since v4 (re-prompt skipped next launch; fall back to dialog if the token is rejected); stream `position` only for monitors. No window exclusion exists in the portal; no global window coordinates. Frames via PipeWire (`pipewire` 0.10.1, MIT, msrv 1.80) negotiating NV12 or BGRx; DMA-BUF vs memfd: our spike only requests `MAP_BUFFERS` memory; DMA-BUF import is more work, UNVERIFIED.
- **Wayland limits, honestly**: (1) user must approve in the compositor picker, once per restore token; (2) cannot hide our own overlay/toolbar from the capture: put the toolbar in a separate window and rely on a window-source capture, or keep it off-screen/minimised while recording, or accept it appears; (3) no always-on-top, no absolute window placement for client windows, so region-selection overlays are compositor-dependent (layer-shell on wlroots/KDE only, not GNOME); (4) global hotkeys: GlobalShortcuts portal (interface v2, `ashpd` feature `global_shortcuts`, spike type-checks) works only on compositors that implement it (support matrix UNVERIFIED); fallback = tray icon menu (`ksni` 0.3.9, Unlicense; UNVERIFIED on GNOME which needs an extension) and a CLI `opr toggle` the user binds in their DE; (5) X11 session or XWayland apps: X path below.
- **X11**: pure Rust `x11rb` 0.14 (MIT OR Apache-2.0): MIT-SHM via memfd + `shm_attach_fd`, DAMAGE (NON_EMPTY, `damage_subtract` to re-arm), XFIXES cursor. Run on Xvfb 1920x1080x24 in WSL (3 runs, 5 s each): all 3 extensions present, median ShmGetImage 1.66 / 1.37 / 1.43 ms; 7 damage events per 5 s with a 1 Hz clock + xeyes; 0 cursor-notify events (cursor is not in the framebuffer; poll XQueryPointer and composite `xfixes_get_cursor_image` ourselves). Xvfb is software only, so timings are a floor, not a GPU-desktop figure. Window exclusion on X11: capture root and composite, or capture per-window with Composite redirect: UNVERIFIED.

### 2.2 Libraries (measured with `ldd` on the release spike: portal, X11, v4l, cpal pulse+pipewire, openh264-libloading)
Needed at run time (ELF NEEDED): `libpipewire-0.3.so.0`, `libasound.so.2`, libgcc_s, libm, libc. Everything else is pure Rust: D-Bus/portal (zbus), X11 (x11rb), PulseAudio protocol (cpal pulseaudio feature), v4l (raw ioctls). Build time (apt): `pkg-config libpipewire-0.3-dev libspa-0.2-dev libclang-dev clang libasound2-dev libva-dev` (+`nasm cmake` for openh264 source build). dlopen candidates: `libopenh264` (crate feature `libloading`), `libva.so.2` (cros-libva needs libva-dev at build; whether it can be dlopen'd: UNVERIFIED), `libnvidia-encode.so.1` (own FFI). libpipewire is linked, not dlopen'd: if absent the AppImage will not start, so either require it or put the PipeWire code in a helper process. AppImage: AppImage excludelist (pkg2appimage) says do NOT bundle libc, libm, libstdc++, libgcc_s, libGL/EGL, libdrm, libgbm, libxcb, libX11, libwayland-client, libasound, libfontconfig, libz, libpipewire-0.3; so bundle only our binary (libopenh264 is loaded at runtime if used). Build on the oldest supported glibc (Ubuntu 22.04 container) so the binary runs everywhere. Flatpak is the alternative where portals are native.

### 2.3 Video encoders
- **openh264** crate 0.9.10 (BSD-2, msrv 1.85): features `source` (default, compiles Cisco C++ source, needs nasm) or `libloading` (dlopen Cisco's binary, sha2-checked). Encoder: Constrained Baseline up to level 5.2, errors above 3840x2160 (README known issues); no B-frames, CPU only. **Patents**: Cisco's binary licence (openh264.org/BINARY_LICENSE.txt): Cisco pays the MPEG LA royalties only for "the Cisco-provided binary" when it "is separately downloaded to an end user's device, and not integrated into or combined with third party software", the user can enable/disable it, and the UI shows "OpenH264 Video Codec provided by Cisco Systems, Inc." FAQ: for source builds "the team is responsible for paying all applicable license fees". So a from-source build gets NO coverage; the only covered route is a runtime download, which conflicts with "no network". Not legal advice; the architect should decide. Hardware encoders put the licensing on the OS/driver vendor.
- **VA-API**: `cros-codecs` 0.0.6 (BSD-3, 2025-06-18): README "VAAPI encoder support for H.264, VP9 and AV1"; `cros-libva` 0.0.13 (BSD-3, 2024-12-06) compiles here (bindgen + libva-dev). Untested at runtime: WSL has `/dev/dxg` only, no `/dev/dri`. Young crates (0.0.x), expect to carry patches.
- **NVENC**: `nvidia-video-codec-sdk` 0.4.0 (MIT, 2025-09-15), build.rs reads a CUDA version from the build system (needs CUDA toolkit at build: UNVERIFIED), runtime `libnvidia-encode`. Alternative: ~200 lines own FFI via libloading. UNVERIFIED here (RTX 4060 is in Windows, not visible as /dev/dri in WSL).
- **GStreamer / ffmpeg**: `gstreamer` 0.25.4 (msrv 1.92) and `ffmpeg-next` 9.1.0 link system libs at build time and need matching runtime versions (soname churn); ffmpeg is LGPL-2.1+ but "if GPL parts get used the GPL applies to all of FFmpeg" and `--enable-nonfree` (libfdk_aac) is non-redistributable (ffmpeg.org/legal). Not worth it as the default.

### 2.4 AAC encoder (the hard Linux gap)
- fdk-aac: licence text (NOTICE): no patent licence granted ("NO EXPRESS OR IMPLIED LICENSES TO ANY PATENT CLAIMS"), must ship licence + source, no endorsement, renaming rule. Not MIT/Apache compatible in spirit; Debian non-free. Avoid. `ferrite-aac` and `fdk-aac-rs` are FDK-licensed ports: same problem. `soundkit-aac` encodes via FDK.
- ffmpeg native `aac` encoder: LGPL, needs a system libavcodec: not reliable on user machines.
- Pure-Rust AAC-LC encoders found on crates.io today (all first published 2026, treat provenance/maintenance as UNVERIFIED): filmcraft-aac 0.9.0 (MIT OR Apache-2.0, 2026-10-23, no repo link), chelys-aac 0.0.3 (MIT, 2026-11-29, README says "experimental"), oxideav-aac 0.1.7 (MIT, 2026-09-01), others (rff-codec-aac, threers-codec, glint-audio) not tested.
- **Test**: 20 s, 48 kHz stereo: Windows SAPI speech + 440 Hz tone (-26 dB) + 10 ms high-pass noise bursts every 1.5 s (transients). CBR, encode in-process (release, 3 runs), wrap ADTS, decode with the C:\ffmpeg build (all decoded with zero ffmpeg errors, all with 1024-sample priming offset like ffmpeg's own), align by xcorr, SNR / segmental SNR / log-spectral distance (50 Hz-16 kHz). Proxy metrics only, **no listening test**, single synthetic clip; high SNR is not proof of better perceptual quality.

| 128 kbps target | actual kbps | SNR dB | segSNR dB | LSD dB | encode time, median of 3 |
|---|---|---|---|---|---|
| ffmpeg native aac (reference) | n/m | 18.8 | 33.2 | 3.04 | n/m |
| chelys-aac | 127.7 | 25.5 | 48.7 | 2.82 | 0.58 s (34x realtime) |
| filmcraft-aac | 130.8 | 16.7 | 34.9 | 4.06 | 0.86 s (23x) |
| oxideav-aac | 123.9 | 24.1 | 35.5 | 4.34 | 69.5 s (0.29x: unusable) |

| 64 kbps target | actual kbps | SNR | segSNR | LSD | time |
|---|---|---|---|---|---|
| ffmpeg native | n/m | 12.7 | 23.3 | 5.94 | n/m |
| chelys-aac | 63.6 | 21.4 | 37.9 | 7.16 | 0.50 s (40x) |
| filmcraft-aac | 66.7 | 10.6 | 26.7 | 8.17 | 0.62 s (32x) |
| oxideav-aac | 61.1 | 15.3 | 25.6 | 6.92 | 67.9 s (0.29x) |

Spread of the 3 runs: chelys 0.55-0.78 s / 0.50-0.71 s, filmcraft 0.79-1.00 s / 0.59-1.21 s (noisy, shared CPU). Conclusion: chelys-aac is the only candidate that is both fast and at least as good as ffmpeg's encoder by these proxies; it is also the youngest. Mitigation: hide behind an `AudioEncoder` trait; platform encoders first (Windows Media Foundation AAC, macOS AudioToolbox); on Linux ship chelys-aac, add a CI check that decodes its output with ffmpeg and an MF/AudioToolbox decoder (not yet done), and keep an optional `dlopen("libavcodec")` path. Next to try: listening test on real speech/music, mono, 44.1 kHz, 1 h file for drift, HE-AAC off.
- **Opus in MP4** (Windows test here: ffmpeg H.264+Opus .mp4 opens in WPF MediaPlayer on Win11 26300 with HasAudio=True, HasVideo=True, 3 s; not listened to). Others from search results only (anecdotal): Safari/iOS Opus-in-MP4 only from iOS 17 (Apple forum), Firefox had Opus-in-MP4 bugs (fixed in 63, later reports), Android 8 reports of no audio (ffmpeg-user list). WhatsApp, QuickTime, Windows Media Player proper: UNVERIFIED. Decision: AAC-LC default everywhere; Opus not offered.

### 2.5 Webcam and audio
- Webcam: `v4l` 0.14.0 (MIT, last release 2023-05, stale but kernel ABI is stable): MMAP stream, YUYV/MJPEG/NV12 enum works (type-checked; no /dev/video* in WSL so not run). Sandboxed/Flatpak: camera portal (`ashpd` feature `camera`) returns a PipeWire node: reuse the pipewire path.
- cpal 0.18.2 (Apache-2.0): hosts per README: Linux ALSA (default), JACK, PipeWire, PulseAudio (optional features; default priority PipeWire > PulseAudio > ALSA per CHANGELOG 0.18.0); macOS CoreAudio; Windows WASAPI. **System audio**: Linux, MEASURED in WSL (PipeWire 1.0.5 + pipewire-pulse, null sink playing a 440 Hz sine amplitude 0.125, 2 s capture): pulseaudio host lists `opr_sink.monitor` as an input device: 196608 samples, RMS 0.0874; pipewire host exposes sinks as Duplex and sets `STREAM_CAPTURE_SINK`: 192512 samples, RMS 0.0874 (expected 0.0884). Windows: source read, `build_input_stream` on a render device sets `AUDCLNT_STREAMFLAGS_LOOPBACK` (wasapi/device.rs:855): not run here. macOS: CoreAudio tap/aggregate loopback, 14.6+ (CHANGELOG 0.17.0; 0.18.0 fixes silent-capture bugs). Warning: CHANGELOG "Unreleased" replaces this implicit behaviour with `build_loopback_stream`: pin `=0.18.2` and expect a migration.

## 3. Linux test environment (WSL2 Ubuntu 24.04.4, kernel 6.18.33.2, 16 GB, systemd on)
State: passwordless `wsl -u root` works. Installed with apt: build-essential pkg-config cmake nasm clang libclang-dev xvfb x11-utils x11-apps xdotool xauth libx11/xcb/xext/xfixes/xdamage/xrandr dev, libpipewire-0.3-dev libspa-0.2-dev pipewire pipewire-pulse wireplumber pulseaudio pulseaudio-utils libasound2-dev libpulse-dev ffmpeg 6.1.1 libv4l-dev v4l-utils libva-dev vainfo libdbus-1-dev libgbm-dev libdrm-dev libssl-dev dbus-x11 xclip openbox. Rust: rustup minimal, rustc/cargo 1.100.1 under `/home/you/.cargo` (Windows has 1.99.1). Side effect: apt started user-level pipewire/wireplumber/pipewire-pulse (systemd --user); the `pulseaudio` package autospawns a real PulseAudio 17 on default `pactl` calls, so tests use their own stack (below).
Facts: WSLg present (`/mnt/wslg/PulseServer`, sink `RDPSink`, source `RDPSource`, `RDPSink.monitor` is capturable); no `/dev/dri`, no `/dev/video*`, only `/dev/dxg`: no VA-API, no camera, no portal/Wayland compositor with ScreenCast, so portal+PipeWire video capture cannot be tested here (type-checks only).
Pitfalls found: (1) Git Bash passes `HOME=/c/Users/you` into WSL and mangles `/mnt/...`: always `MSYS_NO_PATHCONV=1 wsl -- env HOME=/home/you bash <script on /mnt/c/...>`. (2) Do not leave the Windows PATH in WSL when building: link steps sat 5+ min in `p9_client_rpc`; scripts set `PATH=$HOME/.cargo/bin:/usr/local/bin:/usr/bin:/bin` (after that spike `cargo check` took seconds). Build under `$HOME`, `CARGO_TARGET_DIR=$HOME/target`, never /mnt/c. (3) `/tmp/.X11-unix` is a read-only tmpfs from WSLg, Xvfb fails to bind: run inside `wsl -u root -- unshare -m bash x11ns.sh` where the script does `mount -t tmpfs -o mode=1777 tmpfs /tmp/.X11-unix` then `runuser -u you -- ...`. (4) Never use bare `wait` after starting Xvfb in a script (hung 9 min).
Commands (scripts in `scratchpad/unix`: wsl_check.sh, wsl_build.sh, x11ns.sh + x11body.sh, audio_body4.sh):
- build: `MSYS_NO_PATHCONV=1 wsl -- env HOME=/home/you bash /mnt/c/.../wsl_build.sh` (copies `linux-spike`, `cargo build --release`, 10 s warm).
- X11 test: Xvfb :99 -screen 0 1920x1080x24 + xclock + xeyes + xdotool, then `linux-spike x11`.
- Audio test: own `XDG_RUNTIME_DIR=/tmp/oprxdg` + `PULSE_SERVER=unix:/tmp/oprxdg/pulse/native`, start `pipewire`, `wireplumber`, `pipewire-pulse`, `pactl load-module module-null-sink sink_name=opr_sink`, play with `ffmpeg -f lavfi -i sine=f=440 -f pulse -device opr_sink x`, run `linux-spike audio <pulseaudio|pipewire> opr_sink`.

## 4. Open questions / next experiments
macOS: run mac-spike on a real Mac (idle frame contents, VT Quality on H.264, TCC re-prompt behaviour, restart-after-grant); Linux: Wayland session (GNOME + KDE VM) for portal, DMA-BUF, GlobalShortcuts support; VA-API on the Radeon 780M in a real Linux boot; chelys-aac listening test + MF decode; whether `cidre` checks with clang+SDK; libpipewire helper-process design.

## 5. Linux: verification status (2026-12-12)

Code: `crates/engine/src/platform/linux/` and `platform/openh264.rs`. Tests ran in WSL2 Ubuntu 24.04 (Xvfb 1920x1080x24 in a private mount namespace, a private PipeWire 1.0.5 + pipewire-pulse + wireplumber stack with a null sink, ffmpeg 6.1.1 to decode). Libraries needed at run time: `libpipewire-0.3` only (linked by the `pipewire` crate); build time `libpipewire-0.3-dev libspa-0.2-dev libclang-dev clang pkg-config nasm`.

| Part | Status | Evidence |
|---|---|---|
| `now`, `free_space`, `prioritize_thread` (nice -10 on the thread, ignored when refused) | ran | clock is CLOCK_MONOTONIC via rustix; no unsafe |
| X11 `displays` (RandR monitors, Xft.dpi scale), `windows` (_NET_CLIENT_LIST, own pid and untitled windows skipped), `screenshot` | ran under Xvfb | 8 tests in `x11/tests.rs` |
| X11 capture: XShm (memfd) + XDamage regions + XFixes cursor drawn into the frame; display, region, window (follows move and resize, closed or unmapped -> `SourceClosed`) | ran under Xvfb | dirty rects equal the drawn rects; damage outside the region ignored; cursor drawn, moved and erased without trace |
| X11 end to end: `open_video` -> `SoftwarePath` -> OpenH264 -> `Mp4Writer` -> ffmpeg decode | ran | packet times equal the 4 scheduled pts (< 2 ms), decoded colours within 16 levels |
| OpenH264 adapter (screen content, constant QP per frame, 2 slices, IDR on hint) | ran, also on Windows | slice QPs read back with ffmpeg `trace_headers` equal `hint.qp` for every slice of every frame |
| AAC (chelys-aac, 128 kbit/s CBR) | ran | ffmpeg decode: priming 1024 samples at the start and at the end of the stream, chirps intact (> 0.9 of energy) |
| System audio (monitor of the default output), microphones (monitors excluded), default-device change reported as `DeviceLost` | ran against pipewire-pulse | 440 Hz tone: level within 0.02 of expected, pitch within 10%; stamps contiguous; test needs `OPR_TEST_TONE=1` because it plays a tone |
| PipeWire half of Wayland capture (format negotiation, shared-memory buffers with stride, crop, stop) | ran against a live PipeWire video source (gst `videotestsrc ! pipewiresink`) | test needs `OPR_TEST_PIPEWIRE_NODE=<node id>` |
| **Portal ScreenCast flow** (dialog, restore token, session close, cancelled -> `PermissionDenied`) | **compiled only** | no compositor or xdg-desktop-portal in WSL |
| **V4L2 cameras** (`cameras`, `open_camera`, mode choice, capture thread) | **compiled only**; mode choice and MJPEG decoding are unit tested | no `/dev/video*` in WSL |
| Wayland `displays` pseudo display, empty `windows`, `screenshot` unsupported | compiled only | trivial branches |
| VA-API / NVENC | not implemented | no `/dev/dri` in WSL |

How to run: `XDG_SESSION_TYPE=x11` and `DISPLAY` must point at the test server (WSLg exports `XDG_SESSION_TYPE=wayland`, and the X tests would otherwise skip or hit the WSLg display). Session type selects the backend at run time: `XDG_SESSION_TYPE` wayland or x11, else `WAYLAND_DISPLAY`.

### CPU of 1080p30 capture and encode (WSL2, Xvfb, 2 OpenH264 slice threads, nice 19)
The machine was at 100% CPU from other work, so these are pessimistic and noisy. Capture, conversion, scheduler and encoder run in one process; Xvfb and the scrolling client are separate processes and not counted. Scrolling: a client scrolls the 1920x1080 window by 10 px per frame, 30 times per second, and draws a text line every second frame (damage is the whole window). 10 s per run, final build.

| | runs | CPU, % of one core | frames encoded per second (30 offered) | encode + convert per frame | bitrate |
|---|---|---|---|---|---|
| static screen | 3 | 5.0, 5.6, 5.7 (median 5.6) | 1.1 | 26-31 ms (key frame, refinement) | 5 kbit/s |
| scrolling | 5 | 80, 103, 104, 104, 106 (median 104) | 8.6, 13.1, 13.9, 17.4, 25.2 (median 13.9) | 19, 37, 48, 51, 79 ms (median 48) | 210-365 kbit/s |

So on this loaded machine 1080p30 scrolling is **not** sustained: the encoder saturates one core and the video thread skips ticks (the session's backpressure rule), keeping time. The best run encoded 25.2 frames per second at 80% of a core. Slices did not give a clean win under load (in a stand-alone probe on the same noisy host, wall time per frame fell from about 75 to 53 ms with 2 slices while CPU time rose). Alternatives measured with the same loop (2 runs each, OPR scheduler QPs): camera mode (`CameraVideoRealTime`, low complexity) 13-18 ms per frame but 1.0-2.8 Mbit/s against 0.35 Mbit/s, so screen content mode stays. Not tried: fewer pixels (output is 1080p at most in software mode), a hardware encoder, frame-parallel encoding. A first-order cost is OpenH264 itself (screen content mode scans for scrolling): a VA-API or NVENC path is the way to 30 fps scrolling at 1080p with a low CPU load.

### Findings worth knowing
- OpenH264 changes QP of a running encoder only through the raw option `ENCODER_OPTION_SVC_ENCODE_PARAM_EXT` (`iDLayerQp`, rate control off); that is the one unsafe block. The encoder needs one picture before options can be read, so the adapter encodes a blank picture of the final size first and drops its packet. In screen content mode scene change detection cannot be switched off, so a large change can produce an IDR the scheduler did not ask for (`key` is reported truthfully).
- PulseAudio-protocol `latency` in cpal's callback info swings by about 100 ms in a sawtooth (5 to 108 ms); using it as the capture time made the mixer insert false gaps. Block time is therefore callback time minus the block length, smoothed so that callback jitter does not stretch the audio and a drifting device clock is still followed.
- cpal's stream type is not `Send`, so each capture owns a thread that holds the stream; the same holds for the V4L2 stream and the PipeWire loop.
- Wayland: no damage rectangles are used (PipeWire's damage meta is not requested), DMA-BUF is not requested, windows are chosen in the portal dialog, `screenshot` is unsupported, the region is cropped from the monitor stream. Restore tokens are kept in memory for the run (persist mode "application"), not on disk.
- OpenH264 is built from source (`source` feature, needs nasm): no Cisco patent coverage, see 2.3.
