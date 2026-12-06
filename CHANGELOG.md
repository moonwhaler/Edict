# Changelog

## Unreleased

- `tools/package-macos.sh` builds a universal macOS app and disk image on
  a Mac, signed ad hoc or with a Developer ID.
- README: logo, screenshots and install instructions per system.
- User guide: missing keyboard shortcuts, the macOS Cmd key, a clearer
  "best date".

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

Tested on Linux. Windows: tests pass under Wine; not yet tried on real
Windows. macOS: compiles; not yet run.
