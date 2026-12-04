# M0 spike results

Spikes are throwaway code in `spikes/slint-spikes` (Slint 1.19.1, winit
backend pinned, FemtoVG renderer). Build: `cd spikes/slint-spikes && cargo build --release`.

Slint 1.19 needs Rust 1.95, so the M2 app crate needs `rust-version = "1.95"`
(the engine stays at 1.89).

## S1: preview table with 100k rows: PASS (performance), scrolling to confirm by hand

Custom Rust `Model` behind a `ListView`; the model converts only the rows
the view asks for. A worker thread builds the data; only the swap
runs on the UI thread.

Measured 2026-12-04, Linux, KDE Plasma Wayland, `SPIKE_AUTO=1 ./target/release/s1_table`:

| Run | Worker builds 100k rows | UI-thread swap | Swap → frame finished |
|---|---|---|---|
| 1 | 19.3 ms | 2.27 ms | 5.1 ms |
| 2 | 24.5 ms | 2.73 ms | 6.2 ms |
| 3 | 16.6 ms | 2.32 ms | 5.9 ms |
| 4 | 11.4 ms | 2.30 ms | 5.8 ms |
| 5 | 11.2 ms | 2.37 ms | 5.9 ms |

Budget was < 50 ms on the UI thread. Most of the 2.3 ms is freeing the old
row vector; M2 can drop it on the worker instead.

Decision for M2: custom model over `ListView`, no `StandardTableView`. The
"windowed model" fallback is not needed.

Still to check by hand: scroll feel (wheel, touchpad, scrollbar drag) with
`./target/release/s1_table`.

## S2: OS file drop: X11, Windows, macOS supported; Wayland not supported natively

Found in winit 0.30.13's source: `WindowEvent::DroppedFile` / `HoveredFile`
are emitted only by the X11, Windows and macOS backends. The Wayland backend
does not emit them. The spike receives them through
`WinitWindowAccessor::on_winit_window_event`.

To check by hand (drag files from the file manager onto the window):

| Platform | Command | Result |
|---|---|---|
| Linux Wayland, native | `./target/release/s2_drop` | expected: no drop events |
| Linux Wayland via XWayland | `SLINT_BACKEND=winit-x11 ./target/release/s2_drop` | to check |
| Linux X11 | `./target/release/s2_drop` | to check |
| Windows | `s2_drop.exe` | to check |
| macOS | `./s2_drop` | to check |

Decision for M2 (per plan fallback): drag & drop on Windows, macOS and X11.
On Wayland, intake via picker, paste paths, CLI arguments / "Open with" and
context menus until winit/Slint supports Wayland drops; whether to offer
XWayland as an option depends on the row above (XWayland can blur with
fractional scaling).

## S3: template field: needs a hand check

Two variants side by side in `./target/release/s3_template`, coloured by the
engine's real template parser (literals grey, expressions blue, errors red):

- **A**: coloured spans behind a TextInput whose text is transparent.
- **B** (fallback): plain TextInput, coloured line beneath.

To check by hand:

1. Caret and selection line up with the coloured text in A while typing.
2. Light and dark theme.
3. Type past the field's width: A's mirror does not scroll with the input
   (Slint's TextInput exposes no scroll offset), so A is expected to break
   for overlong patterns.
4. IME pre-edit (dead keys, compose, CJK input): in A, the pre-edit text uses
   the input's text colour, which is transparent, so composition is expected
   to be invisible.

If 3 or 4 fail as expected, M2 uses B (the plan's fallback), possibly with A
only while the text fits and no composition is active.
