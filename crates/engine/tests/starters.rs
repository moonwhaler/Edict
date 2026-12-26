//! The built-in recipes on names as people have them.

#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use edict_engine::fs::FakeFs;
use edict_engine::metadata::{Family, MetaRecord, MetaSource, MetaValue};
use edict_engine::pipeline::{evaluate, prepare};
use edict_engine::recipe::Recipe;
use edict_engine::steps::Batch;
use edict_engine::value::Value;
use edict_engine::{Item, ItemKind, library, plan};

/// The date taken of some files, by name, and tags of songs.
struct Meta(HashMap<&'static str, (Family, MetaRecord)>);

impl MetaSource for Meta {
    fn read(&self, path: &Path, family: Family) -> io::Result<Option<Arc<MetaRecord>>> {
        let found = self.0.get(path.file_name().unwrap().to_str().unwrap()).filter(|(f, _)| *f == family);
        Ok(found.map(|(_, record)| Arc::new(record.clone())))
    }
}

fn starter(name: &str) -> Recipe {
    let entry = library::starters().into_iter().find(|e| e.id == format!("starter:{name}")).unwrap();
    entry.loaded.unwrap().recipe
}

/// The new paths below `/tv` that the starter gives the files, companions in
/// the folder included, sorted by the old ones. The files get along with each
/// other and with what is on disk.
fn renamed_with(starter: &str, names: &[&str], meta: Meta) -> Vec<String> {
    let recipe = self::starter(starter);
    let fs = Arc::new(FakeFs::new(false));
    let mut items = Vec::new();
    for name in names {
        fs.add_file(format!("/tv/{name}"), 1);
        items.push(Item::new(format!("/tv/{name}").into(), "/tv".into(), ItemKind::File));
    }
    let batch = Batch { tz: jiff::tz::TimeZone::UTC, fs: fs.clone(), meta: Some(Arc::new(meta)), ..Default::default() };
    let prepared = prepare(items, &recipe, &batch, &Default::default(), &AtomicBool::new(false), &|_, _| {});
    let candidates = evaluate(&prepared.unwrap().unwrap().items, &recipe, &batch).candidates;
    let plan = plan::build(&*fs, &candidates);
    assert!(plan.is_clean(), "{starter}: {:?}", plan.rows);
    let mut out: Vec<_> = candidates.into_iter().map(|c| (c.source, c.target.unwrap())).collect();
    out.sort_by_key(|(source, _)| names.iter().position(|n| source == &Path::new("/tv").join(n)));
    out.into_iter().map(|(_, t)| t.strip_prefix("/tv").unwrap().to_str().unwrap().to_owned()).collect()
}

fn renamed(starter: &str, names: &[&str]) -> Vec<String> {
    renamed_with(starter, names, Meta(HashMap::new()))
}

/// Checks pairs of old and new names, all files in one batch.
fn check(starter: &str, pairs: &[(&str, &str)]) {
    let (old, new): (Vec<&str>, Vec<&str>) = pairs.iter().copied().unzip();
    assert_eq!(renamed(starter, &old), new, "{starter}");
}

/// A second run over the new names changes nothing.
fn settles(starter: &str, pairs: &[(&str, &str)]) {
    check(starter, pairs);
    let new: Vec<&str> = pairs.iter().map(|(_, n)| *n).collect();
    assert_eq!(renamed(starter, &new), new, "{starter}, a second time");
}

#[test]
fn series_keep_their_numbers_and_subtitles() {
    settles(
        "series",
        &[
            ("Show.S01E01.Pilot.1080p.WEB-DL.x264-GRP.mkv", "Show - S01E01 - Pilot.mkv"),
            ("Show.S01E01.Pilot.1080p.WEB-DL.x264-GRP.srt", "Show - S01E01 - Pilot.srt"),
            ("Show.S01E01.Pilot.1080p.WEB-DL.x264-GRP.en.srt", "Show - S01E01 - Pilot.en.srt"),
            ("Show.S01E04.Fourth.mkv", "Show - S01E04 - Fourth.mkv"),
            ("Show.S01E04.Fourth.de.forced.ass", "Show - S01E04 - Fourth.de.forced.ass"),
            ("Show.S01E10.Tenth.mkv", "Show - S01E10 - Tenth.mkv"),
            ("Show.S01E11E12.mkv", "Show - S01E11-E12.mkv"),
            ("Show_S02E01_720p.mp4", "Show - S02E01.mp4"),
            ("Show - 2x02 - Two.avi", "Show - S02E02 - Two.avi"),
            ("Кухня.S01E03.Серия.mkv", "Кухня - S01E03 - Серия.mkv"),
            ("進撃の巨人 S01E05.mkv", "進撃の巨人 - S01E05.mkv"),
        ],
    );
    // The folders say what the names leave out.
    settles(
        "series",
        &[
            ("Dark/Season 2/01 - Beginnings.mkv", "Dark/Season 2/Dark - S02E01 - Beginnings.mkv"),
            ("Dark/Season 2/E03.mkv", "Dark/Season 2/Dark - S02E03.mkv"),
            ("Lost/S01E07.mkv", "Lost/Lost - S01E07.mkv"),
        ],
    );
    // A year as the season, and the season before a dash.
    settles(
        "series",
        &[
            ("Show.S2024E01.mkv", "Show - S2024E01.mkv"),
            ("[Grp] Frieren S2 - 08 (1080p).mkv", "Frieren - S02E08.mkv"),
            ("Mushishi Season 2 - 03.mkv", "Mushishi - S02E03.mkv"),
        ],
    );
}

#[test]
fn series_without_numbers_are_counted() {
    check(
        "series",
        &[
            ("Lost/Alpha.mkv", "Lost/Lost - S01E01.mkv"),
            ("Lost/Alpha.srt", "Lost/Lost - S01E01.srt"),
            ("Lost/Beta.mkv", "Lost/Lost - S01E02.mkv"),
            ("Dark/Season 2/Alpha.mkv", "Dark/Season 2/Dark - S02E01.mkv"),
            ("Dark/Season 3/Alpha.mkv", "Dark/Season 3/Dark - S03E01.mkv"),
        ],
    );
}

#[test]
fn anime_keeps_overall_and_season_numbers() {
    settles(
        "anime",
        &[
            ("[SubsPlease] One Piece - 1071 (1080p) [ABCD1234].mkv", "One Piece (1071) - S01E1071.mkv"),
            ("[SubsPlease] One Piece - 1073v2 (1080p) [ABCD1234].mkv", "One Piece (1073) - S01E1073.mkv"),
            ("[SubsPlease] One Piece - 1073v2 (1080p) [ABCD1234].en.ass", "One Piece (1073) - S01E1073.en.ass"),
            ("One Piece (0929) - S21E038 - Title.mkv", "One Piece (0929) - S21E038 - Title.mkv"),
            ("Mob_Psycho_100_-_05_[720p].mkv", "Mob Psycho 100 (0005) - S01E005.mkv"),
            ("Mob.Psycho.100.S02E03.1080p.mkv", "Mob Psycho 100 - S02E003.mkv"),
            ("Hunter x Hunter (2011) - 148.mkv", "Hunter x Hunter (2011) (0148) - S01E148.mkv"),
            ("One Piece (0930).mkv", "One Piece (0930) - S01E930.mkv"),
            ("One Piece (0931) - Title [1080p].mkv", "One Piece (0931) - S01E931 - Title.mkv"),
            ("One Piece (0932) - E05.mkv", "One Piece (0932) - S01E005.mkv"),
            ("One Piece S21E039 (0933).mkv", "One Piece (0933) - S21E039.mkv"),
            ("Frieren S2 - 08.mkv", "Frieren - S02E008.mkv"),
            ("Detective Conan 1100.mkv", "Detective Conan (1100) - S01E1100.mkv"),
        ],
    );
    check(
        "anime",
        &[
            ("Naruto/Alpha.mkv", "Naruto/Naruto (0001) - S01E001.mkv"),
            ("Naruto/Beta.mkv", "Naruto/Naruto (0002) - S01E002.mkv"),
        ],
    );
}

#[test]
fn clean_up_removes_clutter_and_keeps_meaning() {
    settles(
        "clean-up",
        &[
            ("The Matrix (1999) [1080p].mkv", "The Matrix (1999).mkv"),
            ("photo (1).jpg", "photo (1).jpg"),
            ("photo (2).jpg", "photo (2).jpg"),
            ("Copy of plan.txt", "plan.txt"),
            ("report - Copy.pdf", "report.pdf"),
            ("Rechnung - Kopie (2).pdf", "Rechnung.pdf"),
            ("notes (copy).txt", "notes.txt"),
            ("Report_v1.2.3.pdf", "Report v1.2.3.pdf"),
            ("Show.Name.S01E01.1080p.mkv", "Show Name S01E01 1080p.mkv"),
            ("Mr. Robot_01.mkv", "Mr. Robot 01.mkv"),
            ("my_file [HD] {web}.txt", "my file.txt"),
            ("Lullaby (Live).mp3", "Lullaby (Live).mp3"),
            ("Amélie_(2001).mkv", "Amélie (2001).mkv"),
            ("Сталкер (1979).mkv", "Сталкер (1979).mkv"),
            ("千と千尋の神隠し.mkv", "千と千尋の神隠し.mkv"),
        ],
    );
    check("clean-up", &[("what?.txt", "what_.txt")]);
}

#[test]
fn spaces_replace_separators_between_words() {
    settles(
        "spaces",
        &[
            ("my_summer_trip.jpg", "my summer trip.jpg"),
            ("Report_v1.2.3.pdf", "Report v1.2.3.pdf"),
            ("cable_3.5mm.txt", "cable 3.5mm.txt"),
            ("Show.Name.S01E01.[720p].mkv", "Show Name S01E01 [720p].mkv"),
            ("scan.2024.07.15.final.pdf", "scan 2024.07.15 final.pdf"),
        ],
    );
}

#[test]
fn title_case_and_extensions() {
    settles(
        "title-case",
        &[
            ("the dark side.mp3", "The Dark Side.mp3"),
            ("NASA report on DNA.pdf", "Nasa Report On DNA.pdf"),
            ("show s01e02.mkv", "Show S01E02.mkv"),
            ("война и мир.txt", "Война И Мир.txt"),
        ],
    );
    settles("extensions", &[("A.JPEG", "A.jpg"), ("b.TIFF", "b.tif"), ("Dr. Smith Notes", "Dr. Smith Notes")]);
}

#[test]
fn numbers_in_front_or_with_a_new_name() {
    check("number", &[("a.jpg", "1 - a.jpg"), ("b.jpg", "2 - b.jpg")]);
    let taken = |date: &str| {
        let date = MetaValue::Naive(date.parse().unwrap());
        (Family::Image, MetaRecord::from([("exif.date", date)]))
    };
    let meta = || {
        Meta(HashMap::from([
            ("IMG_9.CR3", taken("2024-07-15T10:00:00")),
            ("DSC_1.jpg", taken("2024-07-15T12:00:00")),
            ("IMG_10.jpg", taken("2024-07-15T11:00:00")),
        ]))
    };
    assert_eq!(
        renamed_with("new-name", &["Rome/DSC_1.jpg", "Rome/IMG_9.CR3", "Rome/IMG_9.JPG", "Rome/IMG_10.jpg"], meta()),
        ["Rome/Rome 003.jpg", "Rome/Rome 001.CR3", "Rome/Rome 001.JPG", "Rome/Rome 002.jpg"]
    );
    assert_eq!(renamed_with("date-prefix", &["DSC_1.jpg"], meta()), ["2024-07-15 DSC_1.jpg"]);
}

#[test]
fn photos_and_music_go_into_folders() {
    let song = MetaRecord::from([
        ("audio.artist", Value::Str("AC/DC".into()).into()),
        ("audio.album", Value::Str("Back in Black".into()).into()),
        ("audio.title", Value::Str("Hells Bells".into()).into()),
        ("audio.track", Value::Int(1).into()),
    ]);
    let meta = Meta(HashMap::from([("t.flac", (Family::Audio, song))]));
    assert_eq!(renamed_with("music", &["t.flac"], meta), ["AC_DC/Back in Black/01 Hells Bells.flac"]);
    let date = MetaValue::Naive("2024-07-15T10:00:00".parse().unwrap());
    let meta = Meta(HashMap::from([("IMG_1.jpg", (Family::Image, MetaRecord::from([("exif.date", date)])))]));
    assert_eq!(
        renamed_with("photos-by-day", &["IMG_1.jpg", "IMG_1.xmp"], meta),
        ["2024/2024-07-15/IMG_1.jpg", "2024/2024-07-15/IMG_1.xmp"]
    );
}

/// Without a date taken, the date of the file counts; only a song tagged with
/// a year alone has no best date.
#[test]
fn the_date_of_the_file_is_the_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let year = MetaRecord::from([("audio.year", Value::Int(1959).into())]);
    let meta = Meta(HashMap::from([("year.mp3", (Family::Audio, year))]));
    let batch = Batch { tz: jiff::tz::TimeZone::UTC, meta: Some(Arc::new(meta)), ..Default::default() };
    let recipe = starter("date-prefix");
    let last_year = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_721_000_000);
    let item = |name: &str| {
        let path = dir.path().join(name);
        std::fs::File::create(&path).unwrap().set_modified(last_year).unwrap();
        Item::new(path, dir.path().into(), ItemKind::File)
    };
    let best = |item: &Item| batch.tokens(item).resolve("best.date", None, &batch.tz);
    let (song, untagged, photo) = (item("year.mp3"), item("untagged.mp3"), item("trip.jpg"));
    assert!(best(&song).is_missing());
    assert!(!best(&untagged).is_missing());
    let target = evaluate(&[photo], &recipe, &batch).candidates.remove(0).target.unwrap();
    assert_eq!(target.file_name().unwrap(), "2024-07-14 trip.jpg");
}
