# Changelog

## 1.1.0 (2026-12-19)

Renaming and undo

- A file edited after it was copied to another drive is never deleted: a move
  removes the original only when it is unchanged, and an unfinished move never
  deletes the last remaining file.
- Undoing a copy keeps the copy when its original is gone.
- A changed value in a recipe's filter (a parameter or a lookup table) updates
  the list of files before anything is renamed.
- An interrupted run can be finished or rolled back also when its journal was
  cut off or the rollback itself was interrupted. Renaming is blocked until
  that is decided, and a recovery that fails is offered again.
- Ctrl+Z undoes only the last run made since the app was started; older runs
  are undone from the history.
- An undo or rollback lists what it could not put back, and why. A run or undo
  that skipped every file says that nothing was applied.
- Copies and moves to another drive can be undone again after a redo, and the
  list follows files moved to another drive.
- Cancelling a copy counts as cancelled, not as a failure.
- The preview reports targets taken by another name of the same file (hard
  link) or by a file on another drive.
- Numbering clashes with (2), (3) works for any number of files.
- Links are copied as links. Copies keep extended attributes and, on Windows,
  alternate data streams, work on drives that can't sync folders, and stay
  private while they are written.
- Windows: paths longer than 260 characters, and links to folders.
- Pipes, sockets and devices can be renamed and are never opened.
- Large lists: moving many files into new folders is planned in seconds
  (10,000 files took 20 seconds), and thousands of files with the same new name
  need little memory.

Recipes

- Saving matches steps by their content, so comments stay with their step, and
  unknown settings and links to recipe files are kept. A recipe with a setting
  this version doesn't know is shown and not run.
- Saved recipes contain only the settings that differ from their defaults,
  plus those already written in the file. Recipe files are replaced in one
  step and synced to disk.
- A condition or counter reset that can't be read blocks the recipe with a
  message. The `when` of a number step is checked against the original name.
- Companion files are numbered in the order of the list, and follow names with
  dots.
- The date step offers `2024_07_15` and `20240715_143005`, and "Insert value"
  shows all date formats.
- Lookup files next to a recipe are found right after it is saved.

Values from files

- A file that can't be read shows a problem instead of getting a fallback
  name.
- Video and document dates: times in UTC become local time, and the empty dates
  some recorders write (1904, 1970) count as missing. EPUB dates have no time
  of day.
- PDF title, author and page count come from the document itself, not from its
  bookmarks. Encrypted PDFs give no values, damaged ones don't stall the
  preview, and Ghostscript's placeholder "Untitled" is no title.
- Audio files with a missing or wrong extension give their tags.
- Titles with numeric entities or CDATA and EPUB files with single-quoted paths
  are read correctly.
- `video.resolution` is right for cropped and upright videos, and date and
  length for MP4 files with 64-bit headers.
- Photo dates and camera data are read faster from large JPEGs.

App

- The app speaks Spanish, French, Croatian, Italian, Japanese, Polish,
  Portuguese and Russian besides English and German. Japanese is shown with a
  font of the system.
- Buttons in the top bar show only their icon when the labels don't fit.
- Inspect shows an example's problem in the chosen language.
- "Copy of" and "(1)" clean-up also finds `- Copie`, `- copia`, `— копия`,
  `- コピー` and the like.
- Everything that can be clicked works from the keyboard: Tab reaches it, a
  ring shows it, Enter or Space presses it. The file list, dropdowns and
  calendar use the arrow keys, and controls have names for screen readers.
- "Rename" runs exactly the names on screen: it waits for the preview of the
  latest change and for recipe text that can be read.
- The page behind a dialog gets no keys.
- The Undo button in a message takes back the run the message is about.
- Ctrl+Z also takes back adding and removing files, Clear, the subfolder switch
  and parameter values. Undoing past a save marks the recipe as changed.
- The saved session is written right after each run. Files taken off the list
  stay off after a restart, names that are not valid Unicode are kept, and
  files added through a link or renamed before a crash stay in the list.
- The selection and the shown problem group follow renamed files.
- Saving or closing right after typing recipe text keeps what was typed; text
  with an error is never saved or discarded without a message.
- A filter that can't be applied shows the reason.
- Closing the window during a rename stops it and rolls it back, also while the
  recipe text has an error.
- Actions on selected files include the ones the list filter hides.
- "Open with" shows no file as left out because of the last session.
- Saving a recipe or the settings keeps the file's permissions.
- A message says when settings or the session can't be saved. A damaged file is
  kept as `.bad`.
- Rename by example works for every file of a long list, answers in the
  background, and treats a dot in the typed name as part of the name.
- List settings and custom date formats can be typed in full.
- Moving a step past the selected one keeps the selection, "Inspect this step"
  in a step's menu opens it, and the step editor shows the new folder when a
  step moves the file.
- A separator set to "Nothing" is shown as "Nothing".
- The "use spaces" remedy leaves tags in brackets alone, and the copy-mark
  remedy leaves years like "(2021)".
- The condition builder shows a condition as text when its rows would change
  the meaning. Options show values written by hand, and switching companions
  off keeps their settings.
- The Problems panel and adding or renaming many files are faster, and the
  window stays responsive while the history and file details load.

Command line

- `run --format json` prints one object with `version`, `plan`, `unreadable`
  and `result`; the rows are in `plan.rows`. A "duplicate target" problem has
  `first` and `others` instead of `with`.
- Ctrl+C during `undo` and `recover` stops safely; a second Ctrl+C quits while
  files are still being read.
- `history` shows runs that were undone in part.
- A given path that can't be read stops the run with exit code 1. A run or undo
  that skipped every file ends with exit code 5.
- A closed output pipe doesn't end a run halfway.
- Previews, `docs`, `tokens` and `recipe validate` create no data folder.

## 1.0.1 (2026-12-19)

- The empty window shows as many goal cards as fit, with "Show all" for the
  rest, so the recent folders stay in view.
- `tools/package-macos.sh` builds a universal macOS app and disk image on
  a Mac, signed ad hoc or with a Developer ID.
- README: logo, screenshots and install instructions per system.
- User guide: all keyboard shortcuts, the Cmd key on macOS, and what
  "best date" uses.

## 1.0.0 (2026-12-06)

First release.

- **Recipes** in three ways: goal cards, rename by example (learns numbers,
  counters and ids from one or two examples) and step by step, with groups
  of steps, conditions ("only for files where…") and a calendar for dates.
- **Steps** for templates, case, numbering, replacing, safe names, cutting,
  folders, taking names apart, and values from the files themselves.
- **Values from files**: music tags, photo data (EXIF, IPTC, XMP) with
  offline place names, video and document properties.
- **Preview first**: every new name is shown before anything happens;
  the Problems panel groups problems by cause and offers fixes.
- **Safety**: every run is journaled, interrupted runs are recovered,
  every run can be undone; files are never replaced or modified.
- **Inspect** mode traces one file through every step.
- Move or copy into new folders, companion files (RAW + JPEG, subtitles)
  that follow their main file, open a file or show it in its folder.
- `edict` command-line tool sharing the same engine and recipe files.
- English and German.

Packages for Linux (x86_64, glibc 2.35 or newer) and Windows 10 and 11
(x86_64).
