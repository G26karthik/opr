# Changelog

Notable changes per release. The builds are not code-signed. 0.1.x were betas; 0.1.1, 0.1.3 and 0.1.4 were never published,
so everything under 1.0.0 and 0.1.3 is new to users of 0.1.2.

## Unreleased

- A recording no longer loses sound from one source while OPR is held up by another, as when system sound is opened again after
  headphones were plugged in.
- Linux: after the computer stalls, sound is no longer placed late or skipped while it catches up.

## 1.2.1 (2027-01-02)

Repairs for Linux. On Windows and macOS OPR works as in 1.2.0.

- Security, Linux: two libraries with known weaknesses are replaced (zbus 5.19.3 and zvariant 5.15.2; RUSTSEC-2026-0724, RUSTSEC-2026-0740,
  RUSTSEC-2026-0741, RUSTSEC-2026-0752). Another program on the same computer could cut OPR off from the desktop's services, freeze its
  answers to them, close it or use up its memory.
- Linux: if that connection is lost for another reason, a Wayland recording ends, is saved and says why, and the next recording needs no
  restart of OPR. OPR asks for its shortcuts again (three tries in about ten seconds, then it says they are gone) and, while recording, for the
  screen to stay on. Stopping waits at most two seconds for a desktop that doesn't answer.
- A small library that its author had withdrawn is replaced (field-offset 0.3.8).

## 1.2.0 (2026-12-28)

- Cut starts at exactly the time you ask for (H.264; on Linux with Cisco's OpenH264). Before, it moved to the next key frame, on a still screen
  up to half a minute later. Every picture after the start comes out bit for bit as recorded, and still nothing from before the cut is in the
  file. An AV1 recording can only be cut at key frames, and the page now says so before you save.
- Cut shows what it does: two handles on the length of the recording, and the picture at the one you move. The times can still be typed.
- The page of a finished recording shows the recording itself, not the last preview.
- "Even out my voice" (Settings, Sound; off until you turn it on): quiet speech is made louder and loud speech softer, from phrase to phrase,
  and the noise of the room is never turned up past -50 dB. The level meter already learns the voice before a recording starts.
- Fixed: after a very short pause the first frame could come too early.
- Linux without a hardware encoder: recordings are 12 to 28 % smaller at the same quality.

## 1.1.1 (2026-12-25)

One fix, for new recordings made with NVIDIA's encoder. Everything else is as in 1.1.0.

- Fixed: players and tools that decode with Cisco's OpenH264 stopped after a few frames of such a recording. NVIDIA's encoder leaves out a
  statement about long-term pictures that the H.264 standard asks for; OPR now adds it. The compressed pictures stay the same, bit for bit.
- Recordings made with 1.0.0 or 1.1.0 are not repaired. They are complete: FFmpeg and Windows' own decoder read them to the end.

## 1.1.0 (2026-12-25)

Easier to use; recordings are made as in 1.0.0. If you still use 0.1.0 or 0.1.2, please update: the privacy fixes of 1.0.0 are in this
version too ([security advisory](https://github.com/G26karthik/opr/security/advisories/GHSA-q3wg-fh2v-hhv8)).

- "Customize camera" under the preview opens the camera's shapes, size, border, shadow and mirroring; a hint shown once says that
  the camera can be clicked, dragged and scrolled. The same choices are in Settings, Camera.
- Fixed: the first click or drag on the camera in the preview did nothing, and a shortcut in Settings took two clicks to change.
- Choosing a window shows a picture, the icon and the name of each open window (Windows, Linux with X11, macOS without
  icons). The pictures show one window each, are kept in memory only and are gone when the choice is made. A window that is
  minimised, does not answer or refuses pictures shows its icon. Wayland keeps the desktop's own dialog.
- Settings in plain words, in groups, with what few people need under "Advanced".
- Camera: an optional soft shadow, sliders for the size and for which part of the camera picture shows, and the same distance to the
  edges whether the camera is dragged into a corner or put there in Settings.

## 1.0.0 (2026-12-24)

Privacy fixes, recommended for everyone who uses the microphone's mute button or records windows on Linux:

- Nothing said while the microphone is muted is recorded any more. In all earlier versions about the last fifth of a second
  before it was switched on again came along. For a tenth of a second after switching it on (a fifth on Linux) sound
  is still left out, because some devices report it late.
- A camera hidden during the countdown is in no picture of the recording. Until now it was recorded although OPR showed it as
  hidden.
- Linux, X11: recording a window records that window alone. Until now everything that lay over it was in the recording too.
  Menus and dialogs that are windows of their own are therefore no longer in it either.

These affect 0.1.0 and 0.1.2, the two versions published before this one (the Linux one 0.1.2, the first with Linux files). Nothing
was sent anywhere: the sound and pictures are only in the recordings on your computer, and wherever you shared them. What to check in older recordings is in the
[security advisory](https://github.com/G26karthik/opr/security/advisories).

New and better:

- Windows: a video with 60 pictures a second recorded at 30 frames moves evenly; every second picture is taken.
- Windows: the result page can save a smaller copy of at most 10, 25 or 50 MB for sharing. The recording stays as
  it is (docs/dev/research/smaller-copy.md). Making one takes about 200 MB of memory; fast video at 10 MB is small and coarse.
- 60 frames a second: a camera picture no longer takes the place of a screen picture, pictures that Windows delivers in pairs
  are both kept, and the software encoder has a thread of its own (up to 12 MB more memory there).
- Sound and picture: camera pictures carry the time they were taken, and all sound is written later by one value per
  recording that evens out the lag of screen and camera. With a slow camera, clicks can trail the screen by up to about 90 ms.
- A separate camera file needs far less memory on AMD graphics (278 -> 155 MB peak, 135 -> 35 MB after Stop).
- Every recording that still needs repair is remembered, also after a second crash, a new recording or a new name; repair no
  longer cuts off footage after a damaged part; a failed final write still shows the files.
- A graphics driver that hangs no longer ends the video: it goes on in a new file.
- Windows: when the display's graphics chip cannot encode, or fails twice in quick succession, another chip's hardware
  encoder takes over before the processor does (on a laptop with an NVIDIA chip beside the display's chip: NVENC).
- Linux and macOS: a recording pauses when the computer sleeps, and a second copy of OPR does not start.
- A still screen wakes the processor about 40 to 50 % less often on Windows.
- Linux AppImage: about 0.2 MB smaller (the interface is compiled for size, recording is not).

Planned for 0.1.4 and part of this release:

- Window recording no longer fails on the first press: the Record button says "Finding windows..." until the list
  is there, no window is chosen for you, and Record opens the picker while none is chosen. The window you picked is
  picked again after a restart if exactly one open window has that program and title (both are kept in
  settings.json).
- The camera, microphone and sound buttons say "on" or "off".
- Smaller download: the Windows x64 zip falls from 5.56 to 3.45 MiB (local builds, same packaging). Slint linked
  about 3 MB of word-break data for Thai, Lao, Khmer, Burmese, Chinese and Japanese; OPR now builds a copy of the
  parley crate without it (vendor/parley). Text in those scripts wraps at spaces and, for Chinese and Japanese,
  between characters, instead of between dictionary words.
- Smaller Linux download: the x86_64 AppImage falls from 8.86 to about 6.4 MiB (local build, same packaging). With the
  parley change above, the screen-sharing portal library moved back one version (ashpd 0.13), so OPR links one D-Bus
  library instead of two.
- Faster start on Windows: the AV1 check no longer runs on the window's thread, and an H.264 recording (the default)
  no longer waits for it. One laptop, warm, medians: first visible window 281 -> 90 ms against v0.1.3; Record to first
  picture 205 -> 157 ms.
- A chosen window that has closed is no longer replaced by another one: OPR asks for a new choice. A screen recording
  whose display has been disconnected asks too, instead of recording a different screen on the same press. A camera
  that is switched on but not open yet holds the start back.
- A pointer log or camera file that another program creates under the recording's name is never renamed, deleted or
  repaired: OPR lists each file once it has created it.
- A cut or a crash repair that finishes while a new recording runs no longer opens the main window over it; cuts and
  saved replays get their name only when they are complete, so quitting half way leaves no broken file under it.
- Opening the camera list no longer restarts a working camera (which could switch it off when the device was busy);
  the microphone meter is no longer reopened on every screen change; a cancelled area pick no longer opens its selector.
- Less recording memory on Windows: the compositor starts from a one-pixel screen, makes its full-size picture only
  when scaling or zoom needs it, blends the camera straight into the encoder's planes, scales a YUY2 camera picture
  without a full-size copy and makes each GPU shader the first time it is needed. Measured with a synthetic window and
  camera on one AMD laptop (1080p60, H.264): peak 126-128 -> about 91 MB without a camera, 127-131 -> about 97 MB with
  one; the first recording after an install or update, when the graphics driver compiles the shaders, about 106 MB
  with a camera. The packaged app, recording a synthetic 1920x1080 window at 30 frames a second without camera or
  sound: peak 125-129.5 MB in v0.1.3, 91-94 MB now. NVIDIA and Intel were not measured.
- After a recording the app gives the graphics driver's internal buffers back: on the AMD laptop the app went from
  58-64 MB to 22-25 MB between recordings.
- Recording start: the shaders ship compiled, so starting a recording no longer compiles them (about 70 ms of
  processor time) or loads the HLSL compiler library.
- Camera: the camera keeps one quality, 2 quantiser steps coarser than the screen's base, in every frame. On NVIDIA the
  camera region used to be coded 2 steps finer than the base whenever only the camera changed, which cost bytes. A
  60 s synthetic presenter clip on an RTX 4060: 16.8 -> 9.4 MB, camera PSNR 41.6 -> 40.0 dB and far steadier; on AMD
  (no region quality) 9.4 -> 8.1 MB against no adjustment. In a dim, noisy camera picture the loss against before is larger. Frames where only the camera changes now have a bitrate
  bound of their own (a large noisy bubble had reached twice the cap). Drawing the camera bubble takes about half the
  processor time, with the same pixels.
- Audio: a microphone recorded alone uses the speech rate on Linux (Opus 48 kbit/s); a wrong-size Opus block is
  reported as an error instead of closing the app.
- The microphone meter and camera preview stop while the window is minimised.
- Settings, Back returns to the page Settings was opened from; a cut whose end is not after its start is refused with
  what to change; error messages say what to do next.
- Windows N editions without the Media Feature Pack: OPR starts and explains what is missing instead of closing
  (tested on a simulated N edition only).
- Windows: opr.exe carries its version, so Explorer and Task Manager show it.
- Linux: MJPEG webcam pictures without Huffman tables decode (zune-jpeg 0.5.17), and twice as fast.
- Camera colours follow the matrix and range the camera declares (BT.601 by default); a chosen window's preview shows
  only that window; the first frames after Resume keep the frame interval.
- Record says what it waits for: "Finding windows..." while the window list loads and "Starting the camera..." while a
  camera that is switched on opens, instead of a press that fails.

## 0.1.3 (2026-12-21)

Details and measurements are in docs/dev/PROGRESS.md and docs/BENCHMARKS.md.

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
