#!/bin/sh
# Builds an AppImage from one release binary. Run on Linux with the appimagetool AppImage for the same
# architecture in APPIMAGETOOL:
#   APPIMAGETOOL=/path/appimagetool-x86_64.AppImage sh packaging/linux/build-appimage.sh <opr binary> <version> <x86_64|aarch64> <output dir>
#
# The release binary is linked by cargo-zigbuild for glibc 2.35 (Ubuntu 22.04, Debian 12); see docs/research/linux-glibc.md.
#
# Bundled: the opr binary, the desktop entry, the AppStream metadata and the icon.
# Deliberately not bundled, and taken from the host:
#   - libc, libm, libgcc_s, libstdc++: the glibc ABI must match the host kernel and distribution.
#   - libpipewire-0.3: the Wayland screen capture talks to the host's PipeWire through its portal, and a
#     copy from the build machine would not match the PipeWire of the host. Install the distribution's
#     package (libpipewire-0.3-0 on Debian and Ubuntu). The binary links it, so without it nothing starts.
#   - libasound, libfontconfig, libz, libX11, libxcb, libwayland-client, libxkbcommon, libGL, libEGL, libdrm, libgbm:
#     present on every desktop, and the AppImage excludelist of pkg2appimage names them as system libraries.
# No H.264 or AAC encoder is compiled in: OpenH264 (system library or Cisco's download, with the user's consent),
# libopus.so.0, libva and the NVENC library are loaded from the host at run time, and are optional.
set -eu
bin=$1 version=$2 arch=$3 out=$4
root=$(cd "$(dirname "$0")/../.." && pwd)
work=$(mktemp -d)
appdir="$work/OPR.AppDir"

install -Dm755 "$bin" "$appdir/usr/bin/opr"
install -Dm644 "$root/packaging/linux/opr.desktop" "$appdir/usr/share/applications/dev.opr.recorder.desktop"
install -Dm644 "$root/packaging/linux/dev.opr.recorder.metainfo.xml" "$appdir/usr/share/metainfo/dev.opr.recorder.metainfo.xml"
python3 "$root/packaging/icon.py" "$root/crates/app/assets/icon.ico" "$work/png"
install -Dm644 "$work/png/256.png" "$appdir/usr/share/icons/hicolor/256x256/apps/dev.opr.recorder.png"
install -Dm644 -t "$appdir/usr/share/doc/opr" "$root/LICENSE-MIT" "$root/LICENSE-APACHE" "$root/THIRD-PARTY-LICENSES.md"
# appimagetool expects the desktop entry and icon next to AppRun, under the names Icon= and Exec= refer to.
ln -s usr/share/applications/dev.opr.recorder.desktop "$appdir/dev.opr.recorder.desktop"
ln -s usr/share/icons/hicolor/256x256/apps/dev.opr.recorder.png "$appdir/dev.opr.recorder.png"
cat > "$appdir/AppRun" <<'EOF'
#!/bin/sh
exec "$(dirname "$(readlink -f "$0")")/usr/bin/opr" "$@"
EOF
chmod +x "$appdir/AppRun"

mkdir -p "$out"
# --appimage-extract-and-run: appimagetool itself runs without FUSE, which CI runners lack.
# zstd level 19 and 512K blocks: 307,200 B smaller for x86_64 than 128K blocks, start-up about the same
# (+22 ms in the worst run); 1M blocks save 119K more but started 40 to 55 ms later. The runtime mounts only zlib and zstd, not xz.
# docs/research/appimage-size.md.
ARCH=$arch "$APPIMAGETOOL" --appimage-extract-and-run --mksquashfs-opt=-Xcompression-level --mksquashfs-opt=19 \
  --mksquashfs-opt=-b --mksquashfs-opt=512K \
  "$appdir" "$out/OPR-$version-linux-$arch.AppImage"
rm -rf "$work"
