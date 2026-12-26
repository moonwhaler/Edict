//! The goals gallery: built-in starters offered as cards, and which of them
//! fit the files that were dropped.

use std::path::Path;

use edict_engine::filetypes::{AUDIO, IMAGE, VIDEO, VIDEO_WITHOUT_METADATA};
use edict_engine::steps::{StepConfig, episode};

use crate::recipe_edit::kind_of;

/// The starters shown in the empty window, in order: (starter name, a step
/// type whose icon stands for the goal).
pub const GALLERY: &[(&str, &str)] = &[
    ("new-name", "set"),
    ("photos-by-day", "folders"),
    ("music", "info"),
    ("series", "number"),
    ("date-prefix", "date"),
    ("number", "number"),
    ("clean-up", "clean"),
    ("spaces", "clean"),
    ("title-case", "case"),
    ("anime", "number"),
    ("extensions", "extension"),
    ("checksum", "template"),
];

/// What most of a batch is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mostly {
    Photos,
    Music,
    Video,
}

impl Mostly {
    pub fn id(self) -> &'static str {
        match self {
            Mostly::Photos => "photos",
            Mostly::Music => "music",
            Mostly::Video => "video",
        }
    }

    /// Starters worth offering for such a batch, best first.
    pub fn starters<'a>(self, paths: impl Iterator<Item = &'a Path>) -> &'static [&'static str] {
        const PHOTOS: &[&str] = &["new-name", "photos-by-day", "date-prefix"];
        match self {
            Mostly::Photos => PHOTOS,
            Mostly::Music => &["music", "title-case", "clean-up"],
            Mostly::Video => match Videos::of(paths) {
                Videos::Recorded => PHOTOS,
                Videos::Seasons => &["series", "anime", "clean-up"],
                Videos::Absolute => &["anime", "series", "clean-up"],
                Videos::Other => &["clean-up", "new-name", "series"],
            },
        }
    }
}

/// What the names of videos say about them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Videos {
    /// From a camera or phone.
    Recorded,
    /// Episodes numbered within a season.
    Seasons,
    /// Episodes numbered through all seasons, as fansubs do.
    Absolute,
    Other,
}

impl Videos {
    /// What at least half of the first names are.
    fn of<'a>(paths: impl Iterator<Item = &'a Path>) -> Videos {
        let (mut recorded, mut seasons, mut absolute, mut total) = (0, 0, 0, 0);
        for stem in paths.take(200).filter_map(|p| p.file_stem()?.to_str()) {
            total += 1;
            if Hint::CameraNames.fits(stem, "") {
                recorded += 1;
            } else if let Some(e) = episode::find(stem) {
                let through = e.season.is_none() && (stem.starts_with('[') || e.episode.as_int() >= Some(100));
                *(if through { &mut absolute } else { &mut seasons }) += 1;
            }
        }
        if recorded * 2 >= total {
            Videos::Recorded
        } else if (seasons + absolute) * 2 < total {
            Videos::Other
        } else if absolute > seasons {
            Videos::Absolute
        } else {
            Videos::Seasons
        }
    }
}

/// The kind at least three files and 60 % of the batch share, with its
/// count and the batch size. Decided by extension only: no file is opened.
pub fn mostly<'a>(paths: impl Iterator<Item = &'a Path>) -> Option<(Mostly, usize, usize)> {
    let (mut photos, mut music, mut video, mut total) = (0usize, 0usize, 0usize, 0usize);
    for p in paths {
        total += 1;
        let Some(ext) = p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase) else { continue };
        if IMAGE.contains(&ext.as_str()) {
            photos += 1;
        } else if AUDIO.contains(&ext.as_str()) {
            music += 1;
        } else if VIDEO.contains(&ext.as_str()) || VIDEO_WITHOUT_METADATA.contains(&ext.as_str()) {
            video += 1;
        }
    }
    let (kind, n) = [(Mostly::Photos, photos), (Mostly::Music, music), (Mostly::Video, video)]
        .into_iter()
        .max_by_key(|(_, n)| *n)
        .unwrap_or((Mostly::Photos, 0));
    (n >= 3 && n * 10 >= total * 6).then_some((kind, n, total))
}

/// A pattern spotted in the loaded names, with a one-click remedy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hint {
    /// "Copy of x", "x (1)", "x - Copy": leftovers of duplicating files.
    CopyMarks,
    /// Words joined by underscores or dots.
    Underscores,
    /// Names all in capitals or all in lower case.
    Case,
    /// Extensions in capitals or in two spellings (JPG, jpeg).
    Extensions,
    /// Camera names such as IMG_1234 or DSC_0042.
    CameraNames,
    /// Numbers of different lengths ("Track 1", "Track 10").
    UnevenNumbers,
    /// Tags in square brackets.
    Brackets,
    /// Spaces at the ends or doubled.
    Spaces,
}

impl Hint {
    pub const ALL: [Hint; 8] = [
        Hint::CopyMarks,
        Hint::CameraNames,
        Hint::Underscores,
        Hint::Brackets,
        Hint::UnevenNumbers,
        Hint::Case,
        Hint::Extensions,
        Hint::Spaces,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Hint::CopyMarks => "copy_marks",
            Hint::Underscores => "underscores",
            Hint::Case => "case",
            Hint::Extensions => "extensions",
            Hint::CameraNames => "camera_names",
            Hint::UnevenNumbers => "uneven_numbers",
            Hint::Brackets => "brackets",
            Hint::Spaces => "spaces",
        }
    }

    pub fn from_id(id: &str) -> Option<Hint> {
        Hint::ALL.into_iter().find(|h| h.id() == id)
    }

    /// The steps that deal with it, as recipe text. `digits` is the length of
    /// the longest number in the names.
    pub fn steps(self, digits: usize) -> String {
        let steps = match self {
            Hint::CopyMarks => {
                r#"[[step]]
type = "replace"
find = '(?i)^(copy of |kopie von |copie de |copia d[ei] |cópia de )|( [-—] (copy|kopie|copia|cópia|copie|kopia|kopija|копия|コピー)| copy| \(((another |\d+(st|nd|rd|th) )?copy|\d{1,3})\))+$'
replace = ""
regex = true
"#
            }
            Hint::Underscores => "[[step]]\ntype = \"clean\"\nsquare = false\ncurly = false\nseparators = \"_.\"\n",
            Hint::Case => "[[step]]\ntype = \"case\"\nmode = \"title\"\n",
            Hint::Extensions => {
                "[[step]]\ntype = \"extension\"\ncase = \"lower\"\nmap = { jpeg = \"jpg\", tiff = \"tif\", mpeg = \"mpg\", htm = \"html\" }\n"
            }
            Hint::CameraNames => {
                "[[step]]\ntype = \"date\"\nsource = \"taken\"\nformat = \"%Y-%m-%d %H.%M.%S\"\nposition = \"replace\"\n"
            }
            Hint::UnevenNumbers => return format!("[[step]]\ntype = \"pad_numbers\"\ndigits = {digits}\n"),
            Hint::Brackets => "[[step]]\ntype = \"clean\"\ncurly = false\nseparators = \"\"\n",
            Hint::Spaces => "[[step]]\ntype = \"remove\"\ntrim = true\ncollapse_spaces = true\n",
        };
        steps.to_owned()
    }

    /// Whether files can end up with the same name: photos taken within a
    /// second, or files that only the number in "(2)" tells apart.
    pub fn may_clash(self) -> bool {
        matches!(self, Hint::CameraNames | Hint::CopyMarks)
    }

    /// The step type its remedy adds.
    pub fn step_kind(self) -> &'static str {
        match self {
            Hint::CopyMarks => "replace",
            Hint::Underscores | Hint::Brackets => "clean",
            Hint::Case => "case",
            Hint::Extensions => "extension",
            Hint::CameraNames => "date",
            Hint::UnevenNumbers => "pad_numbers",
            Hint::Spaces => "remove",
        }
    }

    /// Whether a recipe with such a step has no use for the remedy: it has one
    /// already, or it writes the whole name anew.
    pub fn is_settled_by(self, kind: &str) -> bool {
        kind == self.step_kind() || (matches!(kind, "set" | "template") && self != Hint::Extensions)
    }

    fn fits(self, stem: &str, ext: &str) -> bool {
        let lower = stem.to_lowercase();
        let letters = || stem.chars().filter(|c| c.is_alphabetic());
        match self {
            Hint::CopyMarks => {
                // What file managers append, in the languages of the app.
                const COPY: &[&str] =
                    &["copy", "kopie", "copia", "cópia", "copie", "kopia", "kopija", "копия", "コピー"];
                const COPY_OF: &[&str] =
                    &["copy of ", "kopie von ", "copie de ", "copia de ", "copia di ", "cópia de "];
                let appended = lower.rsplit_once(" - ").or_else(|| lower.rsplit_once(" — "));
                let in_brackets = lower.strip_suffix(')').and_then(|s| s.rsplit_once(" (")).map(|(_, text)| text);
                COPY_OF.iter().any(|p| lower.starts_with(p))
                    || lower.ends_with(" copy")
                    || appended.is_some_and(|(_, word)| COPY.contains(&word))
                    || in_brackets.is_some_and(|t| {
                        t == "copy"
                            || t.ends_with(" copy")
                            || (matches!(t.len(), 1..=3) && t.bytes().all(|b| b.is_ascii_digit()))
                    })
            }
            Hint::Underscores => {
                !Hint::CameraNames.fits(stem, ext)
                    && (stem.matches('_').count() >= 1 || stem.matches('.').count() >= 2)
                    && !stem.contains(' ')
                    && letters().count() >= 3
            }
            // Shouting, or several words without a single capital. One
            // lower-case word is an ordinary name.
            Hint::Case => {
                let words = stem.split_whitespace().filter(|w| w.chars().any(char::is_alphabetic)).count();
                letters().count() >= 4
                    && !Hint::CameraNames.fits(stem, ext)
                    && (letters().all(char::is_uppercase) || (words >= 2 && letters().all(char::is_lowercase)))
            }
            Hint::Extensions => {
                ext.chars().any(char::is_uppercase)
                    || matches!(ext.to_lowercase().as_str(), "jpeg" | "tiff" | "mpeg" | "htm")
            }
            Hint::CameraNames => {
                let upper = stem.to_uppercase();
                [
                    "IMG_", "IMG-", "DSC_", "DSC0", "DSCN", "DSCF", "PXL_", "DJI_", "GOPR", "MVI_", "VID_", "P10",
                    "_DSC", "SAM_",
                ]
                .iter()
                .any(|p| upper.starts_with(p))
                    && stem.bytes().filter(u8::is_ascii_digit).count() >= 3
            }
            // Decided over the whole batch (see hints()).
            Hint::UnevenNumbers => false,
            Hint::Brackets => stem.contains('[') && stem.contains(']'),
            Hint::Spaces => stem != stem.trim() || stem.contains("  "),
        }
    }
}

/// Where a remedy goes in a recipe: before the first step that writes
/// something new, so it neither replaces nor reworks what the recipe adds.
pub fn remedy_place(steps: &[StepConfig]) -> usize {
    const WRITING: &[&str] = &["number", "date", "info", "insert", "template", "set", "clear"];
    steps.iter().position(|s| WRITING.contains(&kind_of(s))).unwrap_or(steps.len())
}

/// The first run of digits in a name, when it isn't a year or a long id.
fn small_number(stem: &str) -> Option<&str> {
    let start = stem.find(|c: char| c.is_ascii_digit())?;
    let run = &stem[start..];
    let run = &run[..run.find(|c: char| !c.is_ascii_digit()).unwrap_or(run.len())];
    (run.len() <= 3).then_some(run)
}

/// How many names have a first number of each length, 1 to 3 digits.
fn number_lengths<'a>(paths: impl Iterator<Item = &'a Path>) -> [usize; 3] {
    let mut lengths = [0; 3];
    for number in paths.filter_map(|p| small_number(p.file_stem()?.to_str()?)) {
        lengths[number.len() - 1] += 1;
    }
    lengths
}

/// The digits of the longest number in the names, two at least.
pub fn longest_number<'a>(paths: impl Iterator<Item = &'a Path>) -> usize {
    number_lengths(paths).iter().rposition(|n| *n > 0).map_or(2, |i| (i + 1).max(2))
}

/// The patterns found in the names, with how many show each, most first.
/// A pattern counts when at least three names and a tenth of the batch
/// show it.
pub fn hints<'a>(paths: impl Iterator<Item = &'a Path> + Clone) -> Vec<(Hint, usize)> {
    let mut counts = [0usize; Hint::ALL.len()];
    let mut total = 0usize;
    for p in paths.clone() {
        total += 1;
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("");
        for (i, h) in Hint::ALL.iter().enumerate() {
            if h.fits(stem, ext) {
                counts[i] += 1;
            }
        }
    }
    // "1" beside "10": the ones shorter than the longest sort wrongly.
    let lengths = number_lengths(paths);
    if let Some(longest) = lengths.iter().rposition(|n| *n > 0) {
        let at = Hint::ALL.iter().position(|h| *h == Hint::UnevenNumbers).unwrap_or(0);
        counts[at] = lengths[..longest].iter().sum();
    }
    let mut out: Vec<(Hint, usize)> =
        Hint::ALL.into_iter().zip(counts).filter(|(_, n)| *n >= 3 && *n * 10 >= total).collect();
    out.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    out
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn batch(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn a_batch_is_named_after_what_most_of_it_is() {
        let photos = batch(&["a.JPG", "b.cr3", "c.png", "notes.txt"]);
        assert_eq!(mostly(photos.iter().map(PathBuf::as_path)), Some((Mostly::Photos, 3, 4)));
        let music = batch(&["1.flac", "2.m4b", "3.oga", "cover.jpg"]);
        assert_eq!(mostly(music.iter().map(PathBuf::as_path)), Some((Mostly::Music, 3, 4)));
    }

    #[test]
    fn mixed_or_tiny_batches_get_no_suggestion() {
        let mixed = batch(&["a.jpg", "b.mp3", "c.txt", "d.pdf", "e.doc"]);
        assert_eq!(mostly(mixed.iter().map(PathBuf::as_path)), None);
        let tiny = batch(&["a.jpg", "b.jpg"]);
        assert_eq!(mostly(tiny.iter().map(PathBuf::as_path)), None);
    }

    #[test]
    fn patterns_in_names_are_spotted() {
        let found = |names: &[&str]| {
            let b = batch(names);
            hints(b.iter().map(PathBuf::as_path)).into_iter().map(|(h, n)| (h.id(), n)).collect::<Vec<_>>()
        };
        assert_eq!(found(&["Copy of a.txt", "b (1).txt", "c - Copy.txt", "d.txt"]), [("copy_marks", 3)]);
        assert_eq!(found(&["my_summer_trip.jpg", "the_old_house.jpg", "old.photo.scan.txt"]), [("underscores", 3)]);
        assert_eq!(found(&["HOLIDAY.jpg", "the old house.jpg", "a day at sea.jpg", "Fine Name.jpg"]), [("case", 3)]);
        assert_eq!(found(&["IMG_0042.JPG", "IMG_0043.JPG", "DSC_1001.JPG"]), [("camera_names", 3), ("extensions", 3)]);
        assert_eq!(found(&["Track 1.mp3", "Track 2.mp3", "Track 3.mp3", "Track 10.mp3"]), [("uneven_numbers", 3)]);
        assert_eq!(found(&["01.mp3", "02.mp3", "10.mp3", "100.mp3"]), [("uneven_numbers", 3)]);
        assert_eq!(found(&["Show [720p] x.mkv", "Show [1080p] y.mkv", "[Grp] Show z.mkv"]), [("brackets", 3)]);
        // Too few, or nothing odd: no hint.
        assert!(found(&["Copy of a.txt", "b.txt", "c.txt"]).is_empty());
        assert!(found(&["Holiday in Rome.jpg", "Dinner at Home.jpg", "Year 2024.jpg"]).is_empty());
    }

    #[test]
    fn every_hint_has_steps_the_engine_accepts_and_that_work() {
        for h in Hint::ALL {
            assert_eq!(Hint::from_id(h.id()), Some(h));
            let text = format!("schema = 1\nname = \"t\"\n{}", h.steps(2));
            let loaded = edict_engine::recipe::parse(&text).unwrap_or_else(|e| panic!("{}: {e}", h.id()));
            assert!(loaded.runnable(), "{}: {:?}", h.id(), loaded.issues);
            assert_eq!(kind_of(&loaded.recipe.steps[0]), h.step_kind());
        }
    }

    fn targets(recipe: &edict_engine::recipe::Recipe, names: &[&str]) -> Vec<String> {
        let item = |n: &&str| {
            edict_engine::Item::new(PathBuf::from("/r").join(n), PathBuf::from("/r"), edict_engine::ItemKind::File)
        };
        let items: Vec<edict_engine::Item> = names.iter().map(item).collect();
        let batch = edict_engine::steps::Batch { tz: jiff::tz::TimeZone::UTC, ..Default::default() };
        let candidates = edict_engine::evaluate(&items, recipe, &batch).candidates;
        candidates.into_iter().map(|c| c.target.unwrap().file_name().unwrap().to_string_lossy().into_owned()).collect()
    }

    /// Each remedy changes what its label says and nothing else.
    #[test]
    fn remedies_do_what_they_say() {
        let renamed = |hint: Hint, names: &[&str]| -> Vec<String> {
            let digits = longest_number(names.iter().map(Path::new));
            let text = format!("schema = 1\nname = \"t\"\n{}", hint.steps(digits));
            targets(&edict_engine::recipe::parse(&text).unwrap().recipe, names)
        };
        assert_eq!(
            renamed(
                Hint::CopyMarks,
                &["Copy of a.txt", "b (1).txt", "c - Copy.txt", "d copy (2).txt", "plain.txt", "Dune (2021).txt"]
            ),
            ["a.txt", "b.txt", "c.txt", "d.txt", "plain.txt", "Dune (2021).txt"]
        );
        let copies = ["a - copia.txt", "b - Cópia.txt", "c - Copie (2).txt", "d — копия.txt", "e - コピー.txt"];
        assert_eq!(renamed(Hint::CopyMarks, &copies), ["a.txt", "b.txt", "c.txt", "d.txt", "e.txt"]);
        assert!(copies.iter().all(|n| Hint::CopyMarks.fits(n.trim_end_matches(".txt"), "txt")));
        assert_eq!(
            renamed(Hint::UnevenNumbers, &["Track 1", "Track 20", "Track 100"]),
            ["Track 001", "Track 020", "Track 100"]
        );
        assert_eq!(renamed(Hint::UnevenNumbers, &["Track 1", "Track 10"]), ["Track 01", "Track 10"]);
        assert_eq!(
            renamed(Hint::Underscores, &["Show_01_[1080p].mkv", "Show_02_{uncut}.mkv"]),
            ["Show 01 [1080p].mkv", "Show 02 {uncut}.mkv"]
        );
        assert_eq!(
            renamed(Hint::Brackets, &["Show [720p] a_b.mkv", "Show {uncut}.mkv"]),
            ["Show a_b.mkv", "Show {uncut}.mkv"]
        );
    }

    #[test]
    fn every_gallery_card_is_a_built_in_starter() {
        let ids: Vec<String> = edict_engine::library::starters().into_iter().map(|e| e.id).collect();
        for (name, _) in GALLERY {
            assert!(ids.contains(&format!("starter:{name}")), "{name}");
        }
    }

    #[test]
    fn starters_follow_the_kind_and_the_names() {
        let first = |kind: Mostly, names: &[&str]| {
            let files = batch(names);
            assert_eq!(mostly(files.iter().map(PathBuf::as_path)).map(|(k, ..)| k), Some(kind));
            let starters = kind.starters(files.iter().map(PathBuf::as_path));
            assert!(starters.iter().all(|s| GALLERY.iter().any(|(n, _)| n == s)), "{starters:?}");
            starters[0]
        };
        assert_eq!(first(Mostly::Photos, &["a.jpg", "b.jpg", "c.cr3"]), "new-name");
        assert_eq!(first(Mostly::Music, &["a.mp3", "b.flac", "c.m4a"]), "music");
        assert_eq!(first(Mostly::Video, &["e1.mkv", "e2.avi", "e3.mp4", "e1.srt"]), "series");
        assert_eq!(first(Mostly::Video, &["Show.S01E01.mkv", "Show.S01E02.mkv", "Show.1x03.mkv"]), "series");
        assert_eq!(first(Mostly::Video, &["[Grp] A - 01.mkv", "[Grp] A - 02.mkv", "[Grp] A - 03.mkv"]), "anime");
        assert_eq!(first(Mostly::Video, &["A - 998.mkv", "A - 999.mkv", "A - 1000.mkv"]), "anime");
        assert_eq!(first(Mostly::Video, &["VID_20240715_1.mp4", "DJI_0042.mp4", "MVI_1234.mov"]), "new-name");
        assert_eq!(first(Mostly::Video, &["Dune (2021).mkv", "Heat.1995.mkv", "Stalker.mkv"]), "clean-up");
    }

    /// The clean-up starter and the hint agree on what marks a copy; only the
    /// hint takes "(1)" alone for one.
    #[test]
    fn the_clean_up_starter_knows_the_same_copy_marks() {
        let names = [
            "Copy of a.txt",
            "Kopie von b.txt",
            "Copie de c.txt",
            "Copia de d.txt",
            "Copia di e.txt",
            "Cópia de f.txt",
            "g copy.txt",
            "h (copy).txt",
            "i (another copy).txt",
            "j (3rd copy).txt",
            "k - Copy (2).txt",
            "l copy (2).txt",
            "m - コピー.txt",
            "n — копия.txt",
            "photocopy.txt",
            "Copyright.txt",
            "Dune (2021).txt",
        ];
        let entry = edict_engine::library::starters().into_iter().find(|e| e.id == "starter:clean-up").unwrap();
        let hint = format!("schema = 1\nname = \"t\"\n{}", Hint::CopyMarks.steps(2));
        let by_hint = targets(&edict_engine::recipe::parse(&hint).unwrap().recipe, &names);
        assert_eq!(targets(&entry.loaded.unwrap().recipe, &names), by_hint);
        for (old, new) in names.iter().zip(&by_hint) {
            assert_eq!(Hint::CopyMarks.fits(old.trim_end_matches(".txt"), "txt"), old != new, "{old} {new}");
        }
        assert_eq!(by_hint[9], "j.txt");
    }

    #[test]
    fn remedies_go_before_what_the_recipe_adds() {
        let place = |kinds: &[&str]| {
            let steps: String = kinds.iter().map(|k| format!("[[step]]\ntype = \"{k}\"\n")).collect();
            remedy_place(
                &edict_engine::recipe::parse(&format!("schema = 1\nname = \"t\"\n{steps}")).unwrap().recipe.steps,
            )
        };
        assert_eq!(place(&[]), 0);
        assert_eq!(place(&["swap", "clean"]), 2);
        assert_eq!(place(&["swap", "number", "clean"]), 1);
    }
}
