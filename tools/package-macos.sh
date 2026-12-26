#!/bin/sh
# Builds dist/Edict-VERSION-macos-universal.dmg on a Mac: one Edict.app for
# Apple Silicon and Intel, with the edict command-line tool inside.
#
#   tools/package-macos.sh
#
# Needs rustup (https://rustup.rs) and the Xcode command line tools
# (xcode-select --install), and cargo-about for the licence notices
# (cargo install --features cli cargo-about). Signing:
#   EDICT_SIGN_ID        a "Developer ID Application: ..." identity from your
#                        keychain. Without it the app is signed ad hoc: it runs,
#                        but macOS asks once before opening it (see README).
#   EDICT_NOTARY_PROFILE a notarytool keychain profile (xcrun notarytool
#                        store-credentials); with EDICT_SIGN_ID the disk image
#                        is notarized and stapled, and opens without a warning.
set -eu
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] || { echo "run this on macOS" >&2; exit 1; }
PATH=$HOME/.cargo/bin:$PATH
command -v cargo-about >/dev/null || { echo "cargo-about is needed: cargo install --features cli cargo-about" >&2; exit 1; }

version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
targets="aarch64-apple-darwin x86_64-apple-darwin"
work=target/package/macos
app=$work/Edict.app
dmg=dist/Edict-$version-macos-universal.dmg

# Intel Macs from macOS 10.15 on; Apple Silicon starts at 11 anyway.
export MACOSX_DEPLOYMENT_TARGET=10.15
rustup target add $targets
for t in $targets; do
    cargo build --release --locked --target "$t" -p edict-app -p edict-cli
done

rm -rf "$work"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" dist
for bin in edict-app edict; do
    lipo -create -output "$app/Contents/MacOS/$bin" \
        "target/aarch64-apple-darwin/release/$bin" "target/x86_64-apple-darwin/release/$bin"
done

# The icon, from the PNGs tools/make-icons.sh renders.
set_dir=$work/edict.iconset
mkdir -p "$set_dir"
icons=crates/app/assets/icons
for s in 16 32 128 256 512; do
    cp "$icons/edict-$s.png" "$set_dir/icon_${s}x${s}.png"
    [ "$s" = 512 ] || cp "$icons/edict-$((s * 2)).png" "$set_dir/icon_${s}x${s}@2x.png"
done
iconutil -c icns -o "$app/Contents/Resources/edict.icns" "$set_dir"

# shellcheck disable=SC2086 # two targets, two arguments
tools/licences.sh "$PWD/$app/Contents/Resources/licences" $targets

cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Edict</string>
    <key>CFBundleDisplayName</key><string>Edict</string>
    <key>CFBundleIdentifier</key><string>io.github.moonwhaler.edict</string>
    <key>CFBundleExecutable</key><string>edict-app</string>
    <key>CFBundleIconFile</key><string>edict</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>CFBundleDevelopmentRegion</key><string>en</string>
    <key>CFBundleLocalizations</key><array><string>en</string><string>de</string><string>es</string><string>fr</string><string>hr</string><string>it</string><string>ja</string><string>pl</string><string>pt</string><string>ru</string></array>
    <key>LSApplicationCategoryType</key><string>public.app-category.utilities</string>
    <key>LSMinimumSystemVersion</key><string>$MACOSX_DEPLOYMENT_TARGET</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSHumanReadableCopyright</key><string>GPL-3.0-only</string>
</dict>
</plist>
EOF
plutil -lint "$app/Contents/Info.plist" >/dev/null

# Inner binaries first, then the bundle that seals them.
if [ -n "${EDICT_SIGN_ID:-}" ]; then
    sign() { codesign --force --options runtime --timestamp --sign "$EDICT_SIGN_ID" "$@"; }
else
    sign() { codesign --force --sign - "$@"; }
fi
sign "$app/Contents/MacOS/edict"
sign "$app"
codesign --verify --strict "$app"

stage=$work/dmg
mkdir -p "$stage"
cp -R "$app" "$stage/"
ln -s /Applications "$stage/Applications"
rm -f "$dmg"
hdiutil create -quiet -volname "Edict $version" -srcfolder "$stage" -format UDZO "$dmg"

if [ -n "${EDICT_SIGN_ID:-}" ]; then
    codesign --force --timestamp --sign "$EDICT_SIGN_ID" "$dmg"
    if [ -n "${EDICT_NOTARY_PROFILE:-}" ]; then
        xcrun notarytool submit "$dmg" --keychain-profile "$EDICT_NOTARY_PROFILE" --wait
        xcrun stapler staple "$dmg"
    fi
fi

(cd dist && shasum -a 256 "$(basename "$dmg")" > "$(basename "$dmg").sha256")
echo "wrote $dmg"
