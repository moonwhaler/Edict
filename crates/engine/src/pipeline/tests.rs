use super::*;
use crate::recipe::{Phase, parse};
use crate::value::Value;

fn items(names: &[&str]) -> Vec<Item> {
    names.iter().map(|n| Item::new(format!("/r/{n}").into(), "/r".into(), ItemKind::File)).collect()
}

fn targets(recipe: &str, names: &[&str]) -> Vec<String> {
    let l = parse(recipe).unwrap();
    assert!(l.runnable(), "{:?}", l.issues);
    let batch = Batch { tz: jiff::tz::TimeZone::UTC, ..Default::default() };
    evaluate(&items(names), &l.recipe, &batch)
        .candidates
        .into_iter()
        .map(|c| match c.target {
            Ok(p) => p.strip_prefix("/r").unwrap().to_string_lossy().replace('\\', "/"),
            Err(e) => format!("ERR {e:?}"),
        })
        .collect()
}

#[test]
fn clear_then_build_a_new_name() {
    let r =
        "schema = 1\nname = \"x\"\n[[step]]\ntype = \"clear\"\n[[step]]\ntype = \"insert\"\ntext = \"photo {n:2}\"\n";
    assert_eq!(targets(r, &["IMG_7.JPG", "x.tar.gz"]), ["photo 01.JPG", "photo 02.tar.gz"]);
    // Nothing added after clearing: only the extension would be left.
    let r = "schema = 1\nname = \"x\"\n[[step]]\ntype = \"clear\"\n";
    assert_eq!(targets(r, &["a.jpg"]), ["ERR [EmptyName]"]);
}

fn items_at(paths: &[&str]) -> Vec<Item> {
    paths.iter().map(|n| Item::new(format!("/r/{n}").into(), "/r".into(), ItemKind::File)).collect()
}

fn targets_at(recipe: &str, paths: &[&str]) -> Vec<String> {
    let l = parse(recipe).unwrap();
    assert!(l.runnable(), "{:?}", l.issues);
    let batch = Batch { tz: jiff::tz::TimeZone::UTC, ..Default::default() };
    evaluate(&items_at(paths), &l.recipe, &batch)
        .candidates
        .into_iter()
        .map(|c| match c.target {
            Ok(p) => p.strip_prefix("/r").unwrap().to_string_lossy().replace('\\', "/"),
            Err(e) => format!("ERR {e:?}"),
        })
        .collect()
}

const HEAD: &str = "schema = 1\nname = \"x\"\n";

#[test]
fn number_step_counts_pads_and_restarts() {
    let r = format!("{HEAD}[[step]]\ntype = \"number\"\n");
    let names: Vec<String> = (1..=10).map(|i| format!("f{i}.txt")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let t = targets_at(&r, &refs);
    assert_eq!(t[0], "01 f1.txt");
    assert_eq!(t[9], "10 f10.txt");

    let r = format!(
        "{HEAD}[[step]]\ntype = \"number\"\ndigits = 3\nposition = \"end\"\nseparator = \"_\"\nreset = \"folder\"\nstart = 5\nincrement = 5\n"
    );
    assert_eq!(targets_at(&r, &["a/x.txt", "a/y.txt", "b/z.txt"]), ["a/x_005.txt", "a/y_010.txt", "b/z_005.txt"]);

    let r = format!("{HEAD}[[step]]\ntype = \"number\"\nstyle = \"roman_upper\"\ndigits = 0\nposition = \"replace\"\n");
    assert_eq!(targets_at(&r, &["a.txt", "b.txt"]), ["I.txt", "II.txt"]);
}

#[test]
fn evaluation_counts_what_each_condition_left_out() {
    let r = format!(
        "{HEAD}[[step]]\ntype = \"case\"\nmode = \"upper\"\nwhen = \"ext == 'jpg'\"\n[[step]]\ntype = \"number\"\n"
    );
    let l = parse(&r).unwrap();
    let batch = Batch { tz: jiff::tz::TimeZone::UTC, ..Default::default() };
    let e = evaluate(&items_at(&["a.jpg", "b.txt", "c.txt"]), &l.recipe, &batch);
    assert_eq!(e.skipped, [2, 0]);
}

#[test]
fn number_step_with_a_condition_has_no_gaps() {
    let r = format!("{HEAD}[[step]]\ntype = \"number\"\nwhen = \"ext == 'jpg'\"\n");
    assert_eq!(targets_at(&r, &["a.jpg", "b.txt", "c.jpg"]), ["1 a.jpg", "b.txt", "2 c.jpg"]);
    // Two number steps keep separate sequences, also when one is disabled.
    let r = format!(
        "{HEAD}[[step]]\ntype = \"number\"\nenabled = false\n[[step]]\ntype = \"number\"\nstart = 7\n[[step]]\ntype = \"number\"\nposition = \"end\"\n"
    );
    assert_eq!(targets_at(&r, &["a.txt", "b.txt"]), ["7 a 1.txt", "8 b 2.txt"]);
}

/// The condition looks at the original name once: what earlier steps do to
/// the name neither stops a numbered file nor leaves a gap.
#[test]
fn a_number_step_decides_on_the_original_name() {
    let step = |when: &str| {
        format!(
            "{HEAD}[[step]]\ntype = \"extension\"\nmap = {{ jpeg = \"jpg\" }}\n[[step]]\ntype = \"number\"\nwhen = \"{when}\"\n"
        )
    };
    let names = ["a.jpeg", "b.jpg", "c.jpeg"];
    assert_eq!(targets_at(&step("ext == 'jpg'"), &names), ["a.jpg", "1 b.jpg", "c.jpg"]);
    assert_eq!(targets_at(&step("ext == 'jpeg'"), &names), ["1 a.jpg", "b.jpg", "2 c.jpg"]);
    let l = parse(&step("ext == 'jpeg'")).unwrap();
    assert_eq!(evaluate(&items_at(&names), &l.recipe, &Batch::default()).skipped, [0, 1]);
    // A missing value is a problem of the row, as in every step.
    let t = targets_at(&step("audio.year > 2000"), &["a.mp3"]);
    assert!(t[0].contains("MissingValue { token: \"audio.year\", step: Some(1) }"), "{t:?}");
}

/// A long-running show counts twice in one name: every episode ever
/// made, and the episode within its season, each with its own start and
/// number of digits.
#[test]
fn two_number_steps_give_overall_and_season_episode_numbers() {
    let r = format!(
        "{HEAD}[[step]]\ntype = \"set\"\ntext = \"One Piece (\"\n\
         [[step]]\ntype = \"number\"\nstart = 929\ndigits = 4\nposition = \"end\"\nseparator = \"\"\n\
         [[step]]\ntype = \"insert\"\ntext = \") - S21E\"\nposition = \"end\"\n\
         [[step]]\ntype = \"number\"\nstart = 38\ndigits = 3\nposition = \"end\"\nseparator = \"\"\n"
    );
    assert_eq!(
        targets_at(&r, &["a.mkv", "b.mkv", "c.mkv"]),
        ["One Piece (0929) - S21E038.mkv", "One Piece (0930) - S21E039.mkv", "One Piece (0931) - S21E040.mkv"]
    );
}

/// Pieces taken out of a name are values for the steps after it.
#[test]
fn extracted_parts_feed_later_steps() {
    let r = format!(
        "{HEAD}[[step]]\ntype = \"extract\"\nwhat = \"episode\"\n\
         [[step]]\ntype = \"set\"\ntext = \"Show - S{{part.season:02}}E{{part.episode:03}}\"\n"
    );
    assert_eq!(
        targets_at(&r, &["show.s1e2.720p.mkv", "Show 2x15 final.mkv"]),
        ["Show - S01E002.mkv", "Show - S02E015.mkv"]
    );
    // A name without the piece: the step that needs it says so.
    assert!(targets_at(&r, &["trailer.mkv"])[0].contains("MissingValue { token: \"part.season\""));
    // Unknown tokens are still caught.
    let bad = format!("{HEAD}[[step]]\ntype = \"set\"\ntext = \"{{prat.x}}\"\n");
    assert!(!parse(&bad).unwrap().runnable());
}

#[test]
fn used_tokens_and_their_coverage() {
    let r = format!(
        "{HEAD}[[step]]\ntype = \"info\"\nfield = \"albumartist\"\n\
         [[step]]\ntype = \"template\"\npattern = \"{{best.date:%Y}} {{stem}} {{audio.title ?? 'x'}}\"\n"
    );
    let recipe = parse(&r).unwrap().recipe;
    let used = used_meta_tokens(&recipe);
    assert_eq!(used, ["audio.title", "audio.artist", "audio.albumartist", "best.date"]);
    // No metadata source: no file has a tag.
    let batch = Batch { tz: jiff::tz::TimeZone::UTC, ..Default::default() };
    let have = coverage(&items_at(&["a.mp3", "b.mp3"]), &batch, &used);
    assert_eq!(have[..3], [0, 0, 0]);
}

#[test]
fn tokens_are_found_where_steps_read_them() {
    let used = |text: &str| used_meta_tokens(&parse(&format!("{HEAD}{text}")).unwrap().recipe);
    assert_eq!(used("[[step]]\ntype = \"date\"\n"), ["media.date"]);
    assert_eq!(used("[[step]]\ntype = \"folders\"\nby = \"artist_album\"\n"), ["audio.artist", "audio.album"]);
    assert_eq!(used("[[step]]\ntype = \"number\"\nreset = \"{exif.model}\"\n"), ["exif.model"]);
    assert_eq!(used("[filter]\nwhen = \"exists(exif.date)\"\n"), ["exif.date"]);
    // Text that only mentions a token reads nothing.
    assert!(used("description = \"uses audio.title\"\n").is_empty());
    assert!(used("[[step]]\ntype = \"insert\"\nenabled = false\ntext = \"{audio.title}\"\n").is_empty());
    let text = "[[step]]\ntype = \"replace\"\nfind = \"x\"\nreplace = \"{audio.title}\"\n";
    assert!(used(text).is_empty());
    assert!(parse(&format!("{HEAD}{text}")).unwrap().recipe.families(Phase::Evaluate).is_empty());
}

#[test]
fn info_step_handles_missing_values() {
    // No metadata source: every tag is missing.
    let r = format!("{HEAD}[[step]]\ntype = \"info\"\nfield = \"artist\"\n");
    assert_eq!(targets_at(&r, &["a.mp3"]), ["ERR [MissingValue { token: \"artist\", step: Some(0) }]"]);
    let r = format!("{HEAD}[[step]]\ntype = \"info\"\nif_missing = \"skip\"\n");
    assert_eq!(targets_at(&r, &["a.mp3"]), ["a.mp3"]);
    let r = format!("{HEAD}[[step]]\ntype = \"info\"\nif_missing = \"text\"\nmissing_text = \"Unknown {{x}}\"\n");
    assert_eq!(targets_at(&r, &["a.mp3"]), ["a - Unknown {x}.mp3"], "user text is not a template");
    let r = format!("{HEAD}[[step]]\ntype = \"info\"\nfield = \"parent\"\nposition = \"start\"\n");
    assert_eq!(targets_at(&r, &["Summer/a.jpg"]), ["Summer/Summer - a.jpg"]);
    for (field, _) in crate::steps::INFO_FIELDS {
        let l = parse(&format!("{HEAD}[[step]]\ntype = \"info\"\nfield = \"{field}\"\n")).unwrap();
        assert!(l.runnable(), "{field}: {:?}", l.issues);
    }
    let l = parse(&format!("{HEAD}[[step]]\ntype = \"info\"\nfield = \"nope\"\n")).unwrap();
    assert!(!l.runnable());
}

#[test]
fn folders_step() {
    let r = format!("{HEAD}[[step]]\ntype = \"folders\"\nby = \"extension\"\n");
    assert_eq!(
        targets_at(&r, &["old/a.JPG", "b"]),
        ["jpg/a.JPG", "ERR [MissingValue { token: \"ext\", step: Some(0) }]"]
    );
    let r = format!("{HEAD}[[step]]\ntype = \"folders\"\nby = \"first_letter\"\n");
    assert_eq!(targets_at(&r, &["holiday.jpg"]), ["H/holiday.jpg"]);
    let r = format!("{HEAD}[[step]]\ntype = \"folders\"\nby = \"artist_album\"\nmissing_folder = \"Unknown\"\n");
    assert_eq!(targets_at(&r, &["a.mp3"]), ["Unknown/Unknown/a.mp3"]);
    let r = format!("{HEAD}[[step]]\ntype = \"folders\"\nby = \"year_slash_day\"\nfallback = false\n");
    assert!(targets_at(&r, &["a.jpg"])[0].starts_with("ERR [MissingValue"));
    let l = parse(&format!("{HEAD}[[step]]\ntype = \"folders\"\nmissing_folder = \"a/b\"\n")).unwrap();
    assert!(!l.runnable());
}

#[test]
fn text_steps_through_the_pipeline() {
    let r = format!(
        "{HEAD}[[step]]\ntype = \"swap\"\n[[step]]\ntype = \"pad_numbers\"\n[[step]]\ntype = \"shorten\"\nmax = 12\n"
    );
    assert_eq!(targets_at(&r, &["Artist - Track 1 of the album.mp3"]), ["Track 01 of.mp3"]);
    let r =
        format!("{HEAD}[[step]]\ntype = \"set\"\ntext = \"photo\"\n[[step]]\ntype = \"number\"\nposition = \"end\"\n");
    assert_eq!(targets_at(&r, &["x.jpg", "y.jpg"]), ["photo 1.jpg", "photo 2.jpg"]);
    let l = parse(&format!("{HEAD}[[step]]\ntype = \"swap\"\nseparator = \"\"\n")).unwrap();
    assert!(!l.runnable());
}

#[test]
fn date_step_and_formats() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "x").unwrap();
    let item = Item::new(dir.path().join("a.txt"), dir.path().to_path_buf(), ItemKind::File);
    let run = |r: &str| {
        let l = parse(r).unwrap();
        assert!(l.runnable(), "{:?}", l.issues);
        let batch = Batch { tz: jiff::tz::TimeZone::UTC, ..Default::default() };
        let c = evaluate(std::slice::from_ref(&item), &l.recipe, &batch).candidates.remove(0);
        c.target.map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
    };
    let year = jiff::Timestamp::now().in_tz("UTC").unwrap().year().to_string();
    // Taken date missing: falls back to the modified time.
    let t = run(&format!("{HEAD}[[step]]\ntype = \"date\"\nformat = \"%Y\"\n")).unwrap();
    assert_eq!(t, format!("{year} a.txt"));
    assert!(run(&format!("{HEAD}[[step]]\ntype = \"date\"\nfallback = false\n")).is_err());
    let t = run(&format!("{HEAD}[[step]]\ntype = \"date\"\nsource = \"modified\"\nformat = \"%d.%m.%Y %H.%M\"\nposition = \"end\"\nseparator = \" - \"\n")).unwrap();
    assert!(t.starts_with("a - ") && t.ends_with(".txt") && t.contains(&year), "{t}");
    for bad in ["%Y}", "plain", "%Y%"] {
        let l = parse(&format!("{HEAD}[[step]]\ntype = \"date\"\nformat = \"{bad}\"\n")).unwrap();
        assert!(!l.runnable(), "{bad}");
    }
}

#[test]
fn guided_steps_declare_their_metadata() {
    use crate::metadata::Family;
    let l = parse(&format!("{HEAD}[[step]]\ntype = \"date\"\n[[step]]\ntype = \"info\"\nfield = \"camera_model\"\n[[step]]\ntype = \"folders\"\nby = \"artist_album\"\n")).unwrap();
    let f: Vec<Family> = l.recipe.families(Phase::Evaluate).into_iter().collect();
    assert!(f.contains(&Family::Media) && f.contains(&Family::Image) && f.contains(&Family::Audio), "{f:?}");
}

#[test]
fn trace_shows_every_step() {
    let r = format!(
        "{HEAD}[[step]]\ntype = \"case\"\nmode = \"upper\"\n[[step]]\ntype = \"clear\"\nenabled = false\n[[step]]\ntype = \"set\"\ntext = \"z\"\nwhen = \"ext == 'png'\"\n[[step]]\ntype = \"info\"\n[[step]]\ntype = \"swap\"\n"
    );
    let l = parse(&r).unwrap();
    let items = items_at(&["b.txt", "a.txt"]);
    let batch = Batch { tz: jiff::tz::TimeZone::UTC, ..Default::default() };
    let eval = evaluate(&items, &l.recipe, &batch);
    let t = trace_item(&items, &eval, &l.recipe, &batch, std::path::Path::new("/r/a.txt")).unwrap();
    assert_eq!(t.before, "a.txt");
    let before: Vec<String> = t.steps.iter().map(|s| s.before.file_name()).collect();
    assert_eq!(before, ["a.txt", "A.txt", "A.txt", "A.txt", "A.txt"]);
    let states: Vec<TraceState> = t.steps.into_iter().map(|s| s.state).collect();
    assert_eq!(states[0], TraceState::Done("A.txt".into()));
    assert_eq!(states[1], TraceState::Disabled);
    assert_eq!(states[2], TraceState::Skipped);
    assert!(matches!(&states[3], TraceState::Failed(p) if p[0].to_string().contains("artist")), "{:?}", states[3]);
    assert_eq!(states[4], TraceState::NotReached);
    assert!(trace_item(&items, &eval, &l.recipe, &batch, std::path::Path::new("/r/none")).is_none());
}

#[test]
fn unknown_tokens_get_a_suggestion() {
    let l = parse(&format!("{HEAD}[[step]]\ntype = \"template\"\npattern = \"{{stme}}\"\n")).unwrap();
    assert!(l.issues[0].message.to_string().contains("did you mean \"stem\""), "{:?}", l.issues);
    // A name without its family: the value of any file, else the first one.
    for (name, meant) in
        [("title", "audio.title"), ("date", "media.date"), ("width", "media.width"), ("Track", "audio.track")]
    {
        let l = parse(&format!("{HEAD}[[step]]\ntype = \"template\"\npattern = \"{{{name}}}\"\n")).unwrap();
        assert!(l.issues[0].message.to_string().contains(&format!("did you mean \"{meant}\"")), "{:?}", l.issues);
    }
}

#[test]
fn recipe_format_doc_lists_every_choice() {
    let doc = include_str!("../../../../docs/recipe-format.md");
    for (field, _) in crate::steps::INFO_FIELDS {
        assert!(doc.contains(&format!("`{field}`")), "info field {field} missing from docs/recipe-format.md");
    }
    for by in [
        crate::steps::FolderBy::Year,
        crate::steps::FolderBy::YearMonth,
        crate::steps::FolderBy::YearSlashMonth,
        crate::steps::FolderBy::Day,
        crate::steps::FolderBy::YearSlashDay,
        crate::steps::FolderBy::ArtistAlbum,
        crate::steps::FolderBy::AlbumartistAlbum,
        crate::steps::FolderBy::Extension,
        crate::steps::FolderBy::Camera,
        crate::steps::FolderBy::FirstLetter,
    ] {
        let name = toml::Value::try_from(by).unwrap().as_str().unwrap().to_owned();
        assert!(doc.contains(&format!("`{name}`")), "folders.by {name} missing from docs/recipe-format.md");
    }
}

#[test]
fn implicit_counter_and_order() {
    let r = "schema = 1\nname = \"x\"\n[order]\nby = [\"-name\"]\n[[step]]\ntype = \"template\"\npattern = \"{n:auto} {stem}\"\n";
    // 10 items so auto padding needs two digits.
    let names: Vec<String> = (1..=10).map(|i| format!("f{i}.txt")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let t = targets(r, &refs);
    assert_eq!(t[0], "01 f10.txt");
    assert_eq!(t[9], "10 f1.txt");
}

#[test]
fn counter_styles_and_reset_by_template() {
    let r = r#"schema = 1
name = "x"
[[counter]]
start = 1
pad = 2
reset_on = "{stem[0..1]}"
[[counter]]
name = "letter"
style = "alpha_upper"
[[step]]
type = "template"
pattern = "{stem[0..1]}-{n}-{n.letter}"
"#;
    assert_eq!(targets(r, &["a1.txt", "b1.txt", "a2.txt"]), vec!["a-01-A.txt", "b-01-B.txt", "a-02-C.txt"]);
}

#[test]
fn missing_values_become_row_problems() {
    let r = "schema = 1\nname = \"x\"\n[[step]]\ntype = \"template\"\npattern = \"{size}\"\n";
    let t = targets(r, &["nope.txt"]);
    assert!(t[0].contains("MissingValue"), "{t:?}");
}

#[test]
fn steps_compose_on_current_name() {
    let r = r#"schema = 1
name = "x"
[[step]]
type = "replace"
find = "_"
replace = " "
[[step]]
type = "case"
mode = "title"
[[step]]
type = "template"
pattern = "{stem} ({orig.stem})"
[[step]]
type = "sanitize"
"#;
    assert_eq!(targets(r, &["the_dark:side.flac"]), vec!["The Dark_side (the_dark_side).flac"]);
}

#[test]
fn step_conditions_and_lookup() {
    let r = r#"schema = 1
name = "x"
[[lookup]]
name = "fix"
entries = { "ac dc" = "AC-DC" }
[[step]]
type = "case"
mode = "upper"
when = "ext in ['jpg', 'png']"
[[step]]
type = "template"
pattern = "{stem|lookup('fix') ?? stem|ascii}"
[[step]]
type = "insert"
text = "-x"
when = "n >= 3"
"#;
    assert_eq!(
        targets(r, &["a.jpg", "b.txt", "ac dc.mp3", "Ärger.PNG"]),
        vec!["A.jpg", "b.txt", "AC-DC-x.mp3", "ARGER-x.PNG"]
    );
    let r = "schema = 1\nname = \"x\"\n[[step]]\ntype = \"case\"\nmode = \"upper\"\nwhen = \"size > 1\"\n";
    assert!(targets(r, &["nope.txt"])[0].contains("MissingValue"));
}

struct FakeMeta;
impl crate::metadata::MetaSource for FakeMeta {
    fn read(
        &self,
        path: &std::path::Path,
        family: crate::metadata::Family,
    ) -> std::io::Result<Option<std::sync::Arc<crate::metadata::MetaRecord>>> {
        use crate::metadata::MetaValue as M;
        let n = path.file_stem().unwrap().to_str().unwrap();
        if n == "locked" {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        if family != crate::metadata::Family::Audio {
            return Ok(None);
        }
        let mut r = crate::metadata::MetaRecord::new();
        r.insert("audio.artist", M::Value(Value::Str("AC/DC".into())));
        r.insert("audio.album", M::Value(Value::Str("Back in Black".into())));
        r.insert("audio.title", M::Value(Value::Str(format!("Song {n}"))));
        r.insert("audio.track", M::Value(Value::Int(n.parse().unwrap_or(0))));
        if n == "2" {
            r.insert("audio.disc", M::Value(Value::Int(2)));
            r.insert("audio.disctotal", M::Value(Value::Int(2)));
        }
        Ok(Some(std::sync::Arc::new(r)))
    }
}

#[test]
fn music_starter_uses_tags() {
    let s = crate::library::starters().into_iter().find(|e| e.id == "starter:music").unwrap();
    let r = s.loaded.unwrap().recipe;
    let batch = Batch { tz: jiff::tz::TimeZone::UTC, meta: Some(std::sync::Arc::new(FakeMeta)), ..Default::default() };
    let t: Vec<String> = evaluate(&items(&["1.mp3", "2.mp3"]), &r, &batch)
        .candidates
        .into_iter()
        .map(|c| c.target.unwrap().strip_prefix("/r").unwrap().to_string_lossy().replace('\\', "/"))
        .collect();
    assert_eq!(t, vec!["AC_DC/Back in Black/01 Song 1.mp3", "AC_DC/Back in Black/2-02 Song 2.mp3"]);
}

fn prepared(items: Vec<Item>, recipe: &Recipe, batch: &Batch) -> Result<Prepared, crate::recipe::Issue> {
    let (removed, cancel) = (Default::default(), AtomicBool::new(false));
    prepare(items, recipe, batch, &removed, &cancel, &|_, _| {}).map(Option::unwrap)
}

/// A parameter holds whatever the user typed: text that is no date must not
/// let every file through, nor look like a value missing in the files.
#[test]
fn a_parameter_that_is_no_date_stops_the_filter() {
    let l = parse(
        "schema = 1\nname = \"x\"\n[filter]\nwhen = \"modified >= $since\"\n[[param]]\nid = \"since\"\ndefault = \"x\"\n",
    )
    .unwrap();
    assert!(l.runnable(), "{:?}", l.issues);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "x").unwrap();
    let item = Item::new(dir.path().join("a.txt"), dir.path().into(), ItemKind::File);
    let run = |since: &str| {
        let params = [("since".to_owned(), Value::Str(since.into()))].into();
        let batch = Batch { params, ..Default::default() };
        prepared(vec![item.clone()], &l.recipe, &batch).map(|p| p.items.len()).map_err(|e| e.to_string())
    };
    assert_eq!(run("2001-01-01"), Ok(1));
    assert_eq!(run("2999-01-01"), Ok(0));
    assert_eq!(run("01.07.2024"), Err("filter.when: unreadable date \"01.07.2024\", write it like 2024-07-31".into()));
}

/// No fallback, filter or sort order may hide that a file can't be read.
#[test]
fn a_file_that_cannot_be_read_is_a_problem() {
    let batch = Batch { tz: jiff::tz::TimeZone::UTC, meta: Some(std::sync::Arc::new(FakeMeta)), ..Default::default() };
    let locked = |recipe: &str| {
        let l = parse(&format!("schema = 1\nname = \"x\"\n{recipe}")).unwrap();
        assert!(l.runnable(), "{:?}", l.issues);
        let out = prepared(items(&["1.mp3", "locked.mp3"]), &l.recipe, &batch).unwrap();
        let e = evaluate(&out.items, &l.recipe, &batch);
        assert!(e.candidates[0].target.is_ok());
        e.candidates[1].target.clone()
    };
    let insert = |text: &str| format!("[[step]]\ntype = \"insert\"\ntext = \"{text}\"\n");
    let denied = Err(vec![Problem::io(&std::io::ErrorKind::PermissionDenied.into())]);
    assert_eq!(locked(&insert("{audio.title ?? 'none'}")), denied);
    assert_eq!(locked(&format!("[order]\nby = [\"audio.track\"]\n{}", insert("{n}"))), denied);
    assert_eq!(locked(&format!("[filter]\nwhen = \"audio.track == 1\"\n{}", insert("a"))), denied);
    // A recipe that needs nothing from the content renames the file.
    assert!(locked(&insert("a")).is_ok());
}

#[test]
fn filter_condition() {
    let l = parse("schema = 1\nname = \"x\"\n[filter]\nwhen = \"stem ~ '^a' or size > 0\"\n").unwrap();
    assert!(l.runnable(), "{:?}", l.issues);
    let batch = Batch { tz: jiff::tz::TimeZone::UTC, ..Default::default() };
    let out = prepared(items(&["a1", "b1", "a2"]), &l.recipe, &batch).unwrap();
    // "b1" doesn't start with a; its size is missing (no such file): dropped as missing.
    assert_eq!(out.items.len(), 2);
    assert_eq!(out.when, WhenOutcome { not_matching: 0, missing: 1 });
}

#[test]
fn path_template_moves_into_folders() {
    let r =
        "schema = 1\nname = \"x\"\n[[step]]\ntype = \"template\"\nscope = \"path\"\npattern = \"{ext|upper}/{stem}\"\n";
    assert_eq!(targets(r, &["a.jpg", "b.png"]), vec!["JPG/a.jpg", "PNG/b.png"]);
    let r = "schema = 1\nname = \"x\"\n[[step]]\ntype = \"template\"\nscope = \"path\"\npattern = \"../{stem}\"\n";
    assert!(targets(r, &["a.jpg"])[0].contains("EscapesRoot"));
}
