#!/bin/sh
# Renders the app icon in the sizes the installers need. Needs rsvg-convert.
set -eu
cd "$(dirname "$0")/../crates/app/assets"
mkdir -p icons
for size in 16 24 32 48 64 128 256 512; do
    rsvg-convert -w "$size" -h "$size" logo.svg -o "icons/edict-$size.png"
done
echo "wrote crates/app/assets/icons/edict-{16..512}.png"
