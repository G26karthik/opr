<a href="README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="media/strip-dark.svg"><img src="media/strip-light.svg" width="176" alt="All OPR documentation"></picture></a>

# Trying OPR: a checklist for testers, and how to report a bug

OPR needs people who try it on real computers. Most of OPR was tested on one Windows laptop,
in Linux virtual machines and on hosted Macs. The list below is what has **never** been run on
real hardware. Trying even one item and reporting the result helps; a clear "worked" is as useful
as a bug report.

**On this page:** [Before you start](#before-you-start) · [What to try](#what-to-try-never-verified-on-real-hardware) · [Reporting a bug](#reporting-a-bug)

## Before you start

1. Download the file for your system from the Releases page and check it against `SHA256SUMS`
   (`sha256sum -c SHA256SUMS` on Linux and macOS; on Windows PowerShell:
   `Get-FileHash .\OPR-*.zip -Algorithm SHA256` and compare with the file).
2. Follow the first-launch steps in [Install](INSTALL.md) (Windows SmartScreen, macOS Gatekeeper).
3. Make a one-minute recording of anything, play it back, and check picture and sound. That alone
   covers the first item of the list.

## What to try (never verified on real hardware)

1. Record with a **real webcam** (done on one Windows laptop so far): turn the camera on, move, speak.<br>*Report:* Camera listed? Picture smooth, right way up, not frozen? Microphone in sync with lips?
2. Record a **Retina / high-DPI** display (Mac) or a display scaled to 125–200% (Windows).<br>*Report:* Is the recording sharp? Right size? Is anything cut off or doubled?
3. Record with **two or more displays**, ideally with different scaling.<br>*Report:* Pick each display; record a window that spans both; does the file show all of it?
4. On a Mac, record something fast-moving for a minute.<br>*Report:* Does playback look like 30 pictures per second, or choppy? (Frame rate on Macs is unmeasured.)
5. macOS 13 or 14 (everything was tested on 15 and 26).<br>*Report:* Does it start, get the screen permission, record and save?
6. Linux on a **real computer** (not a VM), X11 and Wayland if you can.<br>*Report:* Screen, window and area; real webcam; system sound; the desktop's stop button on Wayland
7. Windows on ARM, or a machine with **Intel graphics**.<br>*Report:* Does it record at all? Which quality setting works?
8. An **HDR** display on Windows.<br>*Report:* Colours in the recording: washed out, too dark, or fine?
9. A slow or old computer: record 10 minutes of browsing.<br>*Report:* Dropped or duplicated pictures? Fan noise and processor use (Task Manager / Activity Monitor)? Does the file play to the end?
10. **Shut the computer down while recording**, restart, open OPR.<br>*Report:* Is the interrupted recording repaired and playable? (Only the repair after a killed process is tested.)
11. Unplug the camera or microphone mid-recording.<br>*Report:* Recording continues? Picture/sound recover when plugged back in?
12. Fill the disk nearly full, then record.<br>*Report:* Sensible error, and no corrupt older files?
13. Record a full hour.<br>*Report:* File size, and does playback seek to the middle and end correctly?

Change one thing at a time, and write down the quality setting (Compact / Automatic / High) and
the frame rate you used. Short recordings are fine except where a length is given.

## Reporting a bug

Open an [issue on the repository](https://github.com/G26karthik/opr/issues) with:

```text
OPR version:        (file name you downloaded, e.g. OPR-1.2.1-windows-x64.zip)
System:             (e.g. Windows 11 24H2, macOS 14.5, Ubuntu 24.04 GNOME/Wayland)
Computer:           (processor and graphics, if you know them)
What I did:         1. ... 2. ... 3. ...
What happened:
What I expected:
Recording settings: source (screen/window/area), quality, camera on/off, mic on/off, system sound on/off
The file:           plays / does not play / no file; its size; picture and sound present?
Again?              every time / sometimes / once
```

Checked on the maintainer's laptop on 2026-12-18 (see the [work log](dev/PROGRESS.md)): a 1 and 2 CPU limit and 10 s recordings (item 9, partly), and
simulated devices that vanish (item 11, not a real unplug). No item counts as verified.

Notes that save a round trip:

- Do not attach a recording that shows anything private. A screen recording of a plain desktop,
  a text editor and a moving window is the best test material.
- Say which player you checked the file in (browser, VLC, QuickTime, Windows Media Player).
- If OPR was killed, crashed or the machine shut down mid-recording, say so, and keep the file
  exactly as it was: start OPR once more (it repairs interrupted files at startup) and report
  whether the repaired file plays.
- "It worked" reports: please still send the first five lines. They are the only record of which
  real machines OPR runs on.
