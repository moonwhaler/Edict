#!/bin/sh
# Writes the licence texts a package has to carry into DEST: Edict's own, those
# of the bundled fonts and icons, and THIRD-PARTY.txt with the notices of every
# crate linked into the programs for the given targets.
#
#   tools/licences.sh DEST TARGET...
#
# Needs cargo-about (Arch: cargo-about; else: cargo install --features cli cargo-about).
set -eu
dest=$1
shift
cd "$(dirname "$0")/.."
mkdir -p "$dest"
cp LICENSE "$dest/LICENSE"
cp crates/app/ui/fonts/OFL.txt "$dest/IBM-Plex-OFL.txt"
cp crates/app/ui/icons/LICENSE.txt "$dest/Lucide-ISC.txt"
for target in "$@"; do
    set -- "$@" --target "$target"
    shift
done
cargo about generate --workspace --locked --fail "$@" \
    --config packaging/about.toml --output-file "$dest/THIRD-PARTY.txt" packaging/notices.hbs
