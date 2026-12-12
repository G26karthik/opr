#!/bin/sh
# Builds OPR.app and a .dmg from one release binary. Run on macOS:
#   sh packaging/macos/bundle.sh <opr binary> <version> <arm64|x64> <output dir>
# The app is signed ad hoc (no Apple Developer ID), so Gatekeeper asks once on first launch; see README.
set -eu
bin=$1 version=$2 arch=$3 out=$4
root=$(cd "$(dirname "$0")/../.." && pwd)
work=$(mktemp -d)
app="$work/stage/OPR.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin" "$app/Contents/MacOS/opr"
sed "s/__VERSION__/$version/g" "$root/packaging/macos/Info.plist" > "$app/Contents/Info.plist"
cp "$root/LICENSE-MIT" "$root/LICENSE-APACHE" "$root/THIRD-PARTY-LICENSES.md" "$app/Contents/Resources/"

# The Windows icon holds PNG entries from 16 to 256 px: they cover the iconset sizes of macOS at 1x and 2x.
python3 "$root/packaging/icon.py" "$root/crates/app/assets/icon.ico" "$work/png"
iconset="$work/AppIcon.iconset"
mkdir "$iconset"
cp "$work/png/16.png" "$iconset/icon_16x16.png"
cp "$work/png/32.png" "$iconset/icon_16x16@2x.png"
cp "$work/png/32.png" "$iconset/icon_32x32.png"
cp "$work/png/64.png" "$iconset/icon_32x32@2x.png"
cp "$work/png/128.png" "$iconset/icon_128x128.png"
cp "$work/png/256.png" "$iconset/icon_128x128@2x.png"
cp "$work/png/256.png" "$iconset/icon_256x256.png"
iconutil -c icns "$iconset" -o "$app/Contents/Resources/AppIcon.icns"

codesign --force --options runtime --entitlements "$root/packaging/macos/entitlements.plist" --sign - "$app"
codesign --verify --strict "$app"

ln -s /Applications "$work/stage/Applications"
mkdir -p "$out"
hdiutil create -volname "OPR $version" -srcfolder "$work/stage" -ov -format UDZO "$out/OPR-$version-macos-$arch.dmg"
rm -rf "$work"
