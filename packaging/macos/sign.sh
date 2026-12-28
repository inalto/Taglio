#!/bin/sh
# Builds and signs the Mac package from an SSH terminal. macOS asks for the keychain password itself.
#   ssh -t user@mac 'cd taglio-build && sh packaging/macos/sign.sh [notary profile]'
set -eu
cd "$(dirname "$0")/../.."
PATH=$PATH:$HOME/.cargo/bin
security unlock-keychain "$HOME/Library/Keychains/login.keychain-db"
SIGN=${SIGN:-Developer ID Application} NOTARY=${1:-} sh packaging/macos/build.sh
codesign --verify --strict --verbose=2 dist/macos/Taglio.app
codesign -dvv dist/macos/Taglio.app 2>&1 | grep -i "authority\|timestamp"
