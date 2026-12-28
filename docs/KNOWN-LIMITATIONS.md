# Known limitations

- Windows, on a second graphics chip's encoder (the display's one failed): about 190 MB more memory with NVENC, H.264 only.
- Recordings made with NVIDIA's encoder by OPR 1.0.0 or 1.1.0 stop after a few frames in players and tools that use Cisco's OpenH264. 1.1.1 fixes
  new recordings only. The old files are complete; FFmpeg and Windows' own decoder read them to the end.
- Builds are unsigned. Windows and macOS show the first-launch warnings described in [INSTALL.md](INSTALL.md).
- X11 and Wayland cannot keep OPR's own windows out of a recording. There is no floating camera bubble
  there (the camera is still recorded where the stage shows it), and the recording toolbar goes outside the
  recorded area, or starts minimised when the whole screen is recorded: on X11 stop with the shortcut.
- Wayland has global shortcuts only after you turn on the setting that asks the desktop for them (not yet run on a Wayland desktop). Without them, stop by opening OPR from the dock, or end the sharing in the
  desktop's panel: the recording is saved either way.
- Linux: if the desktop's services stop during a Wayland recording, the recording ends and is saved, for nobody could tell OPR any more that you have stopped the sharing. OPR then asks again
  for its shortcuts and for the screen to stay on; the next recording needs no restart. Tried with a bus of its own, not on a real desktop. In 1.2.0 and earlier another program on your computer could
  cause this through a weakness in a library OPR uses (`zbus` 5.19.0, RUSTSEC-2026-0724), and OPR had to be started again. Nobody can read or change your recordings through it.
- A window is recorded alone, without the menus, dialogs and tooltips that are windows of their own (tested on X11, expected on Windows). Record the display or an area to have them. On X11 it needs the COMPOSITE extension, which every current X server has.
- After switching a muted microphone on, the first tenth of a second (a fifth on Linux) is left out. A microphone that delivers its sound later than that (some Bluetooth headsets might; not measured) could still pass a remainder of what was said before.
- A smaller copy for sharing (10, 25, 50 MB) can be made on Windows only.
- Window picker: on macOS the cards show the first letter of the application in place of its icon. A window that is minimised, does not answer or refuses pictures has no picture, on X11 neither has any window without a compositing manager (current desktops have one). Wayland keeps the desktop's own dialog.
- X11: the preview of a window that lies across two monitors shows only the part on one of them. The recording has all of it.
- Linux records with a hardware encoder when there is one. Otherwise OPR needs the OpenH264 library: it offers to download Cisco's copy once (Settings can turn it off); without one it cannot record. Ubuntu's own `libopenh264` has an older soname, so there OPR offers Cisco's download.
  With the software encoder, a virtual machine with four processor threads recorded 1080p
  with a moving video at 30 frames per second. WSL2 on a loaded machine managed about 14 on a scrolling page.
- Linux sound is Opus (system libopus; without it the recording has no sound). Tested 2026-12: Opus in MP4 decodes in Windows 11 Media Foundation (the latest run a Linux recording, 2026-12-23), in Edge, in macOS 26.7 AVFoundation (read to PCM on a CI runner with no audio device, not listened to) and in ffmpeg. Not tested: Windows 10, QuickTime or Safari playback, Firefox, VLC, mpv, phones. The published upload guides of X, LinkedIn and WhatsApp name only AAC, so those sites may not accept it (not tested: needs an account).
- macOS asks for the permission to record the screen, and macOS 15 asks a second time at the first recording and again from time to time.
  The builds have no Apple developer certificate, so a new version of OPR has to be allowed again.
- Windows on ARM: the package starts and records on a hosted computer; it was never run on a real one. Windows 10 and macOS 13 and 14 were never tried. Webcam picture quality and sync with speech, webcams other than one laptop's built-in camera, high-DPI and multi-monitor setups, HDR and slow computers are listed in [USER-TESTS.md](USER-TESTS.md) as not yet verified.
- Only one Windows laptop was benchmarked; see "Not measured" in [BENCHMARKS.md](BENCHMARKS.md).

## Features new since 0.1.2

These apply to features that 0.1.2 does not have (see [FEATURES.md](FEATURES.md)).

- Wayland DMA-BUF capture, VA-API region quality, macOS capture without a copy and the separate camera file were never run on real hardware or a real camera.
- Hiding the camera during a recording blanks it in the separate camera file: the file keeps running and shows black until the camera is shown again.
- AV1 was tested on one AMD laptop only; many players, chat apps and editors cannot open AV1.
- Click zoom works on Windows only. Instant replay and the pointer log are not available on Wayland. The echo reduction setting is Windows only, and how much echo it removes was not measured.
- The redesigned window was checked on Windows 11 only.
- A cut of an AV1 recording starts at the first key frame after the chosen time (5, 10 or 20 seconds apart while the picture changes, about
  31 seconds on a still screen). The page says so before the cut and the result says where. On Linux an exact cut needs Cisco's OpenH264 to
  decode, also where a graphics chip records; OPR offers it in Settings. Recordings that OpenH264 itself made before 1.2.0 can only be
  cut at key frames.
- The first picture of a cut takes about 0.2 to 1 MB at 1080p, so a short cut can be larger than its share. A cut took 0.4 to 2.4 seconds on the laptop,
  because everything from the last key frame up to the cut is decoded. The picture ends at the chosen end, the sound up to about 43 ms (two
  audio packets) before it, and it can begin up to 21 ms after the picture. The file holds no video or sound from before its start.
- "Even out my voice" follows the voice within about a second. Music played into the microphone changes in volume, and room noise
  is never turned up past -50 dB, so a quiet voice in a loud room stays quiet. It is off by default.
- Play and Show in folder act on the first part of a recording that continues in several files.

## Troubleshooting

- **Quiet words sound thin, muffled or are missing (Windows).** Many laptops send the microphone through the maker's own noise suppression before
  any program gets the sound, and it takes quiet speech for noise. OPR records what arrives; it has no noise suppression of its own (checked: with
  the same sound going in, words at -40 dB come out at -40 dB, and what carries speech, up to 8 kHz, changes by at most 0.5 dB). Turn the effects off in Windows:
  Settings > System > Sound, choose the microphone, **Audio enhancements: Off**, and compare. Some makers have their own switch in their own app.
- **The AppImage does not start.** Check that `libpipewire-0.3`, `libasound` and `fontconfig` are installed. Without FUSE, run
  `./OPR-...AppImage --appimage-extract-and-run`.
- **Linux: "cannot record" without a graphics-card encoder.** OPR needs OpenH264; accept the download in the app or install the system's `libopenh264` (2.6 or later).
- **macOS refuses to open OPR.** Use **Open Anyway** in System Settings > Privacy & Security; see [INSTALL.md](INSTALL.md).
- **Windows: "not enough memory to record".** OPR ran out of memory and says so instead of closing. In tests with a memory cap it appeared below about 116 MB; at 116 MB and above, recording worked normally (release notes of 0.1.2).
