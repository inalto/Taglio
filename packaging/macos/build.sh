#!/bin/sh
# Makes dist/Taglio-<version>-macos-<arch>.dmg.
#   SIGN="Developer ID Application: …" packaging/macos/build.sh
# Without SIGN the program is signed ad hoc: it runs here, but on other Macs the user must allow it under
# System Settings > Privacy & Security. SIGN="Developer ID Application" is enough if there is only one.
# NOTARY=<profile> also sends it to Apple and staples the answer. Make the profile once with
#   xcrun notarytool store-credentials <profile>
# Over SSH the keychain is locked; use packaging/macos/sign.sh, which asks for its password.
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
cp -r samples docs plugins LICENSE-MIT LICENSE-APACHE "$app/Contents/Resources/"
if [ -n "${SIGN:-}" ]; then
    codesign --force --options runtime --timestamp --sign "$SIGN" "$app/Contents/MacOS/taglio-sim"
    codesign --force --options runtime --timestamp --entitlements packaging/macos/entitlements.plist --sign "$SIGN" "$app"
else
    codesign --force --sign - "$app/Contents/MacOS/taglio-sim"
    codesign --force --sign - "$app"
fi
codesign --verify --deep --strict "$app"
ln -s /Applications "$stage/Applications"
dmg=dist/Taglio-$version-macos-$(uname -m).dmg
rm -f "$dmg"
hdiutil create -quiet -volname Taglio -srcfolder "$stage" -format UDZO "$dmg"
if [ -n "${SIGN:-}" ]; then
    codesign --force --timestamp --sign "$SIGN" "$dmg"
fi
if [ -n "${SIGN:-}" ] && [ -n "${NOTARY:-}" ]; then
    xcrun notarytool submit "$dmg" --keychain-profile "$NOTARY" --wait
    xcrun stapler staple "$dmg"
    spctl --assess --type open --context context:primary-signature --verbose "$dmg"
fi
echo "$dmg"
