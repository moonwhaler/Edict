#!/bin/sh
# Builds the release packages into dist/, after tools/check.sh passed.
#
#   tools/package.sh [linux] [appimage] [windows]    (all three without arguments)
#
# linux     edict-VERSION-linux-x86_64.tar.gz, built in an Ubuntu 22.04
#           container (podman) so the binaries need only glibc 2.35.
# appimage  Edict-VERSION-x86_64.AppImage from the same binaries. Needs
#           appimagetool on PATH or named by $APPIMAGETOOL.
# windows   edict-VERSION-windows-x86_64.zip. Needs rustup's cargo
#           ($CARGO_WINDOWS, default ~/.cargo/bin/cargo) with the
#           x86_64-pc-windows-gnu target, and mingw-w64-gcc.
#
# All need cargo-about for the licence notices (see tools/licences.sh).
set -eu
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
rust=$(sed -n 's/^channel = "\(.*\)"$/\1/p' rust-toolchain.toml)
work=target/package
mkdir -p dist "$work"
[ $# -gt 0 ] || set -- linux appimage windows
PATH=$PATH:$HOME/.cargo/bin
command -v cargo-about >/dev/null || { echo "cargo-about is needed: cargo install --features cli cargo-about" >&2; exit 1; }
tools/check.sh

linux_bins=target/linux-compat/release
build_linux() {
    [ -z "${linux_built:-}" ] || return 0
    podman build -q -t "edict-build:$rust" --build-arg "RUST_VERSION=$rust" packaging/linux >/dev/null
    podman run --rm -v "$PWD:/src:Z" -w /src -e CARGO_TARGET_DIR=target/linux-compat \
        -e CARGO_HOME=/src/target/linux-compat/cargo-home "edict-build:$rust" \
        cargo build --release --locked -p edict-app -p edict-cli
    linux_built=1
}

linux() {
    build_linux
    name=edict-$version-linux-x86_64
    rm -rf "${work:?}/$name"
    packaging/linux/stage.sh "$PWD/$linux_bins" "$PWD/$work/$name"
    install -Dm755 packaging/linux/install.sh "$work/$name/install.sh"
    install -Dm644 README.md "$work/$name/README.md"
    tar -C "$work" --owner=0 --group=0 -czf "dist/$name.tar.gz" "$name"
}

appimage() {
    build_linux
    tool=${APPIMAGETOOL:-appimagetool}
    dir=$work/Edict.AppDir
    rm -rf "$dir"
    packaging/linux/stage.sh "$PWD/$linux_bins" "$PWD/$dir/usr"
    cp crates/app/assets/edict.desktop crates/app/assets/logo.svg "$dir/"
    mv "$dir/logo.svg" "$dir/edict.svg"
    cp crates/app/assets/icons/edict-256.png "$dir/.DirIcon"
    printf '#!/bin/sh\nexec "$(dirname "$(readlink -f "$0")")/usr/bin/edict-app" "$@"\n' > "$dir/AppRun"
    chmod 755 "$dir/AppRun"
    ARCH=x86_64 "$tool" --appimage-extract-and-run -n "$dir" "dist/Edict-$version-x86_64.AppImage" >/dev/null
}

windows() {
    target=x86_64-pc-windows-gnu
    CARGO_TARGET_DIR=target/windows "${CARGO_WINDOWS:-$HOME/.cargo/bin/cargo}" build --release --locked \
        --target "$target" -p edict-app -p edict-cli
    bins=target/windows/$target/release
    name=edict-$version-windows-x86_64
    rm -rf "${work:?}/$name"
    mkdir -p "$work/$name/docs"
    cp "$bins/edict-app.exe" "$bins/edict.exe" README.md CHANGELOG.md "$work/$name/"
    cp docs/*.md "$work/$name/docs/"
    tools/licences.sh "$PWD/$work/$name/licences" "$target"
    rm -f "dist/$name.zip"
    (cd "$work" && zip -qr "$OLDPWD/dist/$name.zip" "$name")
}

for job in "$@"; do
    case $job in
        linux | appimage | windows) "$job" ;;
        *) echo "unknown package: $job" >&2; exit 2 ;;
    esac
done
(cd dist && rm -f SHA256SUMS && sha256sum -- * > SHA256SUMS)
ls -l dist
