# Linux: glibc floor and runtime dependencies

## Build

Release binaries are built on ubuntu-24.04 (PipeWire 1.0 headers, which the bindings need; 22.04 has 0.3.48)
but linked with `cargo zigbuild --target x86_64-unknown-linux-gnu.2.35`, so zig links against glibc 2.35 stubs.
The aarch64 job does the same on ubuntu-24.04-arm. No container, PPA or chroot is needed.

Needed: `RUSTFLAGS=-C link-arg=-Wl,--allow-shlib-undefined`. The host's libpipewire and libasound reference
`__isoc23_*@GLIBC_2.38`, which the 2.35 stubs lack; lld rejects that unless shared-library undefined symbols
are allowed. They resolve at run time from the user's own libc, which is where those libraries were built for.

Measured in WSL (Ubuntu 24.04, ziglang 0.17.1, cargo-zigbuild 0.25.0), x86_64:
- `objdump -T opr | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -1` = **GLIBC_2.35** (a 24.04 build needs 2.39).
- DT_NEEDED: libfontconfig.so.1, libpipewire-0.3.so.0, libasound.so.2, libm, libc, ld-linux. No libstdc++
  (zig's libc++ is static).
- Strings show `libdbus-1.so` (dlopen) besides those. Slint/winit also dlopen Wayland/X11/GL/xkbcommon libraries.
- Load test 2026-12-17: in an Ubuntu 22.04 root (`unshare -r chroot`, glibc 2.35-0ubuntu3, jammy's libpipewire
  0.3.48, libfontconfig1, libasound2) with `LD_BIND_NOW=1`, every library and symbol resolves and `main` runs
  up to the windowing backend (stops at "no DISPLAY", as on the host). Recording itself on 22.04 (PipeWire
  0.3.48 daemon, portal) and Debian 12, and the aarch64 build, are not tested.

The CI step fails the build if the maximum symbol version is above 2.35.

## Runtime dependencies for AppImage users

Required (not bundled; the binary links them): libpipewire-0.3-0, libfontconfig1, libasound2 (alsa).
Install on Debian/Ubuntu: `sudo apt install libpipewire-0.3-0 libfontconfig1 libasound2`.
Note: libpipewire-0.3-0 on Ubuntu 22.04 is 0.3.48; whether capture works with it is not verified.

Needed for capture:
- A running PipeWire (with WirePlumber) and xdg-desktop-portal plus a backend for the desktop
  (xdg-desktop-portal-gnome, -kde or -gtk; -wlr on wlroots compositors). Screen capture goes through the portal.
- Wayland or X11 session with the usual desktop libraries (libwayland-client, libxkbcommon, libX11/libxcb, libGL/libEGL).

Optional: libva2 plus the driver for the GPU (mesa-va-drivers, intel-media-va-driver, ...) for hardware H.264;
without it OpenH264 is used: a system `libopenh264.so.8`, or Cisco's copy that OPR downloads once when the user agrees (no library is built in).
libopus0 (`libopus.so.0`, on nearly every desktop) gives the recording sound; without it the recording has no sound. libdbus-1-3 (present on every desktop).

AppImage itself needs FUSE 2 (libfuse2; on Ubuntu 22.04+ `libfuse2`/`libfuse2t64`), or run with `--appimage-extract-and-run`.
