# Recipe format

A recipe is a TOML file describing how names are transformed. Recipes are
plain text: share one by sending the file, keep them in git, edit them by hand.
The app and the command line read the same files. Template syntax, every
token and filter, and the condition syntax are listed in
[reference.md](reference.md) (generated from the code).

```toml
schema = 1
name = "Photos by date"
description = "Optional text shown in the recipe library"
tags = ["photos"]

[companions]            # RAW + JPG + XMP move together

[filter]
extensions = ["jpg", "cr3", "heic"]
when = "exists(exif.date)"

[output]
mode = "move"
to = "{$library}"

[[param]]
id = "library"
prompt = "Photo library folder"

[[step]]
type = "template"
scope = "path"
pattern = "{exif.date:%Y}/{exif.date:%Y-%m-%d} {n:03}"

[[counter]]
reset_on = "{exif.date:%Y-%m-%d}"
pad = 3
```

## Top-level keys

| Key | Required | Meaning |
|---|---|---|
| `schema` | yes | Format version. This version reads `1`. |
| `name` | yes | Display name. |
| `description` | no | Longer text. |
| `tags` | no | List of strings for the library. |
| `filter` | no | Which files the recipe applies to (below). |
| `order` | no | `by = ["name"]`: sort keys (any token, `-` prefix for descending). Decides counter numbering. Text sorts with accents next to their base letter (Dora, École, Emil) and numbers by value. |
| `param` | no | Values asked for when the recipe runs (`[[param]]`: `id`, `prompt`, `type` = `"text"`/`"number"`, `default`), used as `{$id}`. |
| `counter` | no | Counters (`[[counter]]`: `name`, `start`, `step`, `pad` (number or `"auto"`), `style` (`decimal`, `alpha`, `alpha_upper`, `roman`, `roman_upper`), `reset_on` (`"batch"`, `"folder"`, or a template with a value, such as `{parent}`)). Used as `{n}` / `{n.name}`. |
| `lookup` | no | Lookup tables (below). |
| `companions` | no | Companion groups (below). |
| `output` | no | Rename in place, move or copy (below). |
| `step` | no | Ordered list of steps (`[[step]]` tables). |

## Filter

| Key | Meaning |
|---|---|
| `extensions` | Only these extensions (without dot, any case). |
| `include`, `exclude` | Glob patterns on the file name, e.g. `"IMG_*"`. |
| `kind` | `"files"` (default), `"dirs"` or `"both"`. |
| `recursive`, `max_depth`, `hidden` | Defaults for scanning folders. |
| `when` | A condition each file must meet, e.g. `"exif.date >= '2024-01-01'"`. A file whose condition needs a value it doesn't have counts as not matching. Counters and `{part.NAME}` can't be used here; `orig.episode` is the episode number in the original name (`not exists(orig.episode)`). |

With companion groups, a group stays when any of its files that is not a
sidecar passes the name filter; `when` is checked on the group's primary.

## Steps

Every step has `type`, and optionally `enabled` (default `true`;
a mistake in a step that is turned off is only a warning) and `group`: the name
of the block of steps this one belongs to in the editor (neighbouring steps with
the same name form a group; it does not change what the steps do).
`when`: a condition; the step only runs for files where it holds
(`when = "ext in ['jpg', 'jpeg']"`). Most steps take `scope`: `"stem"`
(default; the name without extension), `"ext"`, `"name"` (both, split again
afterwards) or `"path"` (folders below the root plus the stem, joined with
`/`; a `/` in a template there creates folders).

| Type | Keys |
|---|---|
| `template` | `pattern`: a template, e.g. `"{n:02} {stem}"`. |
| `replace` | `find`, `replace`, `regex` (default `false`; `$1` and `$name` refer to groups, `$1_` is group 1 and an underscore, `$$` a dollar sign), `case_sensitive` (default `true`), `occurrence` (only the n-th; negative counts from the end). |
| `case` | `mode`: `"title"`, `"sentence"`, `"lower"`, `"upper"`; `keep_capitals` (default `false`): with `title` and `sentence`, letters already in capitals stay (`NASA`). Title case always keeps episode codes, Roman numerals and short capitals (`DNA`). |
| `insert` | `text` (a template) and its place. `position`: `"start"`, `"end"` (default), `"after_text"` or `"before_text"`. `anchor`: the text in the name the last two look for (first occurrence, exact letters; accents match however the name stores them); a name without it stays unchanged. `index`: a character position instead of `position`: `3` is after the third character, `-2` before the second from the end; in a shorter name the text goes to its end or start. |
| `remove` | `first`, `last` (characters), `from` + `count`, `bracketed` (remove `(...)` and `[...]`), `classes` (`["digits", "letters", "whitespace", "punctuation", "non_ascii"]`), `trim`, `trim_chars`, `collapse_spaces`. |
| `extension` | `set` (new extension; `""` removes it), `case` (`"lower"`/`"upper"`), `map` (`{ jpeg = "jpg" }`, with or without dots). |
| `sanitize` | `target` (`"portable"` default, or `"current_os"`), `replacement` (default `"_"`), `ascii` (transliterate to plain ASCII first: "Ä" becomes "A"). |
| `clean` | `square`, `curly` (default `true`), `round` (default `false`): remove bracketed segments; `separators` (default `"_"`): characters that become spaces, except a dot between short numbers (`v1.2.3`) or inside a date; then whitespace is collapsed and separators trimmed at both ends. |
| `clear` | No settings. Empties the name and keeps the extension and folders, so the following steps build a new name (`clear`, then insert `photo {n:03}`). If nothing is added afterwards, the row reports an empty name. |
| `number` | Adds a running number. `start` (1), `increment` (1), `digits` (`"auto"`: as many as the largest number needs; or a width, 0 = none), `style` (`decimal`, `alpha`, `alpha_upper`, `roman`, `roman_upper`), `position` (`start`, `end`, `replace`; default `start`), `separator` (`" "`), `reset` (`"batch"`, `"folder"`, or a template like for counters). Numbers follow `[order]`; companions take none. With `when`, only matching files are counted and numbered, so the sequence has no gaps. `when` and a `reset` template see the original name, whatever earlier steps did to it; counters and `{part.NAME}` can't be used in them. |
| `date` | Adds a date. `source` (`taken`: photo/video/song date; `modified`; `created`), `fallback` (true: the modified time when the date is missing), `format` (strftime, default `%Y-%m-%d`; `/` in a format becomes `_`), `position` (default `start`), `separator` (`" "`). |
| `info` | Adds a value from the file. `field`: `artist`, `albumartist`, `title`, `album`, `track` (2 digits), `disc`, `year`, `genre`, `composer`, `camera_make`, `camera_model`, `lens`, `iso`, `resolution`, `parent`, `original_name`. `position` (default `end`), `separator` (`" - "`), `if_missing` (`problem`, `skip`: leave the name, `text`: use `missing_text`). |
| `folders` | Moves files into folders, replacing the folders below the root (or the destination). `by`: `year`, `year_month`, `year_slash_month`, `day`, `year_slash_day` (default), `artist_album`, `albumartist_album`, `extension`, `camera`, `first_letter`. `source` and `fallback` as for `date`. `missing_folder`: folder name for missing values (empty: the row shows a problem). |
| `extract` | Takes a piece out of the name and keeps it for later steps as `{part.NAME}`. `what`: `episode` (`part.season`, `part.episode`, `part.last_episode` for a file with several, `part.show`, `part.title`; the show and the season come from the folders when the name lacks them; reads `S01E02`, `1x02`, `S2 - 08`, `S2024E01`, `S01E06-E07` and `Show - 02`), `date` (`part.date`, `part.year`, `part.month`, `part.day`; reads `2024-07-15`, `20240715`, `15.07.2024` and the like, but not `07-08-2024`, where day and month are unclear), `first_number` / `last_number` (`part.number`), `brackets`, `before`, `after` (`part.text`; `separator` for the last two), `pattern` (a regular expression in `pattern`; each named group `(?<name>…)` becomes `part.name`). `remove` (false) also cuts the piece out of the name. Only the steps after it can use its parts. |
| `pad_numbers` | Zero-pads numbers already in the name: `Track 1` → `Track 01`. `digits` (2), `which` (`all`, `first`, `last`). |
| `swap` | Swaps the text around `separator` (`" - "`): `Artist - Title` → `Title - Artist`. `at` (`first`, `last`). Names without the separator are unchanged. |
| `shorten` | Cuts the name (not the extension) to `max` characters (64), at a word boundary when `at_word` (true; spaces, `-`, `_` and `.` end a word), ending in "…" when `ellipsis` (false). |
| `set` | Replaces the name (not the extension) with `text`; values like `{n}` work here too. |

## Lookup tables

```toml
[[lookup]]
name = "artists"
entries = { "AC/DC" = "ACDC", "Beatles" = "The Beatles" }   # inline, and/or:
file = "artists.csv"      # two columns, relative to the recipe file
header = true             # skip the first CSV row
case_sensitive = false    # default
```

Used with the `lookup` filter: `{audio.artist|lookup('artists') ?? audio.artist}`.
A value without an entry is missing, so `??` decides what happens. A recipe
that is not saved to a file can't use `file` (the path is relative to the
recipe). `file` must be a regular file.

## Companions

```toml
[companions]
enabled = true                                  # default when the table is present
sidecars = ["xmp", "aae", "thm", "srt", "sub", "lrc", "cue"]
primary = ["cr3", "cr2", "nef", "arw", "raf", "orf", "rw2", "dng", "pef", "srw", "iiq", "heic", "heif", "jpg", "jpeg",
           "png", "tif", "tiff", "mov", "mp4"]
```

Files in the same folder with the same name apart from the extension
(`IMG_1.CR3`, `IMG_1.JPG`, `IMG_1.xmp`, also `IMG_1.CR3.xmp`) form a group.
Subtitles with a language belong to their film and keep it: `Film.en.srt` and
`Film.pt-BR.forced.srt` follow `Film.mov`.
Siblings on disk join even when only one of them was added. The primary is the
member whose extension comes first in `primary`; only the primary runs the
steps and takes a counter number, the others take its new folder and name
(without its extension) and keep their own extension. A group is renamed
completely or not at all: a problem on any member blocks the whole group,
conflict fixes and skips apply to the whole group.

## Output

```toml
[output]
mode = "copy"          # "rename" (default), "move" or "copy"
to = "/backup/photos"  # destination folder; may use {$param}
verify = true          # compare the content of every copy before finishing it
```

With `to`, targets are built below that folder instead of each file's own
folder (so a `scope = "path"` template creates the structure there). Without
`to`, `move` behaves like `rename` and `copy` creates the copies next to the
originals. Copies keep the modification time, the permissions, extended
attributes (tags and, on Linux, access control lists) and, on Windows,
alternate data streams. Within a btrfs or XFS drive a copy shares the blocks of
its original and takes no extra space. What the target drive can't store is left out. Moves to
another drive copy the file, make it durable, and only then delete the original.
Folders can only be renamed in place; so can named pipes, sockets and devices,
which are never opened. The command line can override this
table with `--copy-to DIR` or `--move-to DIR`.

Undo removes copies only while they are exactly as they were created and their
original exists; a copy that was edited afterwards, or whose original is gone,
is kept and reported. Files replaced since the run are renamed back only with
`edict undo RUN --replaced`.

## Names, extensions and folders

- The extension is the last dot segment; `tar.gz`, `tar.bz2`, `tar.xz`,
  `tar.zst`, `tar.lz`, `tar.lzma` count as one. `.bashrc` has no extension, and
  text with a space is none (`Dr. Smith Notes`).
  Folders never have an extension.
- `/` is the only path separator in every recipe, on every system.
- Targets can never leave the folder an item belongs to (or the `to` folder).

## Safety rules when loading

A recipe that this version cannot fully understand still loads, but
**refuses to run**, and every problem is reported with its location:

- keys this version does not know (`step[0].speed: unknown setting`)
- unknown step types (`step[2].type: unknown step type "teleport"`)
- invalid templates or conditions, unknown tokens, parameters, counters or
  lookup tables
- a `{part.NAME}` that no earlier step provides
- a `reset` or `reset_on` text that is the same for every file (`"Folder"`)
- a replacement with a group the pattern doesn't have (`$3`)
- text that is not a date compared with a date token
  (`modified >= '1.7.2024'`; dates are written `2024-07-01`)
- a `schema` newer than supported

A rename tool never silently ignores part of a recipe.
