# Features and what was tested where

## Which version has what

- **1.2.1** is the version this page describes (tag `v1.2.1`): 1.2.0 with repairs for Linux and nothing new. It has downloads for Windows, macOS and Linux.
- Before it came 1.2.0, 1.1.1 (1.1.0 with one fix, for new recordings made with NVIDIA's encoder), 1.1.0, 1.0.0 and 0.1.2. "New in" names the first
  of them with the feature. 0.1.3 and 0.1.4 were never published.

The check column says how far a new feature was checked. Details and numbers are in [PROGRESS.md](PROGRESS.md).

| Feature | Status | Checked |
|---|---|---|
| Display, window and area capture; camera picture; microphone and system sound; pause; global shortcuts; MP4 with H.264 and AAC (Opus on Linux) | Released in 0.1.2 | See the platform table below |
| Quality presets, resolution, frame rate, sound quality, Settings, About shows capture and encoder | Released in 0.1.2 | Windows laptop, tests |
| Linux AppImages (VA-API, NVENC, OpenH264) | Released in 0.1.2 (first Linux release) | Virtual machines only |
| "Not enough memory to record" message instead of closing (Windows) | Released in 0.1.2 | Memory-capped tests |
| Instant replay of the last 30 seconds (Settings, off; not on Wayland) | New in 1.0.0 | One Windows recording; shortcut and switch not driven end to end |
| Cut: two handles on the length of the recording, the picture at the one that moves, times that can be typed. It starts and ends at exactly the chosen times. The picture at the start is stored anew without any loss, every other frame is copied | New in 1.0.0; exact and with handles in 1.2.0 | 108 cuts of 27 synthetic recordings by the AMD, NVIDIA and Windows software encoders: every frame is the same, bit for bit. The application under Xvfb. macOS by the test on the hosted Mac. AV1 starts at the next key frame, which the page says before the cut |
| Even out my voice (off; Settings, Sound) | New in 1.2.0 | Offline, the same sound with and without it: phrases of a synthesised voice between -38 and -12 dB come out within 9 dB of each other instead of 24; a steady voice stays steady. One recording of a real voice |
| Rename, delete and Copy file on the result screen cover every part of a recording (`name (2).mp4`, ...) and the pointer log and camera file it made, never a look-alike file; a rename that would overwrite is refused | New in 1.0.0 | Unit tests with temporary files; clipboard with several files tested on Windows by the list it builds only, not pasted; macOS and Linux code compile-checked by reading only |
| Crash recovery repairs the recording and only the pointer log and camera file it listed when it started; files of recordings made with 0.1.2 or earlier are left alone | New in 1.0.0 | Unit tests with temporary files |
| Separate tracks for microphone and system sound (off) | New in 1.0.0 | Windows; Linux (Opus) not run |
| Separate camera file at the camera's own size (off); hiding the camera blanks it in the file | New in 1.0.0 | Fake camera in tests; no real camera |
| Click zoom and pointer log (off; zoom on Windows only) | New in 1.0.0 | Tests and a Windows run; zoom not checked by eye in a live recording |
| AV1 (off; only when the graphics chip has a hardware AV1 encoder, Windows) | New in 1.0.0 | One AMD laptop |
| Reduce echo from the speakers (Windows, off) | New in 1.0.0 | Accepted by Windows; how much echo it removes was not measured |
| Camera noise reduction | In the code only, not in Settings | Synthetic clips |
| Change information from capture (still screens cost less), file synced to disk every 10 s | New in 1.0.0 | Windows laptop, tests; Wayland and macOS not run on real hardware |
| Capture without a copy: Windows capture surface, Wayland DMA-BUF into VA-API, macOS NV12 surfaces | New in 1.0.0 | Windows laptop; Linux and macOS compile-checked and unit-tested only |
| Long-term references and camera-region quality on hardware H.264 (Windows, Linux NVENC); long-term references on AMD hardware AV1 (Windows) | New in 1.0.0 | Windows laptop (AMD, NVIDIA), WSL NVENC; synthetic content |
| Automatic, High and Custom keep the screen's own size on a hardware encoder; Automatic uses a coarser quantiser on 200 % displays | New in 1.0.0 | Windows laptop, synthetic scenes |
| Wayland keeps your screen choice between runs; opt-in global shortcuts through the desktop | New in 1.0.0 | Unit tests; not run on a Wayland desktop |
| Redesigned window | New in 1.0.0 | Windows 11 |
| Smaller copy of a recording for sharing: at most 10, 25 or 50 MB (Windows) | New in 1.0.0 | One Windows laptop, synthetic recordings |
| Another graphics chip's encoder takes over when the display's one fails (Windows) | New in 1.0.0 | One laptop (AMD display, NVIDIA beside it), with a failure made on purpose |
| Sound while the microphone is muted, a camera hidden during the countdown, and whatever covers a recorded window on X11 stay out of the recording | Fixed in 1.0.0 | Tests on the finished file with a synthetic microphone, camera and windows; muting and hiding also by hand with a real microphone and webcam on Windows |
| Window picker with a picture, icon and name of every open window (not on Wayland, which has its own dialog) | New in 1.1.0 | The app with synthetic windows, on a separate Windows desktop and on Linux with X11 (openbox); on a hosted Mac, without icons |
| "Customize camera" with shapes, size, border, shadow and mirror; the first click or drag on the camera in the preview counts | New in 1.1.0 | Interface tests; the app with a synthetic camera on Windows and on Linux with X11 |
| Settings in plain words, with an Advanced part | New in 1.1.0 | Interface tests, pictures looked at |

## What is recorded, and where it goes

- The screen, a window or an area that you choose.
- The camera picture, only when you turn the camera on.
- Your microphone, only when you turn it on.
- The system sound (what the computer plays), until you turn it off: it is on at first.

Files are written to your computer only: `Videos/OPR`. OPR has no account and does not upload anything. Sharing is up to you: send the file yourself.
The only network use is optional: on Linux, the download of Cisco's OpenH264 library, which happens only when you press Download
(a switch in Settings stops OPR from using it).

## Status per platform

| Platform | Status | What has been run |
|---|---|---|
| Windows 11, x64 | Tested on real hardware | One laptop: Windows 11 build 26300, Ryzen 9 8945HS, Radeon 780M, RTX 4060 Laptop |
| Windows on ARM | Runs on a hosted computer, never on a real one | The release workflow builds it on an ARM computer, starts the package there and records with it |
| Linux, X11 | Tested in a virtual machine | Ubuntu 24.04 with GNOME 46 on Xorg: screen, single window, one of two monitors (a split virtual screen), camera and system sound, started and stopped with the shortcut while another window had the focus; area capture, microphone and file copy to the clipboard in tests |
| Linux, Wayland (portal) | Tested in a virtual machine | Ubuntu 24.04 with the mouse driven by a script. GNOME 46: screen and single window, camera, system sound, pause, stop from the app and from the desktop, cancel, camera unplugged, recovery after the app was killed. KDE Plasma 5.27: screen and single window, camera, stop from the desktop, a second recording |
| macOS 13 and later (Apple silicon, Intel) | Tested on hosted virtual Macs | macOS 15 and 26 on Apple silicon, macOS 15 on Intel: screen, window, area, system sound, microphone, pause, shortcut, the floating camera bubble (with a synthetic camera), quitting and killing while recording, first start without the permission. No real camera, no Retina display; the frame rate could not be judged there |

Released in 0.1.2: record a display, a window or an area; a camera picture in a round or other shape;
microphone and system sound; pause and resume; global keyboard shortcuts; MP4 with H.264 video and AAC audio (Opus on Linux).
Linux cameras were tested with two virtual V4L2 cameras (raw and MJPEG), not with a real one.

The table above describes the runs of what 0.1.2 already had. The parts new in 1.0.0 and 1.1.0 were checked as the first table says.

What has never run on real hardware, and how to help: [USER-TESTS.md](USER-TESTS.md).

## Quality, resolution, frame rate and sound

Settings has these in the groups "Recording" and "Sound", and the picture size under "Advanced" (in 1.0.0 all of them are under "Recording and quality"). Each choice is remembered; "Restore defaults" resets only quality, AV1, resolution, frame rate and sound quality.

- **Quality:** Automatic (the default, adapts to the computer), Compact, High, Maximum and Custom. Maximum uses a fixed, low
  quantiser (16) at the screen's own size up to the encoder limit, with no bitrate cap and no quality drop under heavy motion;
  unchanged frames are still skipped. It is not lossless, and its files are the largest.
- **Custom** has a "compression strength" from 0 to 100%. It maps linearly onto the H.264 quantiser: quantiser = 16 + round(strength x 24 / 100),
  so 0% is 16, 50% is 28 and 100% is 40. A higher number is a stronger compression and a coarser picture. No file size is promised: it depends on the content.
  On Windows without per-frame quantiser control, the encoder's own quality scale is used instead, and below 16 it gives no finer picture.
- **Resolution:** Automatic (follows the quality), Native, 2160p, 1440p, 1080p, 720p (the short side). A choice is never enlarged: if the screen is
  smaller, OPR records at the screen's size. H.264 encoders stop at 4096 pixels on the long side, so a larger picture is reduced to fit.
  In 0.1.2 Automatic records up to 1440 lines on a hardware encoder (1080 on the software encoder) and High and Custom up to 2160.
  From 1.0.0 Automatic, High and Custom keep the screen's own size on a hardware encoder, and AV1 goes up to 8192 pixels.
- **Frames per second:** 24, 30 or 60. 120 is not offered because it has not been measured as sustained on any computer here, and 4K at 120 is beyond H.264 levels.
  The file has a variable frame rate: still screens are not encoded again.
- **Sound quality:** Automatic (follows the quality: 96, 128, 160 or 192 kbit/s) or one of 96, 128, 160 and 192 kbit/s, which every platform's encoder takes.
- **Lossless** is not offered. See [research/lossless.md](research/lossless.md).
