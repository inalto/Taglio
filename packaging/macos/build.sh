#!/bin/sh
# Makes dist/Taglio-<version>-macos-<arch>.dmg.
#   SIGN="Developer ID Application: …" packaging/macos/build.sh
# Without SIGN the program is signed ad hoc: it runs here, but on other Macs the user must allow it under
# System Settings > Privacy & Security. To publish it, sign it and run `xcrun notarytool submit … --wait`
# and `xcrun stapler staple …` with your own Apple account.
set -eu
cd "$(dirname "$0")/../.."
export MACOSX_DEPLOYMENT_TARGET=11.0
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
cargo build --release --locked -p taglio-app -p taglio-device ${CARGO_ARGS:-}
bin=${CARGO_TARGET_DIR:-target}/release
stage=dist/macos
app=$stage/Taglio.app
rm -rf "$stage"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$stage/icon.iconset"
cp "$bin/taglio" "$bin/taglio-sim" "$app/Contents/MacOS/"
sed "s/@VERSION@/$version/" packaging/macos/Info.plist > "$app/Contents/Info.plist"
for s in 16 32 128 256 512; do
    "$bin/taglio" --write-icon "$stage/icon.iconset/icon_${s}x${s}.png" $s
    "$bin/taglio" --write-icon "$stage/icon.iconset/icon_${s}x${s}@2x.png" $((s * 2))
done
iconutil -c icns -o "$app/Contents/Resources/taglio.icns" "$stage/icon.iconset"
rm -r "$stage/icon.iconset"
cp -r samples docs LICENSE-MIT LICENSE-APACHE "$app/Contents/Resources/"
if [ -n "${SIGN:-}" ]; then
    codesign --force --options runtime --timestamp --sign "$SIGN" "$app/Contents/MacOS/taglio-sim" "$app"
else
    codesign --force --sign - "$app/Contents/MacOS/taglio-sim"
    codesign --force --sign - "$app"
fi
codesign --verify --deep --strict "$app"
ln -s /Applications "$stage/Applications"
dmg=dist/Taglio-$version-macos-$(uname -m).dmg
rm -f "$dmg"
hdiutil create -quiet -volname Taglio -srcfolder "$stage" -format UDZO "$dmg"
echo "$dmg"
