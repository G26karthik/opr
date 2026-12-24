#!/bin/sh
# Builds the optional .tar.xz from one release binary: the AppImage's contents without the AppImage runtime, packed
# with xz instead of squashfs and zstd, so the download is smaller. Run on Linux:
#   sh packaging/linux/build-tarxz.sh <opr binary> <version> <x86_64|aarch64> <output dir>
#
# The host needs the same libraries as for the AppImage (see build-appimage.sh), libpipewire-0.3 above all.
# Unpack anywhere and run ./opr; share/ holds the desktop entry, AppStream metadata and icon for a system install.
set -eu
bin=$1 version=$2 arch=$3 out=$4
root=$(cd "$(dirname "$0")/../.." && pwd)
[ -f "$root/THIRD-PARTY-LICENSES.md" ] || { echo "THIRD-PARTY-LICENSES.md is missing: generate it as release.yml does (cargo about generate)" >&2; exit 1; }
work=$(mktemp -d)
name="opr-$version-linux-$arch"
dir="$work/$name"

install -Dm755 "$bin" "$dir/opr"
install -Dm644 "$root/packaging/linux/opr.desktop" "$dir/share/applications/dev.opr.recorder.desktop"
install -Dm644 "$root/packaging/linux/dev.opr.recorder.metainfo.xml" "$dir/share/metainfo/dev.opr.recorder.metainfo.xml"
python3 "$root/packaging/icon.py" "$root/crates/app/assets/icon.ico" "$work/png"
install -Dm644 "$work/png/256.png" "$dir/share/icons/hicolor/256x256/apps/dev.opr.recorder.png"
install -Dm644 -t "$dir" "$root/LICENSE-MIT" "$root/LICENSE-APACHE" "$root/THIRD-PARTY-LICENSES.md"

mkdir -p "$out"
# Sorted names, one owner and one time, so the same inputs give the same archive.
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime=@0 -C "$work" -cf - "$name" |
  xz -9e --threads=1 > "$out/OPR-$version-linux-$arch.tar.xz"
rm -rf "$work"
