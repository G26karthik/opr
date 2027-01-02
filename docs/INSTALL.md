<a href="README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="media/strip-dark.svg"><img src="media/strip-light.svg" width="176" alt="All OPR documentation"></picture></a>

# Install and first start

Download one file, check it, allow it once. This page describes version 1.2.1 ([which version brought what](TESTING.md#which-version-has-what)). The `dev` branch has no download.

**On this page:** [Check your download](#check-your-download) · [Windows](#windows-smartscreen) · [macOS](#macos-gatekeeper) · [Linux](#linux) · [Updating](#updating-from-an-older-version) · [Where recordings go](#where-recordings-go)

| Your system | Take from the [latest release](https://github.com/G26karthik/opr/releases/latest) | Then |
|---|---|---|
| Windows | `windows-x64.zip`, or `-arm64` | [Unzip, run, confirm once](#windows-smartscreen) |
| macOS | `macos-arm64.dmg`, or `-x64` for Intel | [Drag to Applications, allow it](#macos-gatekeeper) |
| Linux | `linux-x86_64.AppImage` or `-aarch64`; `.tar.xz` is smaller | [Make it executable](#linux) |

## Check your download

The downloads are not code-signed, so Windows and macOS warn you: they can't tell who made the file. Check it before you
allow it, and don't switch the protection off.

Each release has a `SHA256SUMS` file. Put it beside your download:

- Linux: `sha256sum -c --ignore-missing SHA256SUMS` has to say `OK`.
- macOS: `shasum -a 256 <file>`, and compare with the file's line.
- Windows PowerShell: `Get-FileHash <file>` (SHA-256), and compare with the file's line.

If they differ, don't open the file. A matching checksum says the file arrived as published; it comes from the same page
as the file. To check who built it, with the [GitHub CLI](https://cli.github.com/) signed in:
`gh attestation verify <file> --repo G26karthik/opr` says that this repository's release workflow made it (1.2.1 and later releases).
Neither is a code signature, and neither says that a program is harmless.

## Windows (SmartScreen)

Unzip the file and double-click `opr.exe`. There is no installer.

Windows shows "Windows protected your PC" (unknown publisher). After [checking the file](#check-your-download), click
**More info**, see that it names `opr.exe`, then **Run anyway**. The wording can differ between Windows versions. If
Smart App Control blocks the file instead, Windows has
[no way to allow one file](https://support.microsoft.com/en-us/windows/security/threat-malware-protection/smart-app-control-frequently-asked-questions);
don't turn it off for OPR. The Windows on ARM build (`-arm64`) starts and
records on a hosted computer; nobody has tried it on a real one. OPR needs Windows 10 version 1903 or later, and was tested on Windows 11 only.

## macOS (Gatekeeper)

The builds are not notarised by Apple: Apple has not checked them, so macOS blocks the first launch. [Check the file](#check-your-download)
first, then open the `.dmg` and drag OPR into Applications. OPR needs macOS 13 or later.

1. Open OPR once. macOS refuses to open it.
2. Open **System Settings > Privacy & Security**, scroll down to the message about OPR, and click
   **Open Anyway**. The button stays available for about an hour after the first attempt.
3. Enter your password, start OPR again and confirm once more.

This allows OPR and nothing else. Apple removed the older right-click > Open shortcut in macOS Sequoia, so use the settings page.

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
