#!/bin/sh
# Installs Taglio for the current user, or for everyone with PREFIX=/usr/local (then run with sudo).
#   ./install.sh            install
#   ./install.sh --remove   remove the program; projects and settings stay
set -eu
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
prefix=${PREFIX:-$HOME/.local}
share=$prefix/share
files="$prefix/bin/taglio $prefix/bin/taglio-sim $share/applications/taglio.desktop $share/mime/packages/taglio.xml $share/icons/hicolor/256x256/apps/taglio.png"
if [ "${1:-}" = "--remove" ]; then
    for f in $files; do rm -f -- "$f"; done
else
    install -Dm755 "$here/taglio" "$prefix/bin/taglio"
    install -Dm755 "$here/taglio-sim" "$prefix/bin/taglio-sim"
    install -Dm644 "$here/taglio.desktop" "$share/applications/taglio.desktop"
    sed -i "s|^Exec=taglio|Exec=\"$prefix/bin/taglio\"|" "$share/applications/taglio.desktop"
    install -Dm644 "$here/taglio-mime.xml" "$share/mime/packages/taglio.xml"
    install -Dm644 "$here/taglio.png" "$share/icons/hicolor/256x256/apps/taglio.png"
fi
# Every desktop has these; small server or container systems may not.
if [ "${1:-}" != "--remove" ]; then
    PATH=$PATH:/sbin:/usr/sbin
    have=$(ldconfig -p 2>/dev/null || true)
    for l in libxkbcommon.so.0 libxkbcommon-x11.so.0 libX11.so.6 libwayland-client.so.0; do
        case $have in *"$l"*) ;; *) echo "Missing library: $l. Without it Taglio may not open its window (Debian, Ubuntu: libxkbcommon0 libxkbcommon-x11-0 libx11-6 libwayland-client0)." ;; esac
    done
fi
command -v update-desktop-database >/dev/null && update-desktop-database "$share/applications" || true
command -v update-mime-database >/dev/null && update-mime-database "$share/mime" || true
[ "${1:-}" = "--remove" ] || echo "Installed: $prefix/bin/taglio. For USB machines your user must be in the group dialout (Debian, Ubuntu, Fedora) or uucp (Arch)."
