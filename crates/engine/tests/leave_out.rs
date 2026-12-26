//! Renaming the files without a problem and leaving the others where they are.

#![allow(clippy::unwrap_used)]

mod common;

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use edict_engine::companions::Role;
use edict_engine::fs::{FakeFs, Fs};
use edict_engine::plan::{Action, Candidate, ConflictPolicy, Grouping, Proposal, build_with_policy, propose};
use edict_engine::{Plan, Problem, RowStatus};
use proptest::prelude::*;

fn fs(files: &[&str]) -> FakeFs {
    let fs = FakeFs::new(false);
    fs.add_dir("/r");
    for (i, f) in files.iter().enumerate() {
        fs.add_file(format!("/r/{f}"), i as u64);
    }
    fs
}

fn row(from: &str, to: &str) -> Candidate {
    common::file(format!("/r/{from}"), format!("/r/{to}"))
}

fn broken(from: &str) -> Candidate {
    Candidate { target: Err(vec![Problem::EmptyName]), ..row(from, from) }
}

fn proposal(fs: &FakeFs, cands: &[Candidate], policy: ConflictPolicy) -> Proposal {
    propose(fs, cands.to_vec(), policy, &AtomicBool::new(false)).unwrap()
}

/// The new names, "-" for a file that stays.
fn names(plan: &Plan) -> Vec<String> {
    let name = |p: &Option<PathBuf>| p.as_ref().unwrap().file_name().unwrap().to_string_lossy().into_owned();
    plan.rows.iter().map(|r| if r.status == RowStatus::Ok { name(&r.target) } else { "-".into() }).collect()
}

#[test]
fn one_problem_leaves_the_other_files_free_to_go() {
    let fs = fs(&["a", "b", "c"]);
    let p = proposal(&fs, &[row("a", "x"), broken("b"), row("c", "z")], ConflictPolicy::Fail);
    assert_eq!((p.plan.change_count(), p.plan.problem_count()), (2, 1), "the list shows the problem");
    let runnable = p.runnable.unwrap();
    assert!(runnable.is_clean());
    assert_eq!(names(&runnable), ["x", "-", "z"]);
}

#[test]
fn a_plan_without_problems_runs_as_shown_and_an_empty_one_does_not() {
    let fs = fs(&["a", "b"]);
    let p = proposal(&fs, &[row("a", "x"), row("b", "b")], ConflictPolicy::Fail);
    assert_eq!(p.runnable.unwrap().ops, p.plan.ops);
    assert!(proposal(&fs, &[row("a", "a")], ConflictPolicy::Fail).runnable.is_none());
    assert!(proposal(&fs, &[broken("a"), row("b", "b")], ConflictPolicy::Fail).runnable.is_none());
}

#[test]
fn a_copy_that_is_left_out_is_no_copy_onto_itself() {
    let fs = fs(&["a", "b", "c"]);
    let copy = |from, to| Candidate { action: Action::Copy, ..row(from, to) };
    let cands = [copy("a", "b"), copy("b", "b"), copy("c", "x")];
    let (skipped, adjusted) = build_with_policy(&fs, &cands, ConflictPolicy::Skip);
    assert!(skipped.is_clean(), "{:?}", skipped.rows);
    assert_eq!(adjusted, [0, 1]);
    assert_eq!(names(&skipped), ["-", "-", "x"]);
    assert_eq!(names(&proposal(&fs, &cands, ConflictPolicy::Fail).runnable.unwrap()), ["-", "-", "x"]);
}

#[test]
fn a_file_that_is_gone_can_be_left_out() {
    let fs = fs(&["b"]);
    let cands = [row("gone", "x"), row("b", "y")];
    let (skipped, _) = build_with_policy(&fs, &cands, ConflictPolicy::Skip);
    assert!(skipped.is_clean(), "{:?}", skipped.rows);
    let p = proposal(&fs, &cands, ConflictPolicy::Fail);
    assert_eq!(p.plan.rows[0].status, RowStatus::Problems { problems: vec![Problem::SourceMissing] });
    assert_eq!(names(&p.runnable.unwrap()), ["-", "y"]);
}

#[test]
fn numbered_names_stay_when_other_files_are_left_out() {
    let fs = fs(&["a", "b", "c"]);
    let p = proposal(&fs, &[row("a", "x"), row("b", "x"), broken("c")], ConflictPolicy::Suffix);
    assert_eq!(names(&p.plan), ["x", "x (2)", "-"]);
    assert_eq!(p.adjusted, [1], "leaving out is no change of the policy");
    assert_eq!(names(&p.runnable.unwrap()), ["x", "x (2)", "-"]);
}

/// The JPG's name is taken, so its RAW file stays too, and with it the file
/// that was to take the RAW file's name.
#[test]
fn a_group_stays_as_a_whole_and_keeps_its_names_taken() {
    let fs = fs(&["a.cr3", "a.jpg", "n.jpg", "z", "other"]);
    let member = |from, to, role| Candidate { group: Some(Grouping { id: 0, role }), ..row(from, to) };
    let cands = [
        member("a.cr3", "n.cr3", Role::Primary),
        member("a.jpg", "n.jpg", Role::Alternate),
        row("z", "a.cr3"),
        row("other", "fine"),
    ];
    let p = proposal(&fs, &cands, ConflictPolicy::Fail);
    assert_eq!(names(&p.runnable.unwrap()), ["-", "-", "-", "fine"]);
}

const POOL: &[&str] = &["a", "b", "c", "d", "A", "e.txt", "E.TXT", "sub/a", "sub/x", "f"];

fn policy() -> impl Strategy<Value = ConflictPolicy> {
    proptest::sample::select(vec![ConflictPolicy::Fail, ConflictPolicy::Skip, ConflictPolicy::Suffix])
}

/// A new name (none: the recipe failed), whether the file is copied, and its
/// companion group.
fn change() -> impl Strategy<Value = (Option<&'static str>, bool, Option<u32>)> {
    let name = proptest::option::weighted(0.8, proptest::sample::select(POOL));
    (name, proptest::bool::weighted(0.2), proptest::option::weighted(0.4, 0u32..2))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(common::cases(600)))]

    /// What runs is clean, gives every file the name on screen, and neither
    /// loses a file nor touches one that is left out.
    #[test]
    fn the_reduced_plan_is_clean_and_keeps_every_remaining_name(
        insensitive in any::<bool>(),
        changes in proptest::collection::vec(change(), 1..=5),
        policy in policy(),
    ) {
        let fs = FakeFs::new(insensitive);
        fs.add_dir("/r");
        for (i, f) in POOL[..4].iter().chain(&["e.txt"]).enumerate() {
            fs.add_file(format!("/r/{f}"), i as u64);
        }
        // The first row of a group is its primary.
        let mut primary = [None; 2];
        let cands: Vec<Candidate> = changes
            .iter()
            .zip(["a", "b", "c", "d", "e.txt"])
            .enumerate()
            .map(|(i, ((to, copy, group), from))| {
                let mut c = to.map_or_else(|| broken(from), |to| row(from, to));
                c.action = if *copy { Action::Copy } else { Action::Rename };
                c.group = group.map(|g| {
                    let id = *primary[g as usize].get_or_insert(i);
                    Grouping { id: id as u32, role: if id == i { Role::Primary } else { Role::Alternate } }
                });
                c
            })
            .collect();
        let p = proposal(&fs, &cands, policy);
        let Some(runnable) = p.runnable else { return Ok(()) };
        prop_assert!(runnable.is_clean() && !runnable.ops.is_empty());
        for (shown, runs) in p.plan.rows.iter().zip(&runnable.rows) {
            if runs.status == RowStatus::Ok {
                prop_assert_eq!(&shown.status, &RowStatus::Ok);
                prop_assert_eq!(&shown.target, &runs.target);
            }
        }
        for g in [0, 1] {
            let moves = |(c, r): (&Candidate, &edict_engine::Row)| {
                (c.group.is_some_and(|x| Some(x.id as usize) == primary[g]) && c.source != *r.target.as_ref().unwrap())
                    .then_some(r.status == RowStatus::Ok)
            };
            let moved: Vec<bool> = cands.iter().zip(&runnable.rows).filter_map(moves).collect();
            prop_assert!(moved.iter().all(|m| *m), "half a group");
        }

        let before = fs.snapshot();
        let (_tmp, store) = common::store();
        let summary = common::execute(&fs, &store, &runnable);
        prop_assert_eq!(summary.skipped, 0);
        let after = fs.snapshot();
        for (_, ino) in &before {
            prop_assert!(after.iter().any(|(_, i)| i == ino), "a file is lost");
        }
        for row in runnable.rows.iter().filter(|r| r.status == RowStatus::Unchanged) {
            prop_assert!(fs.stat(&row.source).is_ok(), "{:?} moved", row.source);
        }
    }
}
