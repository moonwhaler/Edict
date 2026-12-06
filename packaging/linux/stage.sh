#!/bin/sh
# Lays out an installed Edict below DEST (bin/, share/), from the binaries in
# BIN_DIR. Used by tools/package.sh and the Arch PKGBUILD.
#
#   packaging/linux/stage.sh BIN_DIR DEST
set -eu
bins=$1 dest=$2
cd "$(dirname "$0")/../.."
install -Dm755 "$bins/edict-app" "$bins/edict" -t "$dest/bin"
install -Dm644 crates/app/assets/edict.desktop "$dest/share/applications/edict.desktop"
install -Dm644 crates/app/assets/logo.svg "$dest/share/icons/hicolor/scalable/apps/edict.svg"
for png in crates/app/assets/icons/edict-*.png; do
    size=${png##*-}; size=${size%.png}
    install -Dm644 "$png" "$dest/share/icons/hicolor/${size}x${size}/apps/edict.png"
done
install -Dm644 README.md CHANGELOG.md docs/*.md -t "$dest/share/doc/edict"
install -Dm644 LICENSE "$dest/share/licenses/edict/LICENSE"
install -Dm644 crates/app/ui/fonts/OFL.txt "$dest/share/licenses/edict/IBM-Plex-OFL.txt"
install -Dm644 crates/app/ui/icons/LICENSE.txt "$dest/share/licenses/edict/Lucide-ISC.txt"
