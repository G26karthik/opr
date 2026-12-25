<p align="center">
  <img src="docs/media/logo.svg" width="112" height="112" alt="OPR logo: four viewfinder corners around a red recording dot">
</p>

<h1 align="center">OPR</h1>

<p align="center">
  <b>A free screen recorder for Windows, macOS and Linux.</b><br>
  Records the screen, an optional camera picture and sound into an MP4 file. No account, no watermark, small files.
</p>

<p align="center">
  <a href="https://github.com/G26karthik/opr/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/G26karthik/opr/actions/workflows/ci.yml/badge.svg"></a>
  <a href="https://github.com/G26karthik/opr/releases"><img alt="Latest release" src="https://img.shields.io/github/v/release/G26karthik/opr?include_prereleases&label=release"></a>
  <img alt="Licence: MIT or Apache-2.0" src="https://img.shields.io/badge/licence-MIT%20or%20Apache--2.0-blue">
  <img alt="Platforms: Windows, macOS, Linux" src="https://img.shields.io/badge/platforms-Windows%20%C2%B7%20macOS%20%C2%B7%20Linux-lightgrey">
</p>

<p align="center">
  <a href="https://github.com/G26karthik/opr/releases/latest"><b>Download</b></a> &middot;
  <a href="docs/INSTALL.md">Install help</a> &middot;
  <a href="docs/FEATURES.md">Features</a> &middot;
  <a href="docs/BENCHMARKS.md">Benchmarks</a> &middot;
  <a href="docs/KNOWN-LIMITATIONS.md">Known limitations</a> &middot;
  <a href="docs/BUILDING.md">Build</a>
</p>

<p align="center">
  <img src="docs/media/ui/1.1-home.png" width="260" alt="OPR main window: Screen, Window and Area tabs, a preview with the camera in a corner, the camera's shapes, size, border, shadow and mirror, the Camera, Mic, Sound and Quality buttons, and the red Record bar">
  &nbsp;
  <img src="docs/media/ui/1.1-windows.png" width="260" alt="Choosing a window to record: a card for each open window with its picture, icon, title and program">
  &nbsp;
  <img src="docs/media/ui/1.1-saved.png" width="260" alt="OPR after a recording: the saved file with Copy file, Show, Rename, Cut and Delete">
</p>

<p align="center"><sub>The three pages of version 1.1.0, drawn by OPR's own interface test with made-up content.</sub></p>

This page describes version **1.1.1**. The builds are not code-signed, so Windows and macOS ask you to confirm the first start (see below).

## What it is for

- **Tutorials and walkthroughs.** Record the screen with your voice and, if you want, your face in a round camera picture.
- **Bug reports.** Record one window or one area, with the system sound, and attach the MP4.
- **Code and document demos.** Still screens cost almost nothing: typing code at 1080p and 30 frames per second averaged 66 kbit/s in the [benchmark](docs/BENCHMARKS.md) of 13 December 2026 (before 0.1.2; not repeated since).
- **Keeping recordings private.** Files stay on your computer. Sharing is up to you.

## Download

Get the file for your system from the [latest release](https://github.com/G26karthik/opr/releases/latest) and check it against SHA256SUMS. This page describes version 1.1.1. To try changes made after it, build the `dev` branch (see [Build from source](#build-from-source)).

| System | File | Open it |
|---|---|---|
| Windows, x64 (or ARM) | `OPR-<version>-windows-x64.zip` (`-arm64`) | Unzip, double-click `opr.exe`. No installer. |
| macOS 13 or later, Apple silicon or Intel | `OPR-<version>-macos-arm64.dmg` (`-x64.dmg` for Intel) | Open the `.dmg`, drag OPR into Applications. |
| Linux, x86_64 or aarch64 | `OPR-<version>-linux-x86_64.AppImage` (`-aarch64`) | `chmod +x OPR-*.AppImage`, then run it. |

Then choose what to record, press the red button, and press it again to stop. The file is saved in the `OPR` folder inside your Videos folder.

**Windows (SmartScreen).** Windows shows "Windows protected your PC". Click **More info**, then **Run anyway**.

**macOS (Gatekeeper).** Open OPR once; macOS refuses. Open **System Settings > Privacy & Security**, find the message about OPR and click **Open Anyway**, then enter your password. Allow **Screen Recording** when macOS asks.

**Linux.** Needs glibc 2.35 or later (Ubuntu 22.04, Debian 12, Fedora 36 and newer), PipeWire, ALSA and fontconfig.

**Coming from 0.1.x?** Please update: versions from 1.0.0 on have three privacy fixes ([CHANGELOG.md](CHANGELOG.md)). Replace the old file with the new one; your settings and recordings stay.

More detail, including checksums, updating and the Linux libraries: [docs/INSTALL.md](docs/INSTALL.md).

## What the repository shows

Every number below comes from a file in this repository. They were measured on 13 December 2026 on a build of commit `124cb30`, before 0.1.2, and not repeated on later versions, on one Windows 11 laptop (Ryzen 9 8945HS, Radeon 780M) at 1080p and 30 frames per second, against OBS Studio 33.0.3 with constant-quality H.264 (CQP 24). Nothing here says how OPR compares on other computers.

- **Smaller files, by an amount that depends on the scene.** OPR Automatic (the default) wrote files 21% (slides) to 59% (still document) smaller than OBS at constant quality: 39% smaller over the six scenes by total bytes, 44% by the geometric mean of the six ratios. It was slightly softer on slides, scrolling and fast motion, so this is not a comparison at equal quality. OPR High, about as sharp as OBS, was 7% smaller by total bytes (31% by geometric mean) and 4% larger in fast motion. Source: [docs/BENCHMARKS.md](docs/BENCHMARKS.md), 158 runs in [live_raw.csv](crates/bench/results/live_raw.csv).
- **Light on the computer.** 4 to 7% of one processor thread and 111 to 120 MB of memory, against 21 to 27% and 283 to 286 MB for OBS (same document).
- **It also loses.** OPR Automatic is slightly softer than OBS on slides, scrolling and fast motion, and it takes about 0.1 s longer to start. The full list is under "Where OPR loses" in the benchmarks.
- **No account, no upload.** OPR has no account and uploads nothing. The only network use is optional: on Linux, the download of Cisco's OpenH264 library, and only when you press Download.
- **Windows, macOS and Linux from one code base.** How each was tested is below.

One newer measurement, of the packaged app itself (24 December 2026, the same laptop, a synthetic 1920x1080 window at 30
frames per second, no camera or sound): peak memory while recording 114 to 130 MB in 0.1.3 and 89 to 91 MB in 1.0.0;
between recordings 58 to 72 MB in 0.1.3 and 22 to 25 MB in 1.0.0 ([docs/research/v1-comparison.md](docs/research/v1-comparison.md)).

| Platform | How it was tested |
|---|---|
| Windows 11, x64 | Real hardware: one laptop, with a real webcam and microphone checked by hand before 1.0.0 |
| Windows on ARM | Built, never run |
| Linux, X11 and Wayland | Virtual machines (Ubuntu 24.04, GNOME 46 and KDE Plasma 5.27). Not a physical Linux computer |
| macOS 13 and later | Hosted virtual Macs (macOS 15 and 26, Apple silicon; macOS 15, Intel). No real camera, no Retina display |

Details of what was run: [docs/FEATURES.md](docs/FEATURES.md). What is missing or odd: [docs/KNOWN-LIMITATIONS.md](docs/KNOWN-LIMITATIONS.md). What testers are asked to try next: [docs/USER-TESTS.md](docs/USER-TESTS.md).

## Features

In 1.1.0:

- Record a display, a window or an area. On Wayland the desktop's share dialog picks the source (OPR keeps that choice for later runs) and the Window and Area tabs are not offered.
- Choose a window from pictures of the open ones, with their icons and names.
- Camera picture in a round or other shape, with an optional border and shadow: click it in the preview, or press "Customize camera". Microphone (off until you turn it on) and system sound (on until you turn it off).
- Pause and resume. Global keyboard shortcuts, changeable in Settings: Ctrl+Alt+R record and stop, Ctrl+Alt+P pause,
  Ctrl+Alt+C camera, Ctrl+Alt+S save replay (Control+Option on a Mac; on Wayland only after you turn them on in Settings).
- MP4 with H.264 video and AAC audio (Opus on Linux).
- Quality: Automatic, Compact, High, Maximum or Custom. Resolution, 24, 30 or 60 frames per second, and sound quality can be set too.

New in 1.1.1: recordings made with NVIDIA's encoder also play where Cisco's OpenH264 decodes. Recordings made before stay as they are.

New in 1.1.0: the window picker with pictures, "Customize camera", a camera shadow, and settings in plain words.

New in 1.0.0: instant replay of the last 30 seconds, a Cut button on the result screen,
an optional separate camera file, click zoom and a pointer log, optional AV1 (Windows), separate microphone and system tracks,
less copying in capture on Windows, macOS and Linux, Wayland keeping your screen choice and opt-in global shortcuts, and the redesigned window.
Most of it was checked with tests and on one Windows laptop, not on real Linux or macOS hardware.

Also since 1.0.0: three privacy fixes (muted microphone, camera hidden during the countdown, windows on Linux with X11), a
smaller copy of 10, 25 or 50 MB for sharing (Windows), sound and camera that line up by themselves, steadier motion,
smaller downloads, a faster start and less memory on Windows, and a safer start: OPR never records another window, display
or camera than the one it shows, and renames, deletes or repairs only files a recording created. The full list is in
[CHANGELOG.md](CHANGELOG.md).

Which feature is in which version, and how far each was checked: [docs/FEATURES.md](docs/FEATURES.md).

## Build from source

You need Rust 1.95 or later (`rustup`; the version is pinned in `rust-toolchain.toml`).

- Windows: the Visual Studio C++ build tools.
- macOS: the Xcode command line tools.
- Linux (Ubuntu 24.04): `sudo apt-get install pkg-config clang libclang-dev libpipewire-0.3-dev libspa-0.2-dev libfontconfig1-dev libasound2-dev`

```text
cargo build --release -p opr
```

The program is `target/release/opr` (`opr.exe` on Windows). Build outside OneDrive or another synced folder. On macOS make the bundle first. Release files, tests and licence checks: [docs/BUILDING.md](docs/BUILDING.md). The `dev` branch has the changes made after the latest version. To contribute, read [CONTRIBUTING.md](CONTRIBUTING.md).

## More documents

- [docs/INSTALL.md](docs/INSTALL.md): first start on each system, checksums, Linux libraries
- [docs/FEATURES.md](docs/FEATURES.md): released and in-development features, what was run where, quality settings
- [docs/KNOWN-LIMITATIONS.md](docs/KNOWN-LIMITATIONS.md): limits and workarounds
- [docs/BENCHMARKS.md](docs/BENCHMARKS.md): method, tables, where OPR loses
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and [docs/DESIGN.md](docs/DESIGN.md): how the code is organised and why
- [docs/research/](docs/research/): the research behind the decisions
- [CHANGELOG.md](CHANGELOG.md), [SECURITY.md](SECURITY.md)

## Licence

OPR is licensed under either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
Third-party components and their licences are listed in `THIRD-PARTY-LICENSES.md`, which is attached to every release.
Slint, the user interface toolkit, is used under its royalty-free licence. That licence needs either the `AboutSlint`
widget in an About screen of the application, or the Slint attribution badge on the download page.

## Codec patents

On Windows and macOS OPR uses the H.264 encoder of the operating system, so the encoder licence is the system vendor's. On Linux it uses a hardware encoder when there is one, otherwise the OpenH264 library: the system's copy, or Cisco's binary, which OPR downloads only when you ask. The Linux binary contains no H.264 or AAC encoder. No lawyer has reviewed this, so anyone who redistributes a Linux build should take their own advice on H.264 patents. This is not legal advice. Full text: [docs/CODEC-PATENTS.md](docs/CODEC-PATENTS.md).
