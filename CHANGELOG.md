# Changelog

Notable changes per release. Releases are betas and the builds are not code-signed.

## Unreleased

- Smaller download: the Windows x64 zip falls from 5.56 to 3.45 MiB (local builds, same packaging). Slint linked
  about 3 MB of word-break data for Thai, Lao, Khmer, Burmese, Chinese and Japanese; OPR now builds a copy of the
  parley crate without it (vendor/parley). Text in those scripts wraps at spaces and, for Chinese and Japanese,
  between characters, instead of between dictionary words.
- Smaller Linux download: the x86_64 AppImage falls from 8.86 to about 6.4 MiB (local build, same packaging). With the
  parley change above, the screen-sharing portal library moved back one version (ashpd 0.13), so OPR links one D-Bus
  library instead of two.

## 0.1.3 (2026-12-21)

Details and measurements are in docs/PROGRESS.md and docs/BENCHMARKS.md.

- Recording: per-frame change information from every capture, so a still screen costs less; files are
  synced to disk every 10 seconds.
- Instant replay: save the last 30 seconds (off by default).
- Cut: a cut starts at the first key frame at or after the chosen time and the result screen shows the actual start, and it
  ends at the chosen end: no picture, sound or pointer event from after it is kept (the sound stops up to about 43 ms before). Earlier
  versions of this feature started at the key frame before it and hid the lead-in with an edit list, so the file still held up to
  30 seconds of the removed recording, and kept up to a second after the end on a still screen; neither shipped in a release.
- Optional separate camera file at the camera's own size (hiding the camera in the toolbar makes it black in that
  file too), camera noise reduction in the engine (off, not in Settings),
  click zoom that follows the pointer, and an optional pointer log.
- Windows: capture reads the system's capture surface without a copy; optional AV1 on supported GPUs;
  optional microphone echo reduction; long-term references and camera region quality on hardware H.264,
  and long-term references on AMD hardware AV1; stopping a window capture no longer waits forever on close;
  60 frames a second on AMD hardware H.264 holds when the processor is busy: low-latency mode, which made a
  720p60 test fall to 33 to 39, is now used on AMD only at 30 frames a second or less up to 2880x1800, where it
  held 30 under load with less than half the video engine time; at 60 it costs about 2 % of one thread and 7 MB.
- Linux: Wayland DMA-BUF capture straight into VA-API; NVENC long-term references; refuses NVIDIA
  drivers older than NVENC API 11.1 instead of failing later; opt-in global shortcuts through the portal.
- macOS: NV12 capture surfaces go to VideoToolbox without a copy; overlays are blended into one pooled copy;
  ScreenCaptureKit's dirty rectangles size the change and, on the BGRA path, limit conversion to the changed
  parts (unit and origin measured on a hosted Mac at scale 1).
- Linux: overlays stay on the Wayland DMA-BUF GPU path.
- AV1 records screens up to 8192 pixels wide; H.264 stays at 4096.
- Files: renaming, deleting and Copy file now cover every part of a recording that continues in several files,
  and only the files the recording made. Before, deleting could remove another recording's file with a look-alike name,
  rename could overwrite one, and a failed start deleted an existing pointer log or camera file. A new recording that
  needs a different name now ends in `-2`, not ` (2)`. The pointer log no longer overwrites an existing file.
- Recovery after a crash also repairs the separate camera file, but only the pointer log and camera file the recording listed
  when it started: look-alike files, and those of recordings from before 0.1.3, are left alone.
- Documentation: key frames are 5, 10 or 20 seconds apart by quality while the picture changes and about 31 seconds apart on
  a still screen; system sound is on by default, Restore defaults also resets AV1 and sound quality, and the
  default shortcuts are listed.
- Quality: Automatic records 4K screens at 200 % scaling with a coarser quantiser, measured at the
  size the picture is viewed at.

## 0.1.2 (2026-12-18)

- Linux AppImages (x86_64, aarch64): VA-API, then NVENC, then OpenH264 (system library, or Cisco's
  binary downloaded only when you press Download); sound in Opus.
- Quality presets (Automatic, Compact, High, Maximum, Custom), output resolution, frame rate and audio bitrate.
- Settings, About shows the capture and encoder the last recording used, and why it fell back to the processor.
- Windows: "not enough memory to record" instead of closing; handle leaks per recording fixed.
- Smaller program and faster start.

## 0.1.1

Never published; its changes are part of 0.1.2.

## 0.1.0 (2026-12-17)

First public beta, Windows and macOS.
