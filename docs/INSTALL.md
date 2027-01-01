<a href="README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="media/strip-dark.svg"><img src="media/strip-light.svg" width="176" alt="All OPR documentation"></picture></a>

# Install and first start

Download one file, check it, confirm the first start. This page describes version 1.2.1 ([which version brought what](TESTING.md#which-version-has-what)). The `dev` branch has no download.

**On this page:** [Check your download](#check-your-download) · [Windows](#windows-smartscreen) · [macOS](#macos-gatekeeper) · [Linux](#linux) · [Updating](#updating-from-an-older-version) · [Where recordings go](#where-recordings-go)

| Your system | Take from the [latest release](https://github.com/G26karthik/opr/releases/latest) | Then |
|---|---|---|
| Windows | `windows-x64.zip`, or `-arm64` | [Unzip, run, confirm once](#windows-smartscreen) |
| macOS | `macos-arm64.dmg`, or `-x64` for Intel | [Drag to Applications, allow it](#macos-gatekeeper) |
| Linux | `linux-x86_64.AppImage` or `-aarch64`; `.tar.xz` is smaller | [Make it executable](#linux) |

## Check your download

Each release has a `SHA256SUMS` file. Check your download against it:

- Linux: `sha256sum <file>`. macOS: `shasum -a 256 <file>`. Windows PowerShell: `Get-FileHash <file> -Algorithm SHA256`.
- Compare the result with the line for your file in `SHA256SUMS`.

## Windows (SmartScreen)

Unzip the file and double-click `opr.exe`. There is no installer.

The builds are not code-signed, so Windows shows "Windows protected your PC". Click **More info**, then
**Run anyway**. The wording can differ between Windows versions. The Windows on ARM build (`-arm64`) starts and
records on a hosted computer; nobody has tried it on a real one. OPR needs Windows 10 version 1903 or later, and was tested on Windows 11 only.

## macOS (Gatekeeper)

Open the `.dmg` and drag OPR into Applications. The builds are not notarised by Apple, so macOS blocks the first launch. OPR needs macOS 13 or later.

1. Open OPR once. macOS refuses to open it.
2. Open **System Settings > Privacy & Security**, scroll down to the message about OPR, and click
   **Open Anyway**. The button stays available for about an hour after the first attempt.
3. Enter your password, start OPR again and confirm once more.

Apple removed the older right-click > Open shortcut in macOS Sequoia, so use the settings page.
If you are comfortable in Terminal, `xattr -dr com.apple.quarantine /Applications/OPR.app` does the same.

Then allow **Screen Recording** when macOS asks. macOS asks for the camera and microphone the first time OPR uses them.
A new version of OPR has to be allowed again, because the builds have no Apple developer certificate.

## Linux

Run `chmod +x OPR-*.AppImage`, then start the file.

The AppImage needs glibc 2.35 or later: Ubuntu 22.04, Debian 12, Fedora 36 and newer. It started on Ubuntu 24.04 without
extra packages (`fuse3`, part of the desktop, is enough). Without FUSE, run it with
`./OPR-...AppImage --appimage-extract-and-run`.

There is also a smaller `OPR-<version>-linux-<arch>.tar.xz` with the same program, licences, desktop entry
and icon, without the AppImage runtime: `tar -xJf OPR-*.tar.xz`, then run `./opr` in the new folder. It needs the same
libraries as the AppImage. The AppImage stays the main Linux download.

OPR links `libpipewire-0.3`, `libasound` and `fontconfig`, which desktop distributions install; the AppImage
does not start without them. On Wayland the desktop asks you to choose what to share, and the Window and Area tabs are not offered. OPR
keeps that choice for later runs (pick "Choose again in the system dialog" to change it).

Video is encoded with VA-API (Intel, AMD), then NVENC (NVIDIA), then OpenH264. See
[known limitations](KNOWN-LIMITATIONS.md) for the OpenH264 download and for sound in Opus.

## Updating from an older version

OPR does not look for updates by itself. Versions from 1.0.0 on have three privacy fixes, so please replace 0.1.0 and 0.1.2.
Finish your recording and quit OPR first. Settings and recordings stay where they are.

- Windows: unzip the new file and use its `opr.exe` instead of the old one.
- macOS: drag the new OPR into Applications and replace the old one, then allow it again as described above.
- Linux: use the new AppImage (or the unpacked `.tar.xz`) instead of the old file.

Settings, About shows the version that is running.

## Where recordings go

The `OPR` folder inside your Videos folder.
