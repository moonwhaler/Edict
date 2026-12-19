//! The goals gallery: built-in starters offered as cards, and which of them
//! fit the files that were dropped.

use std::path::Path;

use edict_engine::filetypes::{AUDIO, IMAGE, VIDEO, VIDEO_WITHOUT_METADATA};

/// The starters shown in the empty window, in order: (starter name, a step
/// type whose icon stands for the goal).
pub const GALLERY: &[(&str, &str)] = &[
    ("photos-by-day", "folders"),
    ("music", "info"),
    ("series", "number"),
    ("anime", "number"),
    ("date-prefix", "date"),
    ("number", "number"),
    ("clean-up", "clean"),
    ("spaces", "replace"),
    ("title-case", "case"),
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
    pub fn starters(self) -> &'static [&'static str] {
        match self {
            Mostly::Photos => &["photos-by-day", "date-prefix", "number"],
            Mostly::Music => &["music", "title-case", "clean-up"],
            Mostly::Video => &["series", "anime", "clean-up"],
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

    /// The steps that deal with it, as recipe text.
    pub fn steps(self) -> &'static str {
        match self {
            Hint::CopyMarks => {
                r#"[[step]]
type = "replace"
find = '(?i)^(copy of |kopie von )|( [-—] (copy|kopie|copia|cópia|copie|kopia|kopija|копия|コピー)| copy| \(\d{1,3}\))+$'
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
            Hint::UnevenNumbers => "[[step]]\ntype = \"pad_numbers\"\ndigits = 2\n",
            Hint::Brackets => "[[step]]\ntype = \"clean\"\ncurly = false\nseparators = \"\"\n",
            Hint::Spaces => "[[step]]\ntype = \"remove\"\ntrim = true\ncollapse_spaces = true\n",
        }
    }

    /// The step type its remedy adds: with one in the recipe already, the
    /// hint is not offered again.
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

    fn fits(self, stem: &str, ext: &str) -> bool {
        let lower = stem.to_lowercase();
        let letters = || stem.chars().filter(|c| c.is_alphabetic());
        match self {
            Hint::CopyMarks => {
                // What file managers append, in the languages of the app.
                const COPY: &[&str] =
                    &["copy", "kopie", "copia", "cópia", "copie", "kopia", "kopija", "копия", "コピー"];
                let appended = lower.rsplit_once(" - ").or_else(|| lower.rsplit_once(" — "));
                lower.starts_with("copy of ")
                    || lower.starts_with("kopie von ")
                    || lower.ends_with(" copy")
                    || appended.is_some_and(|(_, word)| COPY.contains(&word))
                    || (lower.ends_with(')')
                        && lower.rsplit_once(" (").is_some_and(|(_, n)| {
                            let n = n.trim_end_matches(')');
                            !n.is_empty() && n.len() <= 3 && n.bytes().all(|b| b.is_ascii_digit())
                        }))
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

/// The first run of digits in a name, when it isn't a year or a long id.
fn small_number(stem: &str) -> Option<&str> {
    let start = stem.find(|c: char| c.is_ascii_digit())?;
    let run = &stem[start..];
    let run = &run[..run.find(|c: char| !c.is_ascii_digit()).unwrap_or(run.len())];
    (run.len() <= 3).then_some(run)
}

/// The patterns found in the names, with how many show each, most first.
/// A pattern counts when at least three names and a tenth of the batch
/// show it.
pub fn hints<'a>(paths: impl Iterator<Item = &'a Path>) -> Vec<(Hint, usize)> {
    let mut counts = [0usize; Hint::ALL.len()];
    let (mut total, mut short, mut long) = (0usize, 0usize, 0usize);
    for p in paths {
        total += 1;
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("");
        for (i, h) in Hint::ALL.iter().enumerate() {
            if h.fits(stem, ext) {
                counts[i] += 1;
            }
        }
        match small_number(stem).map(str::len) {
            Some(1) => short += 1,
            Some(_) => long += 1,
            None => {}
        }
    }
    // "1" beside "10": the short ones sort wrongly.
    if short > 0 && long > 0 {
        let at = Hint::ALL.iter().position(|h| *h == Hint::UnevenNumbers).unwrap_or(0);
        counts[at] = short;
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
        assert_eq!(found(&["Show [720p] x.mkv", "Show [1080p] y.mkv", "[Grp] Show z.mkv"]), [("brackets", 3)]);
        // Too few, or nothing odd: no hint.
        assert!(found(&["Copy of a.txt", "b.txt", "c.txt"]).is_empty());
        assert!(found(&["Holiday in Rome.jpg", "Dinner at Home.jpg", "Year 2024.jpg"]).is_empty());
    }

    #[test]
    fn every_hint_has_steps_the_engine_accepts_and_that_work() {
        for h in Hint::ALL {
            assert_eq!(Hint::from_id(h.id()), Some(h));
            let text = format!("schema = 1\nname = \"t\"\n{}", h.steps());
            let loaded = edict_engine::recipe::parse(&text).unwrap_or_else(|e| panic!("{}: {e}", h.id()));
            assert!(loaded.runnable(), "{}: {:?}", h.id(), loaded.issues);
            assert_eq!(crate::recipe_edit::kind_of(&loaded.recipe.steps[0]), h.step_kind());
        }
    }

    /// Each remedy changes what its label says and nothing else.
    #[test]
    fn remedies_do_what_they_say() {
        let renamed = |hint: Hint, names: &[&str]| -> Vec<String> {
            let text = format!("schema = 1\nname = \"t\"\n{}", hint.steps());
            let recipe = edict_engine::recipe::parse(&text).unwrap().recipe;
            let items: Vec<edict_engine::Item> = names
                .iter()
                .map(|n| {
                    edict_engine::Item::new(
                        PathBuf::from("/r").join(n),
                        PathBuf::from("/r"),
                        edict_engine::ItemKind::File,
                    )
                })
                .collect();
            let batch = edict_engine::steps::Batch { tz: jiff::tz::TimeZone::UTC, ..Default::default() };
            edict_engine::evaluate(&items, &recipe, &batch)
                .candidates
                .into_iter()
                .map(|c| c.target.unwrap().file_name().unwrap().to_string_lossy().into_owned())
                .collect()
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
        let episodes = batch(&["e1.mkv", "e2.avi", "e3.mp4", "e1.srt"]);
        assert_eq!(mostly(episodes.iter().map(PathBuf::as_path)), Some((Mostly::Video, 3, 4)));
        for kind in [Mostly::Photos, Mostly::Music, Mostly::Video] {
            for name in kind.starters() {
                assert!(GALLERY.iter().any(|(n, _)| n == name), "{name}");
            }
        }
    }
}
