<a href="README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="media/strip-dark.svg"><img src="media/strip-light.svg" width="176" alt="All OPR documentation"></picture></a>

# Known limitations

Each entry says what you see, then the fix or the reason.

**On this page:** [Troubleshooting](#troubleshooting) · [All systems](#all-systems) · [Windows](#windows) · [macOS](#macos) · [Linux](#linux) · [Never tried](#never-tried)

## Troubleshooting

- **Quiet words are thin or missing (Windows).**<br>Fix: Settings > System > Sound > your microphone > **Audio enhancements: Off**. The laptop's noise suppression takes quiet speech for noise; OPR adds none.
- **The AppImage does not start.**<br>Fix: install `libpipewire-0.3`, `libasound` and `fontconfig`. Without FUSE, add `--appimage-extract-and-run`.
- **Linux says "cannot record".**<br>Fix: accept the OpenH264 download, or install `libopenh264` 2.6 or later.
- **macOS refuses to open OPR.**<br>Fix: System Settings > Privacy & Security > **Open Anyway** ([Install](INSTALL.md#macos-gatekeeper)).
- **"Not enough memory to record" (Windows).**<br>OPR ran out of memory, and says so instead of closing.

## All systems

- **A warning at first start.**<br>The builds are unsigned. [How to pass it](INSTALL.md).
- **Menus and tooltips are missing from a window recording.**<br>Fix: record the display or an area. (Tested on X11, expected on Windows; X11 needs the COMPOSITE extension.)
- **The first instant after unmuting is missing.**<br>The first tenth of a second (a fifth on Linux) is left out, so nothing said before slips in. A very late microphone (some Bluetooth headsets might; not measured) could still pass some.
- **The separate camera file turns black.**<br>That is the camera being hidden. The file keeps running.
- **An AV1 recording will not open.**<br>Many players, chat apps and editors cannot. Fix: leave AV1 off, as it is by default. Tested on one AMD laptop only.
- **A cut starts later than chosen.**<br>AV1, and recordings that OpenH264 made before 1.2.0, are cut at key frames ([how far apart](TESTING.md#cut-measurements)). The page says so before the cut.
- **A short cut is larger than its share.**<br>Its first picture alone takes about 0.2 to 1 MB at 1080p ([measurements](TESTING.md#cut-measurements)).
- **"Even out my voice" changes music too.**<br>Fix: leave it off (the default). It never raises room noise past -50 dB, so a quiet voice in a loud room stays quiet.
- **Play opens only the first file.**<br>A recording that continues in several files: Play and Show in folder act on the first.
- **A window has no picture in the picker.**<br>It is minimised, does not answer or refuses pictures.

## Windows

- **Old NVIDIA recordings stop after a few frames.**<br>Made by OPR 1.0.0 or 1.1.0, in players that use Cisco's OpenH264. Fix: play them with FFmpeg or Windows' own player; the files are complete.
- **About 190 MB more memory.**<br>A second graphics chip's NVENC encoder has taken over from the display's (H.264 only).
- **Echo reduction is unmeasured.**<br>Windows accepts the setting; how much echo it removes was not measured.

Smaller copies, click zoom and echo reduction exist only on Windows. The redesigned window was checked on Windows 11 only.

## macOS

- **Asked for the screen permission again.**<br>macOS 15 asks a second time at the first recording and from time to time. A new version of OPR needs allowing again (no Apple developer certificate).
- **The window picker shows letters, not icons.**<br>Each card has the first letter of the application instead.

## Linux

- **OPR's toolbar cannot hide from the recording (X11, Wayland).**<br>It goes outside the recorded area or starts minimised: on X11 stop with the shortcut. There is no floating camera bubble; the camera is still recorded.
- **No shortcut works on Wayland.**<br>Fix: turn on the setting that asks the desktop for them (not yet run on a Wayland desktop). Or stop from the dock, or end the sharing in the panel: the recording is saved.
- **No instant replay, pointer log or window picker on Wayland.**<br>The desktop's own dialog chooses what to share.
- **A Wayland recording ends early.**<br>The desktop's services stopped. Nobody could tell OPR any more that you have stopped the sharing, so it ends and saves the recording; the next one needs no restart (tried with a bus of its own, not on a real desktop). In 1.2.0 and earlier another program on your computer can also cut OPR off from these services, close it or use up its memory, through weaknesses in `zbus` and `zvariant` (RUSTSEC-2026-0724, -0740, -0741); start OPR again. Your recordings cannot be read or changed this way. Seen in the code, not tried; repaired in the next version.
- **The window preview shows only part of a window (X11).**<br>It lies across two monitors; the recording has all of it. No pictures at all means no compositing manager (current desktops have one).
- **OPR asks to download OpenH264.**<br>Needed without a hardware encoder, and for an exact cut. Ubuntu's own `libopenh264` is too old a soname, so there too it offers Cisco's copy.
- **No sound, or a site refuses it.**<br>Sound is Opus and needs the system's libopus. Some sites name only AAC ([what was played](TESTING.md#sound-in-opus)).

## Never tried

- **Windows on ARM** on a real computer (it starts and records on a hosted one), **Windows 10**, **macOS 13 and 14**.
- **Also not verified** ([the tester's checklist](USER-TESTS.md)): webcam picture quality and sync with speech, webcams other than one laptop's, high-DPI and multi-monitor setups, HDR, slow computers. Wayland DMA-BUF capture, VA-API region quality, macOS capture without a copy and the separate camera file never ran on real hardware or a real camera.
- **Only one Windows laptop was benchmarked;** see "Not measured" in [Benchmarks](BENCHMARKS.md).
