//! Season and episode numbers of series, as names of video files write them.

use std::ops::Range;
use std::path::Path;
use std::sync::LazyLock;

use regex::{Captures, Regex};

use super::found_date;
use super::{Clean, extract::number};
use crate::value::Value;

/// What a name says about the episode in the file.
#[derive(Debug, Clone, PartialEq)]
pub struct Episode {
    pub season: Option<Value>,
    pub episode: Value,
    /// The last one of a file that holds several.
    pub last: Option<Value>,
    /// The text before the numbers.
    pub show: Option<String>,
    /// The text behind them, without resolution, source and codec.
    pub title: Option<String>,
    /// Where the numbers stand in the name.
    pub range: Range<usize>,
}

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid")
}

/// `pattern` between characters that are no Latin letter or digit, so `_` and
/// Japanese text are word breaks here.
fn apart(pattern: &str) -> Regex {
    regex(&format!(r"(?ix)(?:^|[^\p{{Latin}}\p{{N}}])(?<all>(?:{pattern})(?:v\d)?)(?:$|[^\p{{Latin}}\p{{N}}])"))
}

/// The ways to write the numbers, the clearest first.
static FORMS: LazyLock<[Regex; 10]> = LazyLock::new(|| {
    [
        // S01E02, S01E02E03, S01E02-E03, S01E02-03
        apart(
            r"s(?<season>\d{1,4})[\ ._-]{0,3}ep?(?<episode>\d{1,4})
              (?:[\ ._]?-?[\ ._]?ep?(?<last>\d{1,4})|-(?<until>\d{2,3}))*",
        ),
        // S2 - 02, Season 2 - 02
        apart(r"(?:s|season[\ ._]?)(?<season>\d{1,2})[\ ._]+-[\ ._]+(?<episode>\d{2,4})"),
        // 1x02, 1x02-03
        apart(r"(?<season>\d{1,2})x(?<episode>\d{2,4})(?:-(?:\d{1,2}x)?(?<last>\d{2,3}))?"),
        // Season 1 Episode 2, Episode 2, Ep02, E02
        apart(
            r"(?:(?:season|staffel|saison)[\ ._-]{0,2}(?<season>\d{1,3})[\ ,._-]{0,3})?
              (?:(?:episode|épisode|episodio|folge|ep)[\ ._-]{0,2}|e)(?<episode>\d{1,4})",
        ),
        // Show - 02
        regex(r"[ ._]-[ ._]+(?<all>(?<episode>\d{1,4})(?:v\d)?)(?:$|[ _\[(]|\.(?:\D|$))"),
        // 02 - Title, 02 Title
        regex(r"^(?<all>(?<episode>\d{1,3})(?:v\d)?)(?:$| ?[._-])"),
        regex(r"^(?<all>(?<episode>0\d{1,2})) "),
        // Show 02
        regex(r"(?:[ _]|[^\d]\.)(?<all>(?<episode>\d{1,3})(?:v\d)?)(?:$|[ ._]*[\[(])"),
        // Show 1100, but neither "IMG 1234" nor "Movie 1080"
        regex(r"\p{Ll} (?<all>(?<episode>1(?:0(?:[0-79]\d|8[1-9])|[1-8]\d\d))(?:v\d)?)(?:$|[ ._]*[\[(])"),
        // Show (0930)
        regex(r"(?<all>\((?<episode>0\d{2,3}|1[0-8]\d{2})\))"),
    ]
});

/// The episode in `stem`, if it has one.
pub fn find(stem: &str) -> Option<Episode> {
    let date = found_date::find(stem).map(|(_, range)| range);
    let of_date = |r: &Range<usize>| date.as_ref().is_some_and(|d| r.start < d.end && d.start < r.end);
    FORMS.iter().find_map(|form| {
        let c = form.captures_iter(stem).find(|c| {
            let year = c.name("season").is_none() && matches!(c["episode"].parse(), Ok(1900..=2099));
            !year && !c.name("all").is_some_and(|m| of_date(&m.range()))
        })?;
        Some(read(stem, &c))
    })
}

fn read(stem: &str, c: &Captures<'_>) -> Episode {
    let group = |name| c.name(name).map(|m| number(m.as_str()));
    let range = c.name("all").map_or(0..0, |m| m.range());
    let episode = number(&c["episode"]);
    let last = group("last").or_else(|| group("until")).filter(|l| l.as_int() > episode.as_int());
    Episode {
        season: group("season"),
        show: tidy(&stem[..range.start]),
        title: tidy(&stem[range.end..]).and_then(|t| without_release_tags(&t)),
        episode,
        last,
        range,
    }
}

/// Text as words: no `[tags]`, and spaces where dots or underscores stood.
fn tidy(s: &str) -> Option<String> {
    let trimmed = s.trim_matches(|c: char| c.is_whitespace() || "-_.,".contains(c));
    let separators = if trimmed.contains(char::is_whitespace) { "_" } else { "_." };
    let s = Clean { separators: separators.into(), ..Clean::default() }.clean(trimmed);
    let s = s.trim_end_matches([' ', '-', '(', '[']);
    (!s.is_empty()).then(|| s.to_owned())
}

/// Cuts `title` where the description of the video begins: `1080p`,
/// `WEB-DL`, `x264` and what follows.
fn without_release_tags(title: &str) -> Option<String> {
    static TAGS: LazyLock<Regex> = LazyLock::new(|| {
        regex(
            r"(?ix)(?:^|[\ (.])(?:\d{3,4}[pi]|[48]k|uhd|[hp]dtv|web[\ -]?(?:dl|rip)|blu-?ray|b[dr]-?rip|dvd-?(?:rip|scr)?
              |remux|hdr(?:10)?|[xh][\ .]?26[45]|hevc|avc|av1|xvid|divx|aac\d?|e?ac3|ddp?\d|dts|10-?bit
              |(?-i:WEB|PROPER|REPACK|INTERNAL))(?:$|[^\p{L}\p{N}].*)",
        )
    });
    // Languages and editions stand right before the tags.
    static BEFORE: LazyLock<Regex> = LazyLock::new(|| {
        regex(r"(?:^| )(?:German|GERMAN|ENGLISH|FRENCH|MULTi|MULTI|DL|DUBBED|SUBBED|AMZN|NF|DSNP|ATVP|HULU)$")
    });
    let Some(tags) = TAGS.find(title) else { return Some(title.to_owned()) };
    let mut rest = &title[..tags.start()];
    while let Some(m) = BEFORE.find(rest) {
        rest = &rest[..m.start()];
    }
    let rest = rest.trim_end_matches([' ', '-', '(', '.']);
    (!rest.is_empty()).then(|| rest.to_owned())
}

static SEASON_FOLDER: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)^(?:(?:season|series|staffel|saison|temporada|stagione|sezona?|сезон|s)[ ._-]*(?<season>\d{1,3})|specials?)$",
    )
});

/// The show and the season a file belongs to by its folders:
/// `Show/Season 1/01.mkv`. Specials are season 0.
pub fn folders(file: &Path) -> (Option<String>, Option<Value>) {
    let mut names = file.ancestors().skip(1).filter_map(|p| p.file_name()?.to_str());
    let Some(parent) = names.next() else { return (None, None) };
    match SEASON_FOLDER.captures(parent) {
        Some(c) => {
            (names.next().map(str::to_owned), Some(c.name("season").map_or(Value::Int(0), |m| number(m.as_str()))))
        }
        None => (Some(parent.to_owned()), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Season, first and last episode (0: none), show and title.
    fn found(stem: &str) -> Option<(i64, i64, i64, String, String)> {
        let int = |v: Option<Value>| v.and_then(|v| v.as_int()).unwrap_or(0);
        let e = find(stem)?;
        let (show, title) = (e.show.unwrap_or_default(), e.title.unwrap_or_default());
        Some((int(e.season), int(Some(e.episode)), int(e.last), show, title))
    }

    #[test]
    fn numbers_show_and_title() {
        for (stem, season, first, last, show, title) in [
            ("Show.S01E04.Fourth", 1, 4, 0, "Show", "Fourth"),
            ("My_Show_S01E02", 1, 2, 0, "My Show", ""),
            ("Show.S01E03_720p", 1, 3, 0, "Show", ""),
            ("Show S01E04E05", 1, 4, 5, "Show", ""),
            ("Show S01E06-E07 Two", 1, 6, 7, "Show", "Two"),
            ("Show.S01E06-07", 1, 6, 7, "Show", ""),
            ("Show S01E01E02E03", 1, 1, 3, "Show", ""),
            ("Show - s1e2 - Pilot (Part 1)", 1, 2, 0, "Show", "Pilot (Part 1)"),
            ("The.Office.US.S02E01.The.Dundies.1080p.WEB-DL.x264-GRP", 2, 1, 0, "The Office US", "The Dundies"),
            ("Dark.S01E01.Geheimnisse.German.DL.1080p.WEB.x264", 1, 1, 0, "Dark", "Geheimnisse"),
            ("Show Name - 1x02-03 - Title", 1, 2, 3, "Show Name", "Title"),
            ("Show (2019) S01E02v2 [1080p][ABCD1234]", 1, 2, 0, "Show (2019)", ""),
            ("Season 2 Episode 11 - Home", 2, 11, 0, "", "Home"),
            ("Tatort Folge 7", 0, 7, 0, "Tatort", ""),
            ("Ep03", 0, 3, 0, "", ""),
            ("[SubsPlease] One Piece - 1071 (1080p) [ABCD1234]", 0, 1071, 0, "One Piece", ""),
            ("[Grp]_Mob_Psycho_100_-_05v2_[720p]", 0, 5, 0, "Mob Psycho 100", ""),
            ("Hunter x Hunter (2011) - 148", 0, 148, 0, "Hunter x Hunter (2011)", ""),
            ("86 - 05", 0, 5, 0, "86", ""),
            ("05 - The Title", 0, 5, 0, "", "The Title"),
            ("05", 0, 5, 0, "", ""),
            ("05 The Title", 0, 5, 0, "", "The Title"),
            ("Show 12 [720p]", 0, 12, 0, "Show", ""),
            ("進撃の巨人S01E05", 1, 5, 0, "進撃の巨人", ""),
            ("Кухня.S01E03.Серия", 1, 3, 0, "Кухня", "Серия"),
        ] {
            let expected = (season, first, last, show.to_owned(), title.to_owned());
            assert_eq!(found(stem), Some(expected), "{stem}");
        }
    }

    #[test]
    fn names_without_an_episode() {
        for stem in [
            "holiday",
            "1920x1080 sample",
            "IMG_0042",
            "VID_20240715_143005",
            "2024-07-15 beach",
            "15.07.2024",
            "Blade Runner 2049",
            "Movie - 1999",
            "Movie.DD5.1",
            "Movie 1080",
            "IMG 1234",
            "photo (12)",
        ] {
            assert_eq!(find(stem), None, "{stem}");
        }
    }

    #[test]
    fn folders_name_the_show_and_the_season() {
        let dark = Some("Dark".to_owned());
        assert_eq!(folders(Path::new("/tv/Dark/Season 2/01.mkv")), (dark.clone(), Some(Value::Int(2))));
        assert_eq!(folders(Path::new("/tv/Dark/Specials/01.mkv")), (dark.clone(), Some(Value::Int(0))));
        assert_eq!(folders(Path::new("/tv/Dark/01.mkv")), (dark, None));
        assert_eq!(folders(Path::new("/01.mkv")), (None, None));
    }
}
