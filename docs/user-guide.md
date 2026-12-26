# Edict user guide

Edict renames many files at once. You describe *how* names should change, see every new name before anything happens, and can undo each rename afterwards.

Nothing on disk changes until you press **Rename**.

To install Edict, see [Install](../README.md#install) in the README.

## The window

- **Left: your files.** Each row shows the current name and the new name. What goes away is marked grey in the current name, what is added green in the new one. Names too long for the row are shortened in the middle.
- **Right: the recipe.** A recipe is a list of steps. Each step changes the names a little; together they give the new name.
- **Bottom: the Rename button,** with how many files it renames and, beside it, what is in the way.
- **Top: Rename and Inspect.** *Rename* shows all files. *Inspect* follows one file through the recipe, step by step. **Commands**, **History** and **Settings** are at the right.

In a narrow window the recipe opens with the button **Recipe**, and actions without room are in the **…** menu at the top. Rest the pointer on a button without a label to see what it does.

## A first rename

1. Add files: drag them into the window, use **Add files…** / **Add folder…**, or paste their paths (Ctrl+V). On Linux with Wayland, files can't be dragged in. Turn on **Subfolders** to include files in folders below.
2. Pick a goal card ("Number files", "Put the date in front", …), show Edict one example, or press **Add step** and choose a step.
3. Look at the list. Adjust the step until the new names are right.
4. Press **Rename**.

The bar at the bottom then says how many files were renamed and offers **Undo** and **Rename again**. Rename stays off until you press **Rename again**, change something or add files, so nothing is renamed twice by accident.

To take back an earlier rename, open **History** and undo it there. See [Undo and recovery](#undo-and-recovery).

**Files with a problem are left out.** When some files have a problem, the button says so: "Rename 11, leave out 3". The 3 keep their names. See [Problems and fixes](#problems-and-fixes).

## Three ways to build a recipe

### Goal cards

The empty window shows six cards for common jobs, such as sorting photos into day folders, organising music by its tags, naming series episodes or cleaning up messy names; **Show all** brings the others. A card loads a ready recipe that you can change. You can pick the card before or after adding files.

With files loaded and no steps yet, a line above the list offers the goals that fit the files ("Mostly photos… Start with:") and remedies for patterns in the names, such as underscores instead of spaces, camera names, copies or short numbers. Once there are steps, it goes on offering remedies ("Spotted:"). What has no room is in its **…** menu; ✕ hides the line.

### Rename by example

Press **Show Edict one example…** (with steps in the recipe: **…or rename by example**). Type the name you want for the shown file. Edict proposes up to six recipes that produce exactly that name, the likeliest first, and shows what each does to the other files.

You can also start in the list: type a new name for one file by hand (F2) while the recipe is empty. Edict asks "Name the others like this?", and **Show how** opens the proposals.

It recognises in the name you type:

- the current name, whole or in parts (the text before, between and after its numbers), also in another case or another order;
- the numbers of the current name, also written with more or fewer digits (`01` typed as `0001`);
- dates and times in the current name, also written another way (`15.07.2024` typed as `2024-07-15`);
- season and episode, and parts between separators or brackets: `01 - The Cure - Lullaby` typed as `Lullaby - The Cure`, `jane_doe_cv` typed as `Doe, Jane`;
- the file's dates, and values such as the folder name, artist or camera model.

**Numbers can mean three things**, so every proposal says how it read each one:

- *the number in the current name*: taken from each file's own name;
- *counts up, starting at …*: a running number over the list (several numbers can count independently);
- *the same for every file*: just those digits.

The first guess follows what is usual: a number that already stands in the name is taken from there; in `S01E02` the season stays and the episode changes; digits glued to a word (`mp3`) stay.

**A second example.** Under your example, the next file shows the name the first proposal gives it. If that is not what you want, correct it: only recipes that give both names remain. **Forget** removes the second example.

Each proposal shows a few other files: the name now, and under it the new name, with what was added marked when the old name is kept.

Files whose names are built differently (say, without a number) get no name from such a recipe; the proposal says how many, and they show as problems in the list. Proposals that leave most files without a name come last, and so do proposals that give several files the same name.

A number at the end of a name (`…-0`, `… 12`) can be dropped: type the name without it. With files that have such an ending and files that don't, a second example makes clear what you mean.

Digits inside ids and hashes (`0a31cf50-6f01-421f-…`) are treated as text, never as "the number in the name".

If nothing fits, the panel says so.

### Step by step

**Add step** opens the list of steps, with a search box. Each step reads as a sentence with choices in it, for example: *Add a number [before the name], separated by [a space]. Start at [1]…* Rare settings are under **More settings**.

| Group | Steps |
|---|---|
| Text | Replace, Insert, Remove, Change case, Swap parts, Shorten, Set new name, Take apart the name |
| Numbers and dates | Number, Add date, Pad numbers |
| Media info | Add file info (artist, album, camera, place, …) |
| Folders | Sort into folders |
| Clean-up | Clean up, Make names safe, Extension, Clear name |
| Advanced | Custom name (a template) |

On a step card you can:

- drag it to another place,
- turn it off and on with its switch,
- open **…** (or right-click) to duplicate, move, save as preset, inspect or delete it. Ctrl+D duplicates the selected step.

### Inserting text at a place

The step **Insert** adds a text before or after the name, or anywhere in it. Choose the place in its sentence:

| Place | `IMG2024` with `-` inserted |
|---|---|
| after character 3 | `IMG-2024` |
| from the end, before character 2 | `IMG20-24` |
| after the text `IMG` | `IMG-2024` |
| before the text `2024` | `IMG-2024` |

Count characters when all names are built alike. When their beginnings differ in length, use a text that occurs in each name: Edict takes its first occurrence with exactly these letters, and leaves names without it as they are. Emoji and letters with accents count as one character.

Or pick the place in the example's name above the sentence: click between two letters. The arrow keys move the text from there, Home and End put it before or after the name.

### Working with several files at once

Select rows with a click, Shift+click (a range), Ctrl+click (add or remove one) or Ctrl+A (all). With two or more selected, a bar appears above the list:

- **Leave out / Put back** (key **X**): the selected files stay in the list but are not renamed.
- **Only these:** leaves out every other file.
- **Take off the list** (key **Del**): removes them from the list; nothing is deleted on disk.
- **Inspect:** opens the first selected file in Inspect and pins the others (up to four).
- **Esc** or the ✕ clears the selection.

A right-click on a row offers the same actions.

**Open a file:** select it and press **Enter**, or right-click it and choose **Open**: it opens in the application your system uses for that kind of file. **Show in folder** (Shift+Enter) opens the file manager at the file. *File details* has both as buttons. Edict only asks the system to open the file; the list and the recipe stay as they are.

**A step only for files like these:** with rows selected, open a step's settings ("More settings", "Only for files where…"). If something simple is true for all selected files and for no other (the same extension, folder, start of the name, camera, artist or album), it is offered as a button; one click adds it as the step's condition. The condition describes the files, it does not name them, so the recipe still works on other folders. Camera, artist and album are tried for lists up to 2,000 files.

### Groups of steps

Steps that belong together can form a named group, such as "Tidy up" or "Episode numbers".

- **Make one:** open a step's **…** menu and choose **Put in a new group…**; on the next step, choose **Add to "…"**. A step dragged between two steps of a group joins it; dragged away, it leaves.
- **The header** shows the name and has one switch that turns all its steps off or on.
- **Fold** a group by clicking its name: a long recipe then reads as a few lines, each saying what is inside.
- **The header's … menu** renames the group, moves it up or down as one block, duplicates it, ungroups it (keeping the steps) or deletes it with its steps.

In a recipe file, each step of a group carries `group = "name"`.

### Two numbers in one name

Each Number step counts on its own. For a show with an overall and a season episode number, use two: one starting at 929 with four digits, one starting at 38 with three, giving `One Piece (0929) - S21E038`.

### Taking a name apart

The step **Take apart the name** finds a piece of the current name and keeps it for later steps: season and episode (S01E02, 1x02), a date, the first or last number, text in brackets, text before or after a separator, or your own pattern. Later steps use the pieces as `{part.season}`, `{part.episode}`, `{part.last_episode}` (for a file with several), `{part.show}`, `{part.title}`, `{part.date}`, `{part.number}`, `{part.text}`. When the name lacks the show or the season, they come from the folders (`Dark/Season 2/03.mkv`).

## Conditions: "only for files where…"

Every step can be limited to some files, and the recipe as a whole can leave files out (**recipe settings → Files**).

Build a condition from rows: a value (extension, name, size, year, artist, …), a comparison (is, is one of, contains, starts with, is at least, has a value, …) and a text. With several rows, choose whether all or any must be true. Under it, Edict says how many files the condition applies to.

**Dates** (modified, created, date taken, …) get a calendar: the button beside the field opens it. Click a day to pick it; the arrows turn the month, a click on the month's name shows the whole year. Switch on **At a time of day** to add hours and minutes (type them, or use the arrow keys or the wheel). Shortcuts set today, yesterday, 7 or 30 days ago, or the start of this month or year. **Day, Month, Year** at the top of the calendar choose how exact the date is: a day, a whole month (`2024-07`) or a whole year (`2024`). You can still type any of them: `2024`, `2024-07`, `2024-07-15` or `2024-07-15 14:30`.

A date means all of what it names: "is 2024-07-15" is true for every file of that day, "is 2024" for every file of that year, and "is at the latest 2024-07" includes all of July.

**Write it myself** switches to the text form; **? How to write conditions** shows examples.

## Values from your files

The **ⓘ** on a row opens *File details*: everything Edict knows about that file. Click a value to put it into the name. Next to a value, "412 of 449" tells how many of the loaded files have it.

| From | Values |
|---|---|
| Any file | name, extension, folder, size, dates |
| Music | artist, album artist, title, album, track, disc, year, genre, composer, label, catalogue number, tempo, key, and more |
| Photos | date taken, camera, lens, exposure data, title, caption, keywords, rating, photographer, city, region and country |
| Video | date, size, duration, codec, frame rate, HDR, resolution (1080p, 4K) |
| Documents | title, author, pages, date (PDF, EPUB, Word, Excel, PowerPoint, OpenDocument) |

City, region and country come from the picture if written there; otherwise from the nearest city to its GPS position. This works offline. Large cities have one name, whatever the district.

**Best date** is the date a photo was taken, a video recorded or a song released, whichever the file has; otherwise the date the file was last changed. A song with only a release year has no best date. **Best artist** is the album artist, otherwise the artist.

## Problems and fixes

A row with a problem shows **!** and the reason instead of a new name, and is left out of the rename. A click on the text at the bottom or on **Fix…** opens the *Problems* panel. It groups the problems by cause and offers fixes for each, with what each fix does ("solves 37", or "solves 37, but 2 new"):

| Problem | Typical fixes |
|---|---|
| New name already taken | Add (2), (3); add a value that tells the files apart; leave them out |
| Character or name other systems don't allow | Add "Make names safe"; stop checking for Windows and Mac |
| Name too long | Add "Make names safe" |
| No value (no artist, no date) | Use "Unknown"; leave those names as they are; use the file's own date |
| File no longer there | Look again; take it off the list |
| Belongs to a group with a problem | Fix the other file; the group is renamed together |

A fix changes the recipe or the selection, never the disk, and **Ctrl+Z** takes it back. **Show these files** narrows the list to one group. Under *Good to know*, the panel lists things that stop nothing, such as values only some files have.

**A mistake in a step** stops the rename: the bottom bar names the step ("Step 1, Custom name: …"). A setting that can't be used, such as text where a number belongs, keeps what you typed and shows the reason under it until you correct it. A step that is turned off stops nothing.

**Links.** A relative link that loses its target in the new folder is counted above the list.

You can also type a single file's new name by hand: select the row and press F2, or click the pencil that appears on the row; type, press Enter. The row is marked "by hand"; the arrow beside it returns to the recipe's name.

## Inspect

Double-click a file in the list to open it in *Inspect*. It shows one example file large, and what every step does to it, with additions and removals marked. Go through the files with **‹** and **›**, or use **Random**; **Pin** keeps up to four files in view. Click a step to change it, or press **Text** to edit the recipe as text.

**Stop here** in a step's **…** menu shows the names as they are after that step. While Inspect shows them, renaming is off; **Don't stop here** goes back to the whole recipe.

## Recipe settings

The line under the recipe's name sums them up; click it to open them.

- **Files:** which extensions to take, a condition, and whether RAW, JPG and sidecar files stay together.
- **Order and numbers:** the order files are gone through, and where numbers start.
- **Result:** rename in place, or move or copy to a folder; what happens when a new name is already taken (show a problem, keep the old name, or add (2), (3), …); whether names are also checked against the rules of Windows and macOS.
- **Lookup table:** pairs "from = to" for replacing known names, typed in or read from a CSV file.

**Save** keeps a recipe for later; it then appears under **Open a recipe…**. If another program changed the recipe file in the meantime, Edict asks before it replaces the file.

## Keyboard

| Key | Does |
|---|---|
| Ctrl+K | Command palette: every command, step, goal and saved recipe by name |
| Ctrl+Z, Ctrl+Shift+Z (or Ctrl+Y) | Undo and redo an edit. With no edits left, a message offers **Undo the last rename** |
| Ctrl+Enter | Rename |
| Ctrl+O | Add files |
| Ctrl+V | Add the files whose paths are on the clipboard |
| Ctrl+A | Select all files |
| Ctrl+S, Ctrl+Shift+S | Save the recipe, save as |
| Ctrl+D | Duplicate the selected step |
| Alt+↑ / ↓ | Move the selected step up or down |
| Ctrl+Alt+↑ / ↓ | More or less space in lists |
| F2 | Type a name by hand for the selected file |
| Enter, Shift+Enter | Open the selected file; show it in its folder |
| X | Leave the selected files out, or put them back |
| Del | Take the selected files off the list |
| Esc | Clear the selection |
| Double-click a file | Open it in Inspect |

In Inspect: R random file, P pin, / search, S stop here, T recipe as text, ? all shortcuts.

On macOS, use Cmd where this table says Ctrl.

Everything that can be clicked also works from the keyboard. A ring shows where the keys go. Ctrl+K, Ctrl+Z, Ctrl+Enter, Ctrl+O, Ctrl+S and Ctrl+D work wherever it is.

| Key | Does |
|---|---|
| Tab, Shift+Tab | Go to the next or previous control |
| Enter or Space | Press the button, open the menu or dropdown |
| ↑ / ↓ in the file list | Select the next or previous file; Shift extends the selection |
| Page Up / Page Down, Home / End in the file list | Go a page, or to the first or last file |
| Tab from a selected file | Go to the buttons of its row: type a name, show the fixes, file details, leave out |
| Menu key in the file list | Open the menu of the selected file |
| Enter, Space on a step card | Select the step; turn it on or off |
| ↑ / ↓ on a dropdown | Pick the next or previous entry; in an open one, Enter picks the marked entry |
| Arrow keys, Page Up / Page Down in the calendar | Go to another day or month; Enter picks the day |
| Esc | Close the open menu, dropdown, calendar or panel |

## Settings

Light or dark, how dense the lists are, the language (the system's, English, German, Spanish, French, Croatian, Italian, Japanese, Polish, Portuguese or Russian), and how many past runs the history keeps (older ones stay for 30 days too). **About** at the bottom shows the version.

## Undo and recovery

**Ctrl+Z** takes back edits: added files, changed steps, fixes. It never renames files on its own. **Undo** in the bottom bar takes back the rename just made, and **History** lists all runs with the recipe they used, each with its state and **Undo** or **Redo**. Names you typed by hand come back when their rename is undone.

**When not everything can be put back,** a report names each file and the reason. These files stay as they are:

- A file another program replaced since the rename, as many editors do when they save, keeps its new name. **Rename back anyway** gives it the old one.
- A copy that was edited, or whose original is gone, stays.

**After a crash or power cut,** Edict asks at the next start what to do with the interrupted rename: **Finish the rename** or **Roll back**. If files can't be found and it is unclear whether they were renamed, for example because a drive is not connected, it names the folder and changes nothing. Connect the drive and press **Try again**, or choose **Finish without these files**.

## Two windows

Each window has its own list. Only the first one remembers its files for the next start; the others say so when they open, and ask before closing with an unsaved recipe.

## Safety

- Every run is written to a journal before a file is touched, so it can be undone, also after a crash or power cut.
- A rename never replaces an existing file, and neither does undo.
- Copies can be verified against the original.
- Nothing leaves your computer.

## The command line

The same recipes run without the window:

```
edict run recipe.toml FOLDER               # preview
edict run recipe.toml FOLDER --apply       # rename
edict history
edict undo RUN                             # or: edict undo last
edict tokens FILE                          # the values of one file
```

`edict run --help` lists the options, `edict --help` the exit codes. When a given path can't be read, nothing is renamed and the exit code is 1.

When a file has a problem, nothing is renamed. `--on-conflict skip` leaves those files as they are and renames the others; `--on-conflict suffix` adds (2), (3) to names that are taken.

| Option | Does |
|---|---|
| `run --no-recursive`, `--no-hidden`, `--max-depth N` | Overrides what the recipe says about subfolders and hidden files |
| `undo RUN --replaced` | Also renames files back that were replaced since the run |
| `recover --resume`, `recover --rollback` | Finishes an interrupted run, or takes it back |
| `recover … --without-missing` | Goes on without the files that can't be found |
| `tokens FILE --all`, `--hash` | Also lists the values the file doesn't have; the checksums |
| `tokens FILE --format json` | Prints `version`, `path` and `values` as JSON |

Characters in names that control the terminal are spelled out (`\n`, `\u{1b}`).

The app itself answers `edict-app --help` and `edict-app --version` without opening a window.

With `--format json`, `edict run` prints one object when it ends:

| Field | Content |
|---|---|
| `version` | `1` |
| `plan` | `rows` (each with `source`, `target`, `final_path`, `status` and its `problems`), `adjusted_rows` (row numbers changed by `--on-conflict`), and the counts `changes`, `problems` and `operations` |
| `unreadable` | Paths that can't be read: `path` and `error` |
| `result` | With `--apply`: `run_id`, `status` (`complete`, `rolled_back`, or `partial`, also when nothing was applied), the number of operations `applied`, `skipped` and `reverted`, and `errors`. `null` when nothing was started |

An error that keeps the plan from being made is printed as text only.

See [recipe-format.md](recipe-format.md) for recipe files and [reference.md](reference.md) for every value and filter a template can use.
