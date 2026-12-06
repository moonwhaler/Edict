#!/bin/sh
# Installs Edict below PREFIX (default ~/.local):  ./install.sh [PREFIX]
set -eu
here=$(cd "$(dirname "$0")" && pwd)
prefix=${1:-$HOME/.local}
mkdir -p "$prefix"
cp -R "$here/bin" "$here/share" "$prefix/"
if command -v update-desktop-database >/dev/null; then update-desktop-database -q "$prefix/share/applications" || true; fi
echo "Installed to $prefix. $prefix/bin must be on PATH for the menu entry to start Edict."
