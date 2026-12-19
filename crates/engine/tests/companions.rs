//! Companion groups through the whole pipeline: discovery, filtering,
//! numbering, conflicts, policies, execution and skip.

#![allow(clippy::unwrap_used)]

mod common;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use edict_engine::exec::{Executor, Stop};
use edict_engine::fs::{FakeFs, Fs};
use edict_engine::journal::RunKind;
use edict_engine::pipeline::{evaluate, prepare};
use edict_engine::plan::{self, ConflictPolicy, RowStatus};
use edict_engine::steps::Batch;
use edict_engine::{Item, ItemKind, Problem, recipe};

const RECIPE: &str = r#"schema = 1
name = "photos"
[companions]
[filter]
extensions = ["jpg"]
[[step]]
type = "template"
pattern = "Trip {n:02}"
"#;

fn setup(files: &[&str]) -> Arc<FakeFs> {
    let fs = Arc::new(FakeFs::new(false));
    for f in files {
        fs.add_file(format!("/r/{f}"), 10);
    }
    fs
}

fn items(names: &[&str]) -> Vec<Item> {
    names.iter().map(|n| Item::new(format!("/r/{n}").into(), "/r".into(), ItemKind::File)).collect()
}

fn run(fs: &Arc<FakeFs>, recipe_text: &str, inputs: &[&str]) -> (Vec<edict_engine::Candidate>, usize) {
    let l = recipe::parse(recipe_text).unwrap();
    assert!(l.runnable(), "{:?}", l.issues);
    let batch = Batch { fs: fs.clone(), tz: jiff::tz::TimeZone::UTC, ..Default::default() };
    let p = prepare(items(inputs), &l.recipe, &batch, &HashSet::new(), &AtomicBool::new(false), &|_, _| {})
        .unwrap()
        .unwrap();
    (evaluate(&p.items, &l.recipe, &batch).candidates, p.discovered)
}

fn names(cands: &[edict_engine::Candidate]) -> Vec<String> {
    cands
        .iter()
        .map(|c| match &c.target {
            Ok(t) => format!(
                "{} -> {}",
                c.source.file_name().unwrap().to_string_lossy(),
                t.file_name().unwrap().to_string_lossy()
            ),
            Err(e) => format!("{} ERR {e:?}", c.source.file_name().unwrap().to_string_lossy()),
        })
        .collect()
}

#[test]
fn filter_keeps_groups_and_numbers_them_once() {
    let fs = setup(&["A.CR3", "A.JPG", "A.xmp", "B.JPG", "B.CR3.xmp", "B.CR3", "notes.txt"]);
    let (c, discovered) = run(&fs, RECIPE, &["A.CR3", "A.JPG", "A.xmp", "B.JPG", "B.CR3.xmp", "B.CR3", "notes.txt"]);
    assert_eq!(discovered, 0);
    assert_eq!(
        names(&c),
        vec![
            "A.CR3 -> Trip 01.CR3",
            "A.JPG -> Trip 01.JPG",
            "A.xmp -> Trip 01.xmp",
            "B.CR3 -> Trip 02.CR3",
            "B.CR3.xmp -> Trip 02.CR3.xmp",
            "B.JPG -> Trip 02.JPG",
        ]
    );
}

#[test]
fn a_single_raw_pulls_in_its_siblings() {
    let fs = setup(&["IMG_1.CR3", "IMG_1.JPG", "IMG_1.xmp", "IMG_2.CR3"]);
    let r = RECIPE.replace("extensions = [\"jpg\"]", "");
    let (c, discovered) = run(&fs, &r, &["IMG_1.CR3"]);
    assert_eq!(discovered, 2);
    assert_eq!(names(&c), vec!["IMG_1.CR3 -> Trip 01.CR3", "IMG_1.JPG -> Trip 01.JPG", "IMG_1.xmp -> Trip 01.xmp"]);
}

/// The RAW files are the primaries and only on disk: each takes the place of
/// the JPG that was added.
#[test]
fn discovered_primaries_keep_the_batch_order() {
    let files: Vec<String> = (1..=8).flat_map(|i| [format!("IMG_{i}.JPG"), format!("IMG_{i}.CR3")]).collect();
    let fs = setup(&files.iter().map(String::as_str).collect::<Vec<_>>());
    let added = ["IMG_7.JPG", "IMG_2.JPG", "IMG_5.JPG", "IMG_1.JPG", "IMG_8.JPG", "IMG_3.JPG"];
    let (c, discovered) = run(&fs, RECIPE, &added);
    assert_eq!(discovered, 6);
    let expected: Vec<String> = [7, 2, 5, 1, 8, 3]
        .iter()
        .zip(1..)
        .flat_map(|(i, n)| [format!("IMG_{i}.CR3 -> Trip {n:02}.CR3"), format!("IMG_{i}.JPG -> Trip {n:02}.JPG")])
        .collect();
    assert_eq!(names(&c), expected);
}

/// A dot in the new name does not start an extension the steps removed.
#[test]
fn companions_take_the_whole_name_of_a_primary_without_extension() {
    let fs = setup(&["ep.mp4", "ep.srt", "Dr. Strange"]);
    let r = "schema = 1\nname = \"x\"\n[companions]\n[[step]]\ntype = \"set\"\ntext = \"Dr. Strange\"\n\
             [[step]]\ntype = \"extension\"\nset = \"\"\n";
    let (c, _) = run(&fs, r, &["ep.mp4"]);
    assert_eq!(names(&c), ["ep.mp4 -> Dr. Strange", "ep.srt -> Dr. Strange.srt"]);
    let (p, _) = plan::build_with_policy(&*fs, &c, ConflictPolicy::Suffix);
    let t: Vec<_> = p.rows.iter().map(|r| r.target.clone().unwrap()).collect();
    assert_eq!(t, [PathBuf::from("/r/Dr. Strange (2)"), PathBuf::from("/r/Dr. Strange (2).srt")]);
}

#[test]
fn groups_fail_and_get_fixed_as_a_whole() {
    // "Trip 01.JPG" already exists: only the companion conflicts.
    let fs = setup(&["A.CR3", "A.JPG", "Trip 01.JPG"]);
    let r = RECIPE.replace("extensions = [\"jpg\"]", "extensions = [\"cr3\"]");
    let (c, _) = run(&fs, &r, &["A.CR3", "A.JPG"]);
    let p = plan::build(&*fs, &c);
    let statuses: Vec<_> = p.rows.iter().map(|r| r.status.clone()).collect();
    assert_eq!(statuses[0], RowStatus::Problems { problems: vec![Problem::GroupProblem] });
    assert_eq!(statuses[1], RowStatus::Problems { problems: vec![Problem::TargetExists] });

    // Skip: neither file moves.
    let (p, changed) = plan::build_with_policy(&*fs, &c, ConflictPolicy::Skip);
    assert_eq!(changed, vec![0, 1]);
    assert!(p.rows.iter().all(|r| r.status == RowStatus::Unchanged));

    // Suffix: the primary takes it and the companion follows.
    let (p, _) = plan::build_with_policy(&*fs, &c, ConflictPolicy::Suffix);
    let t: Vec<String> =
        p.rows.iter().map(|r| r.target.as_ref().unwrap().to_string_lossy().replace('\\', "/")).collect();
    assert_eq!(t, vec!["/r/Trip 01 (2).CR3", "/r/Trip 01 (2).JPG"]);
    assert!(p.rows.iter().all(|r| r.status == RowStatus::Ok));
}

#[test]
fn a_failed_companion_reverts_its_primary() {
    let fs = setup(&["A.CR3", "A.JPG", "A.xmp", "Z.jpg"]);
    let r = RECIPE.replace("extensions = [\"jpg\"]", "");
    let (c, _) = run(&fs, &r, &["A.CR3", "Z.jpg"]);
    let p = plan::build(&*fs, &c);
    assert!(p.rows.iter().all(|r| r.status == RowStatus::Ok), "{:?}", p.rows);
    let (_t, store) = common::store();
    let header = edict_engine::exec::header(&store, RunKind::Run, None, None, &p.ops);
    let mut ex = Executor::begin(&*fs, &store, header, p.ops.clone()).unwrap();
    // The second op (A.JPG) fails.
    fs.fail_after(1);
    let Stop::Failed { index, .. } = ex.run(&AtomicBool::new(false), &mut |_, _| {}) else { panic!("should fail") };
    assert_eq!(index, 1);
    let issues = ex.skip("test");
    assert!(issues.is_empty());
    assert!(matches!(ex.run(&AtomicBool::new(false), &mut |_, _| {}), Stop::Finished));
    ex.finish().unwrap();
    let mut files: Vec<PathBuf> = fs.snapshot().into_iter().map(|(p, _)| p).collect();
    files.sort();
    let expect: Vec<PathBuf> =
        ["/r/A.CR3", "/r/A.JPG", "/r/A.xmp", "/r/Trip 02.jpg"].iter().map(PathBuf::from).collect();
    let files: Vec<PathBuf> =
        files.into_iter().filter(|p| fs.stat(p).is_ok_and(|i| i.kind == ItemKind::File)).collect();
    assert_eq!(files, expect, "the whole group stays, the other file is renamed");
}
