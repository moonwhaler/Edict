<p align="center">
  <img src="docs/edict-60fps.webp" width="900" alt="Promo video: messy file names are cleaned up step by step in Edict, renamed with dates in front, and restored with Undo">
</p>

<p align="center">
  <img src="crates/app/assets/logo.svg" width="128" height="128" alt="">
</p>

<h1 align="center">Edict</h1>

<p align="center">
  <b>Rename many files at once, with a preview and undo.</b><br>
  Linux · Windows · macOS<br>
  English · Deutsch · Español · Français · Hrvatski · Italiano · 日本語 · Polski · Português · Русский
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/overview-dark.png">
    <img src="docs/screenshots/overview.png" width="900" alt="Edict: a list of holiday photos with their new names beside them, and the three-step recipe that makes them">
  </picture>
</p>

A batch rename utility for files and folders, with a desktop app and a
command line: templates, numbering, live preview, saved recipes, and
undo for every run. Music and photo libraries are first-class: values from
audio tags, photo data (EXIF, IPTC, XMP, offline place names), video and
document properties, content hashes, companion groups (RAW + JPG + XMP stay
together), conditions, lookup tables, and moving or copying into a folder
structure.

New here? Read the [user guide](docs/user-guide.md). Changes are listed in
the [changelog](CHANGELOG.md).

| Inspect: one file, step by step | Problems, grouped by cause, with fixes |
|---|---|
| <img src="docs/screenshots/inspect.png" alt="Inspect mode: one photo traced through each step, with what every step changes"> | <img src="docs/screenshots/problems.png" alt="The Problems panel: two photos would get the same name, with three fixes offered"> |

## Install

| System | Package |
|---|---|
| Linux (glibc 2.35 or newer: Ubuntu 22.04, Debian 12, Fedora 36 and later) | `edict-VERSION-linux-x86_64.tar.gz`: unpack, run `./install.sh` (installs to `~/.local`; `sudo ./install.sh /usr/local` for all users) |
| Arch Linux | `packaging/arch/PKGBUILD`: `makepkg -si` in that folder |
| Windows 10 and 11 | `edict-VERSION-windows-x86_64.zip`: unpack anywhere and start `edict-app.exe` (unsigned, so SmartScreen asks once) |
| macOS 10.15 or newer (Apple Silicon and Intel) | `Edict-VERSION-macos-universal.dmg`: open it and drag Edict to Applications. Without a Developer ID signature macOS blocks the first start: open System Settings → Privacy & Security and click "Open Anyway" (or run `xattr -dr com.apple.quarantine /Applications/Edict.app`). The command-line tool is at `/Applications/Edict.app/Contents/MacOS/edict` |

Packages are on the [releases page](https://github.com/moonwhaler/Edict/releases).

Linux needs fontconfig, freetype, xkbcommon and wayland (or the X11
libraries), which desktop systems have.

## Layout

| Path | What |
|---|---|
| `crates/engine` | UI-free rename engine: templates, conditions, steps, recipes, companions, planner, journal, undo, recovery |
| `crates/meta` | Metadata readers (audio tags, EXIF, IPTC, XMP, places, video, documents, hashes) with a cache and a parallel prefetch |
| `crates/cli` | `edict` command-line tool |
| `crates/app` | `edict-app` desktop app (Slint) |
| `docs/` | user guide, recipe format and the generated template reference |
| `packaging/` | Linux build container, install script, Arch PKGBUILD |
| `tools/` | icon rendering, translation check, `package.sh` and `package-macos.sh` for the release packages |

## Building

Rust 1.100 (see `rust-toolchain.toml`). On Linux the app needs the
development packages for xkbcommon, fontconfig, wayland and udev.

```
cargo build --release            # engine, CLI and app
cargo test --workspace
cargo run -p edict-cli -- --help
cargo run -p edict-app
```

The release packages come from `tools/package.sh` (see its header for what
each needs: podman for Linux, appimagetool, rustup's Windows target and
mingw-w64-gcc for Windows). They land in `dist/` with a `SHA256SUMS` file.
The macOS disk image is built on a Mac with `tools/package-macos.sh`
(rustup and the Xcode command line tools; its header explains signing and
notarization).

The README screenshots come from `crates/app/src/app/shots.rs`
(`EDICT_SHOTS=folder cargo test -p edict-app readme_shots -- --ignored`).

## Safety model

Nothing is renamed without an explicit apply. Every run is written to a
journal before anything changes; renames never replace existing files;
an interrupted run is detected at the next start and can be finished or
rolled back; every finished run can be undone (`edict undo` or the
History panel). File contents are never modified: copies are new files
(written under a temporary name, then renamed into place), a move to another
drive deletes the original only after the copy is durable, and undo deletes
a copy only while it is exactly as it was created and its original exists.

## Linux: window and launcher icon

On Wayland the compositor takes a window's icon from a desktop entry, not
from the window. A package installs one; for a binary you built or
unpacked yourself, run this once (and again if you move the binary):

```
edict-app --install-desktop      # writes ~/.local/share/applications/edict.desktop and the icon
edict-app --uninstall-desktop    # removes them again
```

## Licence

GPL-3.0-or-later for the engine and the CLI. The desktop app links the
Slint toolkit, which is available under GPL-3.0-only (or a proprietary
licence), so the combined app binary is distributed under **GPL-3.0-only**.

Bundled assets: IBM Plex Sans and IBM Plex Mono fonts (SIL Open Font License 1.1,
`crates/app/ui/fonts/OFL.txt`), Lucide icons (ISC,
`crates/app/ui/icons/LICENSE.txt`) and place names from GeoNames (CC BY 4.0,
`crates/meta/data/places.tsv`).
