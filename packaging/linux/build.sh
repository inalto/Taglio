#!/bin/sh
# Makes dist/taglio-<version>-linux-<arch>.tar.gz. Build on the oldest system you want to support: the
# program needs at least the glibc of the build system.
set -eu
cd "$(dirname "$0")/../.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
name=taglio-$version-linux-$(uname -m)
cargo build --release --locked -p taglio-app -p taglio-device ${CARGO_ARGS:-}
bin=${CARGO_TARGET_DIR:-target}/release
rm -rf "dist/$name"
mkdir -p "dist/$name"
cp "$bin/taglio" "$bin/taglio-sim" "dist/$name/"
"$bin/taglio" --write-icon "dist/$name/taglio.png" 256
cp packaging/linux/taglio.desktop packaging/linux/taglio-mime.xml packaging/linux/install.sh "dist/$name/"
cp -r samples docs plugins LICENSE-MIT LICENSE-APACHE CHANGELOG.md "dist/$name/"
chmod 755 "dist/$name/install.sh"
tar -C dist -czf "dist/$name.tar.gz" "$name"
echo "dist/$name.tar.gz"
