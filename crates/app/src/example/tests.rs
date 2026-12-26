use edict_engine::counter::Pad;
use edict_engine::steps::{DATE_FORMATS, Place, StepConfig};

use super::*;
use crate::recipe_edit;

fn facts() -> Facts {
    Facts {
        stem: "IMG_0042".into(),
        ext: "jpg".into(),
        index: 2,
        values: vec![("exif.model".into(), "EOS R6".into()), ("parent".into(), "Lisbon".into())],
        dates: DATE_FORMATS
            .iter()
            .map(|f| {
                let d = jiff::civil::date(2024, 7, 14).at(10, 22, 33, 0);
                ("best.date".to_owned(), (*f).to_owned(), d.strftime(f).to_string())
            })
            .collect(),
        ..Default::default()
    }
}

fn named(stem: &str, index: usize) -> Facts {
    Facts { stem: stem.into(), ext: "jpg".into(), index, ..Default::default() }
}

fn kinds(p: &Proposal) -> Vec<&'static str> {
    p.recipe.steps.iter().map(recipe_edit::kind_of).collect()
}

fn text(p: &Proposal) -> String {
    edict_engine::recipe::save("", &p.recipe).unwrap()
}

/// The custom-name patterns proposed, in order.
fn patterns(got: &[Proposal]) -> Vec<String> {
    got.iter()
        .filter(|p| p.shape != Shape::Steps)
        .filter_map(|p| {
            p.recipe.steps.iter().find_map(|s| match s {
                StepConfig::Template(t) => Some(t.pattern.clone()),
                _ => None,
            })
        })
        .collect()
}

#[test]
fn a_date_in_front_and_a_number_behind() {
    let got = propose(&facts(), "2024-07-14 IMG_0042 - 003.jpg");
    assert_eq!(got.iter().map(|p| p.shape).collect::<Vec<_>>(), [Shape::Steps, Shape::Template, Shape::FixedNumbers]);
    let steps = &got[0];
    assert_eq!(kinds(steps), ["date", "number"]);
    let [StepConfig::Date(date), StepConfig::Number(number)] = &steps.recipe.steps[..] else { unreachable!() };
    assert_eq!((&*date.format, date.position, &*date.separator), ("%Y-%m-%d", Place::Start, " "));
    // The third file gets 003: counting starts at 1.
    assert_eq!((number.start, number.digits, &*number.separator), (1, Pad::Width(3), " - "));
    let template = &got[1];
    assert!(text(template).contains("{best.date:%Y-%m-%d} {stem} - {n:03}"), "{}", text(template));
    assert_eq!(template.recipe.counters[0].start, 1);
    assert!(text(&got[2]).contains("{stem} - 003"));
}

#[test]
fn values_case_and_a_whole_new_name() {
    // A value of the file, then the name in lower case.
    let got = propose(&facts(), "EOS R6_img_0042.jpg");
    assert_eq!(kinds(&got[0]), ["case", "info"]);
    assert!(text(&got[0]).contains("field = \"camera_model\"") && text(&got[0]).contains("separator = \"_\""));
    // Nothing of the old name is kept: only a template can do that.
    let got = propose(&facts(), "Lisbon 2024 (EOS R6).jpg");
    assert_eq!(got.len(), 1);
    assert!(text(&got[0]).contains("pattern = \"{parent} {best.date:%Y} ({exif.model})\""), "{}", text(&got[0]));
}

#[test]
fn extensions_and_no_change() {
    assert!(propose(&facts(), "IMG_0042.jpg").is_empty());
    assert!(propose(&facts(), "  ").is_empty());
    let got = propose(&facts(), "IMG_0042.JPG");
    assert_eq!(kinds(&got[0]), ["extension"]);
    let got = propose(&facts(), "holiday IMG_0042.jpeg");
    assert_eq!(kinds(&got[0]), ["insert", "extension"]);
    assert!(text(&got[0]).contains("set = \"jpeg\""));
}

#[test]
fn a_dot_in_the_name_is_not_an_extension() {
    assert_eq!(full_name("Album v1.5", "mp3"), "Album v1.5.mp3");
    assert_eq!(full_name("Mr.Smith", "mp3"), "Mr.Smith.mp3");
    assert_eq!(full_name(" Album ", "mp3"), "Album.mp3");
    assert_eq!(full_name("Album.MP3", "mp3"), "Album.MP3");
    assert_eq!(full_name("Album.flac", "mp3"), "Album.flac");
    assert_eq!(full_name("backup.tar.gz", "tar.gz"), "backup.tar.gz");
    assert_eq!(full_name("notes 1.5", ""), "notes 1.5");
    assert_eq!(full_name("", "mp3"), "");
    assert_eq!(split("v1.5.mp3", "mp3"), ("v1.5", Some("mp3")));
    assert_eq!(split("naïve–é", "jpg"), ("naïve–é", None));
    // No step touches the extension.
    let got = propose(&named("Album", 0), &full_name("Album v1.5", "jpg"));
    assert!(!got.is_empty() && got.iter().all(|p| !kinds(p).contains(&"extension")), "{got:#?}");
}

#[test]
fn underscores_become_spaces_and_tags_stay() {
    let got = propose(&named("Show_[1080p]", 0), "Show [1080p].jpg");
    assert_eq!(kinds(&got[0]), ["clean"]);
    let t = text(&got[0]);
    assert!(t.contains("square = false") && t.contains("curly = false"), "{t}");
}

/// The number in the name is written anew with more digits and used
/// again as the episode; the season stays as typed. Other readings
/// (counting, all fixed) follow.
#[test]
fn the_number_in_the_name_is_reused_and_a_season_stays() {
    let got = propose(&named("oldname-01", 0), "oldname-0001_S01E01.jpg");
    let p = patterns(&got);
    assert_eq!(p[0], "{part.raw1}{part.number1|num:04}_S01E{part.number1|num:02}", "{p:#?}");
    assert_eq!(kinds(&got[0]), ["extract", "template"]);
    assert!(text(&got[0]).contains(r"(?<raw1>\D*)(?<number1>\d+)"), "{}", text(&got[0]));
    assert_eq!(
        got[0].notes.iter().map(|n| (n.text.as_str(), n.kind)).collect::<Vec<_>>(),
        [("0001", "name"), ("01", "fixed"), ("01", "name")]
    );
    // Counting episodes, a counting season, and everything as typed are offered too.
    assert!(p.contains(&"{part.raw1}{part.number1|num:04}_S01E{n:02}".to_owned()), "{p:#?}");
    assert!(p.contains(&"{part.raw1}{n:04}_S{n:02}E{n:02}".to_owned()), "{p:#?}");
    assert!(p.contains(&"{part.raw1}0001_S01E01".to_owned()), "{p:#?}");
}

#[test]
fn two_numbers_count_apart_and_text_pieces_move() {
    // Third file: 010 counts from 8, 03 from 1; two counters.
    let got = propose(&named("clip", 2), "show 010 - part 03.jpg");
    let both = got
        .iter()
        .find(|p| patterns(std::slice::from_ref(p)) == ["show {n:03} - part {n.b:02}"])
        .expect("two counters");
    assert_eq!(
        both.recipe.counters.iter().map(|c| (c.name.clone(), c.start)).collect::<Vec<_>>(),
        [(None, 8), (Some("b".into()), 1)]
    );
    // Text before and after the number changes places, without its separators.
    let got = propose(&named("Artist - 07 - Title", 0), "07. Title (Artist).jpg");
    assert_eq!(patterns(&got)[0], "{part.number1|num:02}. {part.text2} ({part.text1})");
    assert!(
        text(&got[0]).contains(r"^[ ._\-]*(?<text1>\D*?)[ ._\-]*(?<number1>\d+)[ ._\-]*(?<text2>\D*?)[ ._\-]*$"),
        "{}",
        text(&got[0])
    );
    // Only the last of several numbers: found from the end.
    let got = propose(&named("2 Fast 2 Furious - 12", 0), "Episode 012.jpg");
    assert!(text(&got[0]).contains(r"(?<number3>\d+)\D*$"), "{}", text(&got[0]));
    assert_eq!(patterns(&got)[0], "Episode {part.number3|num:03}");
}

#[test]
fn numbers_glued_to_words_stay_first() {
    let got = propose(&named("song", 4), "song mp3.jpg");
    assert_eq!(got[0].notes, [Note { text: "3".into(), kind: "fixed", start: 0 }]);
    // Leading zeros dropped from the name's number.
    let got = propose(&named("track007", 0), "7 track.jpg");
    assert_eq!(patterns(&got)[0], "{part.number1|num} {part.raw1}");
}

#[test]
fn months_and_days_are_told_apart_by_the_other_names() {
    let first = |siblings: &[&str]| {
        let facts = Facts { siblings: siblings.iter().map(|s| (*s).into()).collect(), ..named("03-04-2024", 0) };
        text(&propose(&facts, "2024-03.jpg")[0])
    };
    let month_first = r"(?<month>0[1-9]|1[0-2])[ ._\-](?<day>";
    assert!(first(&["07-15-2024"]).contains(month_first));
    // With a day in front elsewhere, "03" is no month.
    assert!(!first(&["15-07-2024"]).contains(month_first));
}

proptest::proptest! {
    /// Whatever stands in a name, it is read without a crash.
    #[test]
    fn any_name_can_be_read(
        stem in r"([a-zA-Zäß千\[\]()., _–-]{0,6}|[0-9]{1,8}|2024-?0[1-9]-?1[0-9]|S0[1-9]E1|1080p){0,6}",
        wanted in r"([a-zA-Zäß千\[\](){}., _–-]{0,6}|[0-9]{1,20}|2024-?0[1-9]-?1[0-9]){0,5}",
        siblings in proptest::collection::vec("[a-z0-9 -]{0,12}", 0..4),
    ) {
        propose(&Facts { stem, ext: "jpg".into(), siblings, ..facts() }, &wanted);
    }
}
