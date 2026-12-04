# Edict (working title)

A batch rename utility for files and folders, with a desktop app and a
command line: templates, numbering, live preview, saved recipes, and
undo for every run.

> Status: in development (M2: desktop app). Not released yet.

## Layout

| Path | What |
|---|---|
| `crates/engine` | UI-free rename engine: templates, steps, recipes, planner, journal, undo, recovery |
| `crates/cli` | `edict` command-line tool |
| `crates/app` | `edict-app` desktop app (Slint) |
| `docs/` | recipe format and the generated template reference |
| `spikes/` | throwaway M0 experiments and their results |

## Building

Rust 1.100 (see `rust-toolchain.toml`). On Linux the app needs the
development packages for xkbcommon, fontconfig, wayland and udev.

```
cargo build --release            # engine, CLI and app
cargo test --workspace
cargo run -p edict-cli -- --help
cargo run -p edict-app
```

## Safety model

Nothing is renamed without an explicit apply. Every run is written to a
journal before anything changes; renames never replace existing files;
an interrupted run is detected at the next start and can be finished or
rolled back; every finished run can be undone (`edict undo` or the
History panel).

## Licence

GPL-3.0-or-later for the engine and the CLI. The desktop app links the
Slint toolkit, which is available under GPL-3.0-only (or a proprietary
licence), so the combined app binary is distributed under **GPL-3.0-only**.

Bundled assets: Inter font (SIL Open Font License 1.1,
`crates/app/ui/fonts/OFL.txt`) and Lucide icons (ISC,
`crates/app/ui/icons/LICENSE.txt`).
