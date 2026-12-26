<p align="center">
  <img src="docs/media/logo.svg" width="96" height="96" alt="OPR logo: four viewfinder corners around a red recording dot">
</p>

<h1 align="center">OPR</h1>

<p align="center">
  <b>The 4 MB screen recorder for Windows, macOS and Linux.</b><br>
  Your screen, your voice and, if you like, your face, in an MP4 file on your own computer.<br>
  Free and open source. No account, no watermark, no time limit.
</p>

<p align="center">
  <a href="https://github.com/G26karthik/opr/releases/latest"><b>Download</b></a> &nbsp;
  <a href="https://g26karthik.github.io/opr/">Website and film</a> &nbsp;
  <a href="https://g26karthik.github.io/opr/compare/">Comparison</a> &nbsp;
  <a href="https://g26karthik.github.io/opr/help/">Help</a>
</p>

<p align="center">
  <a href="https://g26karthik.github.io/opr/#film"><img src="docs/media/film.jpg" width="830" alt="A frame of the OPR film: a thin tile with a glowing red dot, labelled OPR, 4 MB, in front of towers labelled 168, 148 and 142. Click to watch the film"></a>
</p>

Screen recorders got heavy. This is what you download on Windows, in megabytes, drawn to scale:

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/media/sizes-dark.svg">
    <img src="docs/media/sizes-light.svg" width="840" alt="Camtasia 335 MB, OBS Studio 194, ShareX 168, Cap 148, Loom 142, OPR 4">
  </picture>
</p>

It stays light while it works, too. Recording 1080p on our test laptop took 4 to 7% of one processor thread (OBS Studio as installed: 17 to 22%), and an hour of somebody typing code comes to about 30 MB, or up to 90 if they talk all the way through. OPR uses the video encoder your system already has and stores a picture only when something on the screen has changed. [All measurements, and where OPR loses](docs/BENCHMARKS.md).

## Download

| System | File | Then |
|---|---|---|
| Windows | [`windows-x64.zip`](https://github.com/G26karthik/opr/releases/latest), 4.1 MB | Unzip, double-click `opr.exe` |
| macOS 13 or later | [`macos-arm64.dmg`](https://github.com/G26karthik/opr/releases/latest), 3.9 MB, or `-x64` for Intel | Drag OPR into Applications |
| Linux | [`linux-x86_64.AppImage`](https://github.com/G26karthik/opr/releases/latest), 6.3 MB, or `-aarch64`; the `.tar.xz` is 4.3 MB | `chmod +x`, run it |

**The first start asks for an extra click**, because the builds aren't signed with a paid certificate:

- Windows: **More info**, then **Run anyway**.
- macOS: open it once, then System Settings > Privacy & Security > **Open Anyway**.

This page describes version 1.2.0. Checksums, libraries for Linux and updating: [docs/INSTALL.md](docs/INSTALL.md).

## What you can do with it

<p align="center">
  <img src="docs/media/ui/1.2-windows.png" width="262" alt="Choosing a window: a card with a picture for each open window">
  &nbsp;
  <img src="docs/media/ui/1.2-camera.png" width="262" alt="The camera picture in the corner of the preview, with its shapes, size, border and shadow">
  &nbsp;
  <img src="docs/media/ui/1.2-cut.png" width="262" alt="A finished recording with two handles that mark what to keep">
</p>

**Record one window and leave the rest out.** Pick it from pictures of your open windows. Whatever pops up in front of it stays out of the video. Or take the whole screen, or draw an area. (On Wayland your desktop asks what to share instead.)

**Put your face in a corner, or don't.** Circle, square, or a shape you draw. Drag it, resize it, hide it.

**Cut off the fumbling at the start.** Drag two handles, and the cut lands on the exact frame. Every later picture comes out bit for bit as it was recorded, so nothing gets softer, and it takes a second or two. (On Linux this needs Cisco's OpenH264. A recording in AV1, if you choose that, is cut at key frames.)

There's more when you want it: pause, global shortcuts, separate tracks for voice and computer sound, the last 30 seconds on demand, 24 to 60 frames a second, zoom on clicks and small copies for chats (both on Windows). [Everything, and how far each part was tested](docs/FEATURES.md).

## Next to the others

| | OPR | OBS Studio | ShareX | Cap | Loom, free |
|---|---|---|---|---|---|
| Windows download | **4.1 MB** | 194 MB | 168 MB | 148 MB | 142 MB |
| On your disk | **9.4 MB** | 617 MB | 542 MB | 440 MB | not measured |
| Memory while it waits | **6 MB** | 113 MB | 99 MB | 183 MB | not measured |
| Runs on | **Windows, macOS, Linux** | **Windows, macOS, Linux** | Windows | **Windows, macOS, Linux** | Windows, macOS, browser, phones |
| Longest recording | **No limit** | **No limit** | **No limit** | **No limit**, shared links 5 min | 5 minutes, 25 videos |
| The video goes to | **your computer** | **your computer** | **your computer** | your computer, or Cap for a link | Loom's servers |
| Source code | **open** | **open** | **open** | **open** | closed |
| Link to send | no | no | **yes** | **yes** | **yes** |
| Live streaming | no | **yes** | no | no | no |

From the makers' own pages on 25 December 2026; disk and memory [measured](docs/BENCHMARKS.md#before-the-first-recording) that day on a hosted computer without a camera or microphone (on our laptop OPR waits with 13 to 15 MB). [Sources, and five more recorders](https://g26karthik.github.io/opr/compare/).

If you stream or mix scenes, use OBS Studio, it's wonderful at that. If you need a link the moment you stop, look at Cap or Loom. OPR records, cuts, and gets out of your way.

## Nothing leaves your computer

There is no server. OPR has no account, no telemetry and doesn't check for updates. The only download in it is Cisco's OpenH264 library, on Linux, to record without a hardware encoder or to cut at the exact frame, and only after you press Download. Unplug the network and everything still works. [More about privacy](https://g26karthik.github.io/opr/privacy/).

## How well it's tested

| | |
|---|---|
| Windows 11 | One real laptop, with its webcam and microphone |
| Windows 10 | Not tested. It needs version 1903 or later |
| Windows on ARM | The package starts and records on a hosted computer. Never on a real one |
| Linux | Virtual machines: Ubuntu 24.04 with GNOME on X11 and Wayland, KDE Plasma on Wayland. No real computer |
| macOS | Hosted virtual Macs with macOS 15 and 26, Apple silicon and Intel. Not 13 or 14, no real camera, no Retina display |

So your computer may well be the first of its kind. [Tell us how it went](docs/USER-TESTS.md), especially if it went wrong. What we already know about is in [docs/KNOWN-LIMITATIONS.md](docs/KNOWN-LIMITATIONS.md).

## Build it yourself

You need Rust 1.95 or later, plus the Visual Studio C++ tools on Windows or the Xcode command line tools on macOS. On Ubuntu: `sudo apt-get install pkg-config clang libclang-dev libpipewire-0.3-dev libspa-0.2-dev libfontconfig1-dev libasound2-dev`.

```text
cargo build --release -p opr
```

The program is `target/release/opr`. Packaging, tests and licence checks: [docs/BUILDING.md](docs/BUILDING.md). How it works inside, from capture to file: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md). Want to change something? [CONTRIBUTING.md](CONTRIBUTING.md).

## Licence

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), whichever you prefer. The licences of everything OPR is built from come with every download. The interface is made with [Slint](https://slint.dev).

On Windows and macOS OPR uses the H.264 encoder of the system, on Linux that of the graphics chip or Cisco's OpenH264. [Notes on codec patents](docs/CODEC-PATENTS.md), if you want to redistribute it.
