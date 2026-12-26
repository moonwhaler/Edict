#!/bin/sh
# Installs Edict below PREFIX (default ~/.local), or removes it again:
#
#   ./install.sh [PREFIX]
#   ./install.sh --uninstall [PREFIX]
#
# Recipes, settings and the history stay when Edict is removed.
set -eu
uninstall=
if [ "${1:-}" = --uninstall ]; then
    uninstall=1
    shift
fi
prefix=${1:-$HOME/.local}

update_menu() {
    if command -v update-desktop-database >/dev/null; then
        update-desktop-database -q "$prefix/share/applications" || true
    fi
}

if [ -n "$uninstall" ]; then
    rm -f "$prefix/bin/edict-app" "$prefix/bin/edict" "$prefix/share/applications/edict.desktop" \
        "$prefix"/share/icons/hicolor/*/apps/edict.png "$prefix/share/icons/hicolor/scalable/apps/edict.svg"
    rm -rf "$prefix/share/doc/edict" "$prefix/share/licenses/edict"
    update_menu
    echo "Removed from $prefix."
    exit
fi

here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$prefix"
prefix=$(cd "$prefix" && pwd)
cp -R "$here/bin" "$here/share" "$prefix/"
# The app writes its menu entry with its full path, so the entry works also
# when $prefix/bin is not on PATH.
XDG_DATA_HOME=$prefix/share "$prefix/bin/edict-app" --install-desktop >/dev/null
update_menu
echo "Installed to $prefix. Edict is in the applications menu."
case :$PATH: in
    *":$prefix/bin:"*) ;;
    *) echo "To use the edict command in a terminal, add $prefix/bin to PATH." ;;
esac
