#!/usr/bin/env bash
# Copy the source tree (no build output) to a remote build host. Usage: sync-remote.sh user@host [dir]
set -euo pipefail
host=$1; dir=${2:-taglio-build}
cd "$(dirname "$0")/.."
tar --exclude=./target --exclude=./dist --exclude=./.git -cf - . | ssh -o BatchMode=yes "$host" "mkdir -p '$dir' && tar -xf - -C '$dir'"
