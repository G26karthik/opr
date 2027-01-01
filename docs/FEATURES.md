<a href="README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="media/strip-dark.svg"><img src="media/strip-light.svg" width="176" alt="All OPR documentation"></picture></a>

# Features

What you can do with OPR 1.2.0. How far each part was really tried, and which version brought it: [what was tested where](TESTING.md).

**On this page:** [Record](#record) · [Afterwards](#afterwards) · [The file](#the-file) · [What differs between systems](#what-differs-between-systems) · [Settings](#settings-quality-resolution-frame-rate-and-sound) · [What is recorded](#what-is-recorded-and-where-it-goes)

## Record

<p align="center"><img src="media/ui/part-windows.png" width="420" alt="Choosing a window from pictures of the open windows"></p>

- **A screen, a window or an area.** Pick a window from pictures of your open windows; whatever pops up in front of it stays out of the video.
- **Your camera, if you like.** Round or another shape, with size, border, shadow and mirror. It can also go to a file of its own at the camera's own size.
- **Sound.** Microphone and computer sound, on one track or on separate ones. "Even out my voice", and echo reduction for speakers, are off until you turn them on.
- **While you record.** Pause and resume, global shortcuts, the last 30 seconds on demand (off until you turn it on), zoom on clicks and a pointer log (both off until you turn them on).
- **Kept out.** Sound while the microphone is muted and a camera hidden during the countdown stay out of the recording.

<p align="center"><img src="media/ui/part-camera.png" width="420" alt="The camera picture on the preview, with its shapes and size"></p>

## Afterwards

<p align="center"><img src="media/ui/part-cut.png" width="420" alt="The two handles and the times of a cut"></p>

- **Cut** with two handles, or type the times. An H.264 recording starts at the picture you chose, an AV1 one at the next key frame. Nothing is encoded again: the picture at the start is stored anew without loss, the others are copied. The sound can end up to 43 ms before the picture.
- **Rename, delete, copy the file.** This covers every part of a recording (`name (2).mp4`, ...) and the pointer log and camera file it made, never a look-alike file. A rename that would overwrite is refused.
- **Smaller copy** for sharing: at most 10, 25 or 50 MB.
- **After a crash** OPR finishes the recording at its next start. It writes about once a second and forces the file to the disk every ten, so a crash of OPR costs about the last second and a power cut up to about ten. It touches only the recording and the pointer log and camera file it listed when it started.

## The file

- MP4 with H.264 video and AAC sound (Opus on Linux).
- A still screen is not encoded again, so it costs very little.
- AV1 is a choice, off by default, when the graphics chip has a hardware AV1 encoder.
- On Windows, another graphics chip's encoder takes over when the display's one fails.
- Out of memory on Windows, OPR says so instead of closing.

## What differs between systems

| Where | What is different |
|---|---|
| Windows only | Zoom on clicks, smaller copies, echo reduction, AV1 |
| Wayland | Your desktop asks what to share, so there is no window or area choice; OPR keeps your choice. Shortcuts need a setting. No instant replay, pointer log or window picker |
| Linux | An exact cut needs Cisco's OpenH264 |
| AV1 recordings | Cut at key frames |

The rest is in [known limitations](KNOWN-LIMITATIONS.md).

## Settings: quality, resolution, frame rate and sound

In the groups "Recording" and "Sound"; the picture size is under "Advanced". Each choice is remembered. "Restore defaults" resets only quality, AV1, resolution, frame rate and sound quality.

| Setting | Choices, and what they do |
|---|---|
| **Quality** | **Automatic** (default, adapts to the computer), Compact, High, **Maximum**, Custom. Maximum is a fixed, low quantiser (16) at the screen's own size up to the encoder limit, with no bitrate cap and no quality drop under heavy motion; unchanged frames are still skipped. Not lossless; the largest files. |
| **Custom** | "Compression strength" 0 to 100%: quantiser = 16 + round(strength x 24 / 100), so 0% is 16, 50% is 28, 100% is 40. Higher is coarser. No file size is promised. On Windows without per-frame quantiser control the encoder's own quality scale is used, and below 16 it gives no finer picture. |
| **Resolution** | Automatic (follows the quality), Native, 2160p, 1440p, 1080p, 720p (the short side). Never enlarged. H.264 stops at 4096 pixels on the long side. Automatic, High and Custom keep the screen's own size on a hardware encoder; AV1 goes up to 8192 pixels. |
| **Frames per second** | 24, 30 or 60. 120 has not been measured as sustained on any computer here, and 4K at 120 is beyond H.264 levels. Still screens are not encoded again (variable frame rate). |
| **Sound quality** | Automatic (follows the quality: 96, 128, 160 or 192 kbit/s), or one of those four. |
| **Lossless** | Not offered ([why not](dev/research/lossless.md)). |

## What is recorded, and where it goes

- The screen, a window or an area that you choose.
- The camera picture, only when you turn the camera on.
- Your microphone, only when you turn it on.
- The system sound (what the computer plays), until you turn it off: it is on at first.

Files are written to your computer only: `Videos/OPR`. OPR has no account and does not upload anything. Sharing is up to you: send the file yourself.
The only network use is optional: on Linux, the download of Cisco's OpenH264 library, which happens only when you press Download
(a switch in Settings stops OPR from using it).
