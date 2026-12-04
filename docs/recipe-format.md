# Recipe format

A recipe is a TOML file describing how names are transformed. Recipes are
plain text: share one by sending the file, keep them in git, edit them by hand.

```toml
schema = 1
name = "Underscores to spaces"
description = "Optional text shown in the recipe library"
tags = ["cleanup"]

[[step]]
type = "replace"
find = "_"
replace = " "

[[step]]
type = "replace"
find = "track"
replace = "Song"
case_sensitive = false
```

## Top-level keys

| Key | Required | Meaning |
|---|---|---|
| `schema` | yes | Format version. This version reads `1`. |
| `name` | yes | Display name. |
| `description` | no | Longer text. |
| `tags` | no | List of strings for the library. |
| `step` | no | Ordered list of steps (`[[step]]` tables). |

## Steps

Every step has `type`, and optionally `enabled` (default `true`) and
`when` (a condition; reserved, see below).

### `replace`

Replaces every occurrence of a literal text.

| Key | Default | Meaning |
|---|---|---|
| `find` | required | Text to find. Empty means the step does nothing. |
| `replace` | `""` | Replacement, inserted literally (`$1` stays `$1`). |
| `case_sensitive` | `true` | Match case. |
| `scope` | `"stem"` | `"stem"` (name without extension), `"ext"`, or `"name"` (both; split again afterwards). |

## Names, extensions and folders

- The extension is the last dot segment; `tar.gz`, `tar.bz2`, `tar.xz`,
  `tar.zst`, `tar.lz`, `tar.lzma` count as one. `.bashrc` has no extension.
  Folders never have an extension.
- `/` is the only path separator in every recipe, on every system.
- Targets can never leave the folder an item belongs to.

## Safety rules when loading

A recipe that this version cannot fully understand still loads, but
**refuses to run**, and every problem is reported with its location:

- keys this version does not know (`step[0].speed: unknown setting`)
- unknown step types (`step[2].type: unknown step type "teleport"`)
- a `when` condition (conditions arrive in a later version; running the
  recipe without them would rename files the recipe meant to skip)
- a `schema` newer than supported

A rename tool never silently ignores part of a recipe.
