<a href="README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="media/strip-dark.svg"><img src="media/strip-light.svg" width="176" alt="All OPR documentation"></picture></a>

# What was tested where

The record behind [Features](FEATURES.md): which version brought what, what was run on each system, and how far each feature was checked.

**On this page:** [Versions](#which-version-has-what) · [Platforms](#status-per-platform) · [Feature checks](#feature-checks) · [Sound in Opus](#sound-in-opus) · [Cut measurements](#cut-measurements)

## Which version has what

- **1.2.1** is the version this page describes (tag `v1.2.1`): 1.2.0 with repairs for Linux and nothing new. It has downloads for Windows, macOS and Linux.
- Before it came 1.2.0, 1.1.1 (1.1.0 with one fix, for new recordings made with NVIDIA's encoder), 1.1.0, 1.0.0 and 0.1.2. "Since" names the first
  of them with the feature. 0.1.3 and 0.1.4 were never published.
- **0.1.2** had: recording a display, a window or an area; a camera picture in a round or other shape; microphone and system sound; pause and resume; global keyboard shortcuts; MP4 with H.264 video and AAC audio (Opus on Linux). The runs under [status per platform](#status-per-platform) are of these; what came in 1.0.0 and 1.1.0 was checked as the [feature checks](#feature-checks) say.
- **Settings:** in 1.0.0 the recording, sound and picture-size settings are all under "Recording and quality"; later they are in "Recording", "Sound" and "Advanced".
- **Picture size:** in 0.1.2 Automatic records up to 1440 lines on a hardware encoder (1080 on the software encoder) and High and Custom up to 2160. From 1.0.0 Automatic, High and Custom keep the screen's own size on a hardware encoder, and AV1 goes up to 8192 pixels.
- **Crash recovery** (from 1.0.0) leaves the files of recordings made with 0.1.2 or earlier alone.

## Status per platform

**Windows 11, x64: tested on real hardware.** One laptop: Windows 11 build 26300, Ryzen 9 8945HS, Radeon 780M, RTX 4060 Laptop.

**Windows on ARM: runs on a hosted computer, never on a real one.** The release workflow builds it on an ARM computer, starts the package there and records with it.

**Linux, X11: tested in a virtual machine.** Ubuntu 24.04 with GNOME 46 on Xorg: screen, single window, one of two monitors (a split virtual screen), camera and system sound, started and stopped with the shortcut while another window had the focus; area capture, microphone and file copy to the clipboard in tests.

**Linux, Wayland (portal): tested in a virtual machine.** Ubuntu 24.04 with the mouse driven by a script. GNOME 46: screen and single window, camera, system sound, pause, stop from the app and from the desktop, cancel, camera unplugged, recovery after the app was killed. KDE Plasma 5.27: screen and single window, camera, stop from the desktop, a second recording.

**macOS 13 and later (Apple silicon, Intel): tested on hosted virtual Macs.** macOS 15 and 26 on Apple silicon, macOS 15 on Intel: screen, window, area, system sound, microphone, pause, shortcut, the floating camera bubble (with a synthetic camera), quitting and killing while recording, first start without the permission. No real camera, no Retina display; the frame rate could not be judged there.

Linux cameras were tested with two virtual V4L2 cameras (raw and MJPEG), not with a real one.

What has never run on real hardware, and how to help: [the tester's checklist](USER-TESTS.md).

## Feature checks

### Capture and camera

| Feature | Checked |
|---|---|
| **Capture, camera, sound, pause, shortcuts, MP4**<br>Since 0.1.2 | See [status per platform](#status-per-platform). |
| **Instant replay**<br>Since 1.0.0 | One Windows recording; shortcut and switch not driven end to end. |
| **Separate camera file**<br>Since 1.0.0 | Fake camera in tests; no real camera. |
| **Click zoom and pointer log**<br>Since 1.0.0 | Tests and a Windows run; zoom not checked by eye in a live recording. |
| **Camera noise reduction**<br>Not in Settings (code only) | Synthetic clips. |
| **Capture without a copy**<br>Since 1.0.0 | Windows laptop; Linux and macOS compile-checked and unit-tested only. |
| **Wayland: kept screen choice, shortcuts**<br>Since 1.0.0 | Unit tests; not run on a Wayland desktop. |
| **Window picker**<br>Since 1.1.0 | The app with synthetic windows, on a separate Windows desktop and on Linux with X11 (openbox); on a hosted Mac, without icons. |
| **Customize camera**<br>Since 1.1.0 | Interface tests; the app with a synthetic camera on Windows and on Linux with X11. |

### Sound

| Feature | Checked |
|---|---|
| **Even out my voice**<br>Since 1.2.0 | Offline, the same sound with and without it: phrases of a synthesised voice between -38 and -12 dB come out within 9 dB of each other instead of 24; a steady voice stays steady. One recording of a real voice. |
| **Separate sound tracks**<br>Since 1.0.0 | Windows; Linux (Opus) not run. |
| **Echo reduction**<br>Since 1.0.0 | Accepted by Windows; how much echo it removes was not measured. |
| **Muted and hidden things stay out**<br>Fixed in 1.0.0 | Tests on the finished file with a synthetic microphone, camera and windows; muting and hiding also by hand with a real microphone and webcam on Windows. |

### Cutting, files and sharing

| Feature | Checked |
|---|---|
| **Cut**<br>Since 1.0.0; exact and with handles in 1.2.0 | 108 cuts of 27 synthetic recordings by the AMD, NVIDIA and Windows software encoders: every frame is the same, bit for bit. The application under Xvfb. macOS by the test on the hosted Mac. AV1 starts at the next key frame, which the page says before the cut. |
| **Rename, delete, copy**<br>Since 1.0.0 | Unit tests with temporary files; clipboard with several files tested on Windows by the list it builds only, not pasted; macOS and Linux code compile-checked by reading only. |
| **Crash recovery**<br>Since 1.0.0 | Unit tests with temporary files. |
| **Smaller copy**<br>Since 1.0.0 | One Windows laptop, synthetic recordings. |

### Quality, encoding and packages

| Feature | Checked |
|---|---|
| **Quality, resolution, frame rate, Settings**<br>Since 0.1.2 | Windows laptop, tests. |
| **Linux AppImages**<br>Since 0.1.2 (first Linux release) | Virtual machines only. |
| **Not-enough-memory message**<br>Since 0.1.2 | Memory-capped tests. |
| **AV1**<br>Since 1.0.0 | One AMD laptop. |
| **Change information, file synced every 10 s**<br>Since 1.0.0 | Windows laptop, tests; Wayland and macOS not run on real hardware. |
| **Long-term references, camera-region quality**<br>Since 1.0.0 | Windows laptop (AMD, NVIDIA), WSL NVENC; synthetic content. |
| **Screen's own size**<br>Since 1.0.0 | Windows laptop, synthetic scenes. |
| **Takeover by another graphics chip**<br>Since 1.0.0 | One laptop (AMD display, NVIDIA beside it), with a failure made on purpose. |

### Window and settings

| Feature | Checked |
|---|---|
| **Redesigned window**<br>Since 1.0.0 | Windows 11. |
| **Settings in plain words**<br>Since 1.1.0 | Interface tests, pictures looked at. |

## Sound in Opus

Linux recordings have Opus sound. Tested 2026-12: Opus in MP4 decodes in Windows 11 Media Foundation (the latest run a Linux recording, 2026-12-23), in Edge, in macOS 26.7 AVFoundation (read to PCM on a CI runner with no audio device, not listened to) and in ffmpeg. Not tested: Windows 10, QuickTime or Safari playback, Firefox, VLC, mpv, phones. The published upload guides of X, LinkedIn and WhatsApp name only AAC, so those sites may not accept it (not tested: needs an account).

## Cut measurements

The first picture of a cut takes about 0.2 to 1 MB at 1080p. A cut took 0.4 to 2.4 seconds on the laptop, because everything from the last key frame up to the cut is decoded. The picture ends at the chosen end, the sound up to about 43 ms (two audio packets) before it, and it can begin up to 21 ms after the picture. The file holds no video or sound from before its start.

A cut of an AV1 recording starts at the first key frame after the chosen time: 5, 10 or 20 seconds apart while the picture changes, about 31 seconds on a still screen. The result says where.

## Other measurements behind the limitations

- Software encoder on Linux: a virtual machine with four processor threads recorded 1080p with a moving video at 30 frames per second. WSL2 on a loaded machine managed about 14 on a scrolling page.
- Noise suppression: OPR has none of its own (checked: with the same sound going in, words at -40 dB come out at -40 dB, and what carries speech, up to 8 kHz, changes by at most 0.5 dB).
- "Not enough memory to record" (Windows): in tests with a memory cap it appeared below about 116 MB; at 116 MB and above, recording worked normally (release notes of 0.1.2).
