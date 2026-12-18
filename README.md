# OPR

OPR is a free screen recorder for Windows, macOS and Linux. It records your screen, an optional camera
picture and sound, and saves an MP4 file you can share yourself. There are no accounts and no watermarks.

<img src="docs/screenshots/home-camera-125-light.png" alt="OPR ready to record a screen with a round camera picture" width="440"> <img src="docs/screenshots/saved-dark.png" alt="OPR after a recording, in the dark theme" width="352">

## Download and run

1. **Download** the file for your system from the Releases page of this repository:
   - Windows: `OPR-<version>-windows-x64.zip` (or `-arm64` on Windows on ARM)
   - macOS: `OPR-<version>-macos-arm64.dmg` (Apple silicon) or `-x64.dmg` (Intel)
   - Linux: `OPR-<version>-linux-x86_64.AppImage` (or `-aarch64` on ARM), from version 0.1.2
2. **Open it.**
   - Windows: unzip the file and double-click `opr.exe`. No installer.
   - macOS: open the `.dmg` and drag OPR into Applications. Then follow the first-launch steps below.
   - Linux: `chmod +x OPR-*.AppImage`, then run it.
3. **Record.** Choose what to record, press the red button, and press it again to stop. The file is saved in
   the `OPR` folder inside your Videos folder.

### First launch on Windows (SmartScreen)

The builds are not code-signed, so Windows shows "Windows protected your PC". Click **More info**, then
**Run anyway**. The wording can differ between Windows versions.

### First launch on macOS (Gatekeeper)

The builds are not notarised by Apple, so macOS blocks the first launch.

1. Open OPR once. macOS refuses to open it.
2. Open **System Settings > Privacy & Security**, scroll down to the message about OPR, and click
   **Open Anyway**. The button stays available for about an hour after the first attempt.
3. Enter your password. macOS asks again on the next start.

Apple removed the older right-click > Open shortcut in macOS Sequoia, so use the settings page.
If you are comfortable in Terminal, `xattr -dr com.apple.quarantine /Applications/OPR.app` does the same.

Then allow **Screen Recording** when macOS asks. macOS asks for the camera and microphone the first time OPR uses them.

### Linux

The AppImage needs glibc 2.35 or later: Ubuntu 22.04, Debian 12, Fedora 36 and newer. It started on Ubuntu 24.04 without extra packages (`fuse3`, part of the desktop, is enough). Without FUSE, run it
with `./OPR-...AppImage --appimage-extract-and-run`.
OPR links `libpipewire-0.3`, `libasound` and `fontconfig`, which desktop distributions install; the AppImage
does not start without them. On Wayland the desktop asks you to choose what to share the first time; OPR keeps
that choice for later runs (pick "Choose again in the system dialog" to change it), and the Window and Area tabs
are not offered.

## What is recorded, and where it goes

- The screen, a window or an area that you choose.
- The camera picture, only when you turn the camera on.
- Your microphone and the system sound, each only when you turn it on.

Files are written to your computer only: `Videos/OPR`. OPR has no account, does not connect to the
internet, and does not upload anything. Sharing is up to you: send the file yourself.

## Features and status

| Platform | Status | What has been run |
|---|---|---|
| Windows 11, x64 | Tested on real hardware | One laptop: Windows 11 build 26300, Ryzen 9 8945HS, Radeon 780M, RTX 4060 Laptop |
| Windows on ARM | Built, never run | The release workflow builds it on an ARM computer |
| Linux, X11 | Tested in a virtual machine | Ubuntu 24.04 with GNOME 46 on Xorg: screen, single window, one of two monitors (a split virtual screen), camera and system sound, started and stopped with the shortcut while another window had the focus; area capture, microphone and file copy to the clipboard in tests |
| Linux, Wayland (portal) | Tested in a virtual machine | Ubuntu 24.04 with the mouse driven by a script. GNOME 46: screen and single window, camera, system sound, pause, stop from the app and from the desktop, cancel, camera unplugged, recovery after the app was killed. KDE Plasma 5.27: screen and single window, camera, stop from the desktop, a second recording |
| macOS 13 and later (Apple silicon, Intel) | Tested on hosted virtual Macs | macOS 15 and 26 on Apple silicon, macOS 15 on Intel: screen, window, area, system sound, microphone, pause, shortcut, the floating camera bubble (with a synthetic camera), quitting and killing while recording, first start without the permission. No real camera, no Retina display; the frame rate could not be judged there |

Features in the code: record a display, a window or an area; a camera picture in a round or other shape;
microphone and system sound; pause and resume; global keyboard shortcuts; MP4 with H.264 video and AAC audio (Opus on Linux).
Linux cameras were tested with two virtual V4L2 cameras (raw and MJPEG), not with a real one.

### Quality, resolution, frame rate and sound

Settings has a "Recording and quality" group. Each choice is remembered; "Restore defaults" resets only these four.

- **Quality:** Automatic (the default, adapts to the computer), Compact, High, Maximum and Custom. Maximum uses a fixed, low
  quantiser (16) at the screen's own size up to the encoder limit, with no bitrate cap and no quality drop under heavy motion;
  unchanged frames are still skipped. It is not lossless, and its files are the largest.
- **Custom** has a "compression strength" from 0 to 100%. It maps linearly onto the H.264 quantiser: quantiser = 16 + round(strength x 24 / 100),
  so 0% is 16, 50% is 28 and 100% is 40. A higher number is a stronger compression and a coarser picture. No file size is promised: it depends on the content.
  On Windows without per-frame quantiser control, the encoder's own quality scale is used instead, and below 16 it gives no finer picture.
- **Resolution:** Automatic (follows the quality; with Automatic, High or Custom quality on a hardware encoder it keeps the screen's own size), Native, 2160p, 1440p, 1080p, 720p (the short side). A choice is never enlarged: if the screen is
  smaller, OPR records at the screen's size. H.264 encoders stop at 4096 pixels on the long side (AV1: 8192), so a larger picture is reduced to fit.
- **Frames per second:** 24, 30 or 60. 120 is not offered because it has not been measured as sustained on any computer here, and 4K at 120 is beyond H.264 levels.
  The file has a variable frame rate: still screens are not encoded again.
- **Sound quality:** Automatic (follows the quality: 96, 128, 160 or 192 kbit/s) or one of 96, 128, 160 and 192 kbit/s, which every platform's encoder takes.
- **Lossless** is not offered. See [docs/research/lossless.md](docs/research/lossless.md).

## Known limitations

- Builds are unsigned. Windows and macOS show the first-launch warnings described above.
- X11 and Wayland cannot keep OPR's own windows out of a recording. There is no floating camera bubble
  there (the camera is still recorded where the stage shows it), and the recording toolbar goes outside the
  recorded area, or starts minimised when the whole screen is recorded: on X11 stop with the shortcut.
- Wayland has no global shortcuts in OPR. Stop by opening OPR from the dock, or end the sharing in the
  desktop's panel: the recording is saved either way.
- X11: the preview of a window that lies across two monitors shows only the part on one of them. The recording has all of it.
- Linux records with a hardware encoder when there is one. Otherwise OPR needs the OpenH264 library: it offers to download Cisco's copy once (Settings can turn it off); without one it cannot record. Sound is Opus (system libopus; without it the recording has no sound). Opus in MP4 decoded in Windows Media Foundation, Edge and macOS AVFoundation when tested (2026-12), and plays in VLC, mpv and Android; the published upload guides of X, LinkedIn and WhatsApp name only AAC, so those sites may not accept it (not tested: needs an account). Ubuntu's own `libopenh264` has an older soname, so there OPR offers Cisco's download.
  With the software encoder, a virtual machine with four processor threads recorded 1080p
  with a moving video at 30 frames per second. WSL2 on a loaded machine managed about 14 on a scrolling page.
- macOS asks for the permission to record the screen, and macOS 15 asks a second time at the first recording and again from time to time.
  The builds have no Apple developer certificate, so a new version of OPR has to be allowed again.

## Benchmarks

One Windows laptop (Ryzen 9 8945HS, Radeon 780M), 1080p at 30 frames per second, six scenes, three runs each. OPR ran as
you use it, with its toolbar on the screen; both recorded the system sound:

| | OPR Automatic (default) | OPR High | OBS 33, constant quality | OBS 33 as installed |
|---|---|---|---|---|
| Typing code | 66 kbit/s | 68 kbit/s | 157 kbit/s | 6012 kbit/s |
| Slides | 257 kbit/s | 297 kbit/s | 326 kbit/s | 6012 kbit/s |
| Scrolling a web page | 1469 kbit/s | 1795 kbit/s | 2080 kbit/s | 6012 kbit/s |
| Sharpness of text and edges, six scenes (SSIM) | 0.970 to 0.997 | 0.975 to 0.997 | 0.975 to 0.997 | 0.973 to 1.000 |
| Processor, % of one thread | 4 to 7 | 4 to 8 | 21 to 27 | 17 to 22 |
| Memory | 120 MB | 113 MB | 286 MB | 508 MB |

Files of OPR Automatic were 44% smaller on average than those of OBS with constant quality: text is as sharp in documents, code
and desktop work, and slightly softer on slides, in scrolling and in fast motion. OPR High was 31% smaller at about equal sharpness.
Method, all scenes, where OPR loses and what was not measured: [docs/BENCHMARKS.md](docs/BENCHMARKS.md).

## Building from source

You need Rust 1.95 or later (`rustup`, edition 2024).

- Windows: the Visual Studio C++ build tools (MSVC).
- macOS: the Xcode command line tools.
- Linux (Ubuntu 24.04; the PipeWire headers of 22.04 are too old): `sudo apt-get install pkg-config clang libclang-dev libpipewire-0.3-dev libspa-0.2-dev libfontconfig1-dev libasound2-dev`

```text
cargo build --release -p opr
```

The program is `target/release/opr` (`opr.exe` on Windows). Build outside OneDrive or another synced folder: sync
clients slow the build down.

On macOS make the bundle (below) and start that: the bare program records other programs without a bundle as silence.

To make the release files yourself:

- Windows: `pwsh packaging/windows/make-zip.ps1 -Binary target\release\opr.exe -Version 0.1.2 -Arch x64 -OutDir dist`
- macOS: `sh packaging/macos/bundle.sh target/release/opr 0.1.2 arm64 dist`
- Linux: `APPIMAGETOOL=/path/to/appimagetool-x86_64.AppImage sh packaging/linux/build-appimage.sh target/release/opr 0.1.2 x86_64 dist`

The Linux AppImage explains which libraries it leaves to the system.

## Tests

```text
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

On Linux, run the tests under a virtual X server: `xvfb-run -a -s "-screen 0 1280x1024x24 -noreset" cargo test --workspace` (not in WSL as it is: WSLg
keeps `/tmp/.X11-unix` read-only, so the X11 tests fail to connect). Tests that decode a recording need `ffmpeg`. Some tests need
a live PipeWire source or a tone to play; they are skipped unless their environment variable is set (see the
test code). The GitHub workflows in `.github/workflows` run these checks on Windows, macOS and Linux.

To check licences and advisories, install `cargo-deny` and run `cargo deny check` (policy in `deny.toml`).
To regenerate the third-party licence list, install `cargo-about` 0.9.3 (with `--features cli`) and run
`cargo about generate -c packaging/about.toml -o THIRD-PARTY-LICENSES.md packaging/third-party.hbs`.

## Architecture

How the code is organised, and why: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md). Design decisions and the
research behind them are in `docs/`.

## Licence

OPR is licensed under either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
Third-party components and their licences are listed in `THIRD-PARTY-LICENSES.md`, which is attached to every release.
Slint, the user interface toolkit, is used under its royalty-free licence. That licence needs either the `AboutSlint`
widget in an About screen of the application, or the Slint attribution badge on the download page.

## Codec patents

On Windows and macOS OPR uses the H.264 encoder of the operating system (Media Foundation and VideoToolbox),
so the encoder licence is the system vendor's. On Linux OPR uses a hardware encoder (VA-API or NVENC) when
there is one, otherwise the OpenH264 library at run time: the system's copy, or Cisco's binary, which OPR downloads
only when you ask and which Cisco's patent licence covers. The Linux binary contains no H.264 or AAC encoder; it
records sound as Opus through the system's libopus. The Linux AppImages are published from version 0.1.2 on that
basis; no lawyer has reviewed it, so anyone who redistributes a Linux build should take their own advice on H.264
patents. This is not legal advice.
