//! Property tests on the in-memory filesystem: no file is ever lost or
//! overwritten, the final tree is the planned tree, undo, rollback and crash
//! recovery restore the original tree exactly.

#![allow(clippy::unwrap_used)]

mod common;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use edict_engine::exec::{self, Executor, OpStatus, Stop};
use edict_engine::fs::{FakeFs, Fs};
use edict_engine::journal::{EndStatus, Journal, RunKind};
use edict_engine::plan::{Candidate, ConflictPolicy, Op, RowStatus, build_with_policy};
use edict_engine::recover;
use edict_engine::{ItemKind, Problem};
use proptest::prelude::*;

const POOL: &[&str] = &["a", "b", "c", "d", "A", "B", "e.txt", "E.TXT", "sub/a", "sub/x", "f"];

#[derive(Debug, Clone)]
struct Case {
    insensitive: bool,
    files: Vec<&'static str>,
    targets: Vec<&'static str>,
}

fn case() -> impl Strategy<Value = Case> {
    (any::<bool>(), proptest::sample::subsequence(&POOL[..7], 1..=7)).prop_flat_map(|(insensitive, files)| {
        let mut files: Vec<&'static str> = files;
        if insensitive {
            let mut seen = BTreeSet::new();
            files.retain(|f| seen.insert(f.to_lowercase()));
        }
        let n = files.len();
        (Just(insensitive), Just(files), proptest::collection::vec(proptest::sample::select(POOL), n))
            .prop_map(|(insensitive, files, targets)| Case { insensitive, files, targets })
    })
}

fn setup(c: &Case) -> (FakeFs, Vec<Candidate>) {
    let fs = FakeFs::new(c.insensitive);
    fs.add_dir("/r");
    for (i, f) in c.files.iter().enumerate() {
        fs.add_file(format!("/r/{f}"), i as u64);
    }
    let cands =
        c.files.iter().zip(&c.targets).map(|(f, t)| common::file(format!("/r/{f}"), format!("/r/{t}"))).collect();
    (fs, cands)
}

fn file_inodes(fs: &FakeFs) -> BTreeSet<u64> {
    let dirs: BTreeSet<PathBuf> = ["/r", "/r/sub"].iter().map(PathBuf::from).collect();
    fs.snapshot().into_iter().filter(|(p, _)| !dirs.contains(p)).map(|(_, i)| i).collect()
}

/// Maps a fraction in [0, 1) to an op index.
fn pick(frac: f64, len: usize) -> usize {
    ((frac * len as f64) as usize).min(len - 1)
}

fn no_temp_names(fs: &FakeFs) -> bool {
    fs.snapshot().iter().all(|(p, _)| !p.to_string_lossy().contains(".~rn-"))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(common::cases(400)))]

    #[test]
    fn run_then_undo_restores(c in case()) {
        let (fs, cands) = setup(&c);
        let (_tmp, store) = common::store();
        let before = fs.snapshot();
        let inodes = file_inodes(&fs);
        let plan = common::plan(&fs, &cands);
        let summary = common::execute(&fs, &store, &plan);

        // Nothing lost, nothing overwritten, nothing left under a temp name.
        prop_assert_eq!(file_inodes(&fs), inodes.clone());
        prop_assert!(no_temp_names(&fs));
        // Every OK row is exactly where the plan says; every other row stayed.
        let after = fs.snapshot();
        for (row, src) in plan.rows.iter().zip(&before) {
            let _ = src;
            let expected = match row.status {
                RowStatus::Ok => row.final_path.clone().unwrap(),
                _ => row.source.clone(),
            };
            prop_assert!(after.iter().any(|(p, _)| *p == expected), "missing {:?} in {:?}", expected, after);
        }

        if !plan.ops.is_empty() {
            common::undo(&fs, &store, &summary.run_id);
        }
        prop_assert_eq!(fs.snapshot(), before);
    }

    #[test]
    fn failure_then_rollback_restores(c in case(), fail in 0.0f64..1.0) {
        let (fs, cands) = setup(&c);
        let (_tmp, store) = common::store();
        let before = fs.snapshot();
        let plan = common::plan(&fs, &cands);
        if plan.ops.is_empty() {
            return Ok(());
        }
        let fail = pick(fail, plan.ops.len());
        fs.fail_after(fail);
        let header = exec::header(&store, RunKind::Run, None, None, &plan.ops);
        let mut ex = Executor::begin(&fs, &store, header, plan.ops.clone()).unwrap();
        let stop = ex.run(&AtomicBool::new(false), &mut |_, _| {});
        prop_assert!(matches!(stop, Stop::Failed { index, .. } if index == fail), "{:?}", stop);
        let issues = ex.rollback();
        prop_assert!(issues.is_empty(), "{:?}", issues);
        ex.finish().unwrap();
        prop_assert_eq!(fs.snapshot(), before);
    }

    #[test]
    fn failure_then_skip_never_loses_files(c in case(), fail in 0.0f64..1.0) {
        let (fs, cands) = setup(&c);
        let (_tmp, store) = common::store();
        let inodes = file_inodes(&fs);
        let plan = common::plan(&fs, &cands);
        if plan.ops.is_empty() {
            return Ok(());
        }
        let fail = pick(fail, plan.ops.len());
        fs.fail_after(fail);
        let header = exec::header(&store, RunKind::Run, None, None, &plan.ops);
        let mut ex = Executor::begin(&fs, &store, header, plan.ops.clone()).unwrap();
        loop {
            match ex.run(&AtomicBool::new(false), &mut |_, _| {}) {
                Stop::Finished => break,
                Stop::Failed { error, .. } => { ex.skip(&error.to_string()); }
                Stop::Cancelled => unreachable!(),
            }
        }
        let summary = ex.finish().unwrap();
        prop_assert_eq!(file_inodes(&fs), inodes.clone());
        prop_assert!(no_temp_names(&fs), "{:?}", fs.snapshot());
        // Whatever happened can still be undone without loss.
        if summary.done > 0 {
            let ops = store.undo_ops(&summary.run_id).unwrap();
            let header = exec::header(&store, RunKind::Undo, Some(summary.run_id.clone()), None, &ops);
            let mut undo = Executor::begin(&fs, &store, header, ops).unwrap();
            loop {
                match undo.run(&AtomicBool::new(false), &mut |_, _| {}) {
                    Stop::Finished => break,
                    Stop::Failed { error, .. } => { undo.skip(&error.to_string()); }
                    Stop::Cancelled => unreachable!(),
                }
            }
            prop_assert_eq!(file_inodes(&fs), inodes);
        }
    }

    #[test]
    fn crash_recovery_finds_exact_progress(c in case(), crash in 0.0f64..1.0, resume in any::<bool>()) {
        let (fs, cands) = setup(&c);
        let (_tmp, store) = common::store();
        let before = fs.snapshot();
        let plan = common::plan(&fs, &cands);
        if plan.ops.is_empty() {
            return Ok(());
        }
        let crash = pick(crash, plan.ops.len());
        let run_id;
        {
            // "Crash": an op fails and the process dies without finishing.
            fs.fail_after(crash);
            let header = exec::header(&store, RunKind::Run, None, None, &plan.ops);
            run_id = header.run_id.clone();
            let mut ex = Executor::begin(&fs, &store, header, plan.ops.clone()).unwrap();
            let _ = ex.run(&AtomicBool::new(false), &mut |_, _| {});
        }
        let journal = Journal::read(&store.journal_path(&run_id)).unwrap();
        prop_assert!(journal.end.is_none());
        let found = recover::analyse(&fs, &journal).unwrap();
        let expected: Vec<OpStatus> =
            (0..plan.ops.len()).map(|i| if i < crash { OpStatus::Done } else { OpStatus::Pending }).collect();
        prop_assert_eq!(&found.status, &expected);

        let mut ex = Executor::resume(&fs, &journal, found).unwrap();
        if resume {
            let stop = ex.run(&AtomicBool::new(false), &mut |_, _| {});
            prop_assert!(matches!(stop, Stop::Finished), "{:?}", stop);
            ex.finish().unwrap();
            prop_assert!(no_temp_names(&fs));
            let after = fs.snapshot();
            for row in plan.rows.iter().filter(|r| r.status == RowStatus::Ok) {
                let p = row.final_path.clone().unwrap();
                prop_assert!(after.iter().any(|(q, _)| *q == p));
            }
        } else {
            let issues = ex.rollback();
            prop_assert!(issues.is_empty(), "{:?}", issues);
            ex.finish().unwrap();
            prop_assert_eq!(fs.snapshot(), before);
        }
    }

    /// Any permutation of existing names (swaps, cycles, case changes) must
    /// produce a clean plan.
    #[test]
    fn permutations_are_always_clean(perm in Just(vec!["a", "b", "c", "d", "e", "f"]).prop_shuffle(), upper in proptest::collection::vec(any::<bool>(), 6)) {
        let fs = FakeFs::new(true);
        let names = ["a", "b", "c", "d", "e", "f"];
        for (i, n) in names.iter().enumerate() {
            fs.add_file(format!("/r/{n}"), i as u64);
        }
        let cands: Vec<Candidate> = names
            .iter()
            .zip(&perm)
            .zip(&upper)
            .map(|((n, t), up)| {
                let t = if *up { t.to_uppercase() } else { (*t).to_owned() };
                common::file(format!("/r/{n}"), format!("/r/{t}"))
            })
            .collect();
        let plan = common::plan(&fs, &cands);
        prop_assert!(plan.is_clean(), "{:?}", plan.rows);
        let (_tmp, store) = common::store();
        let before = fs.snapshot();
        let summary = common::execute(&fs, &store, &plan);
        for (i, c) in cands.iter().enumerate() {
            let target = c.target.clone().unwrap();
            let snap = fs.snapshot();
            prop_assert!(snap.iter().any(|(p, ino)| *p == target && *ino == before.iter().find(|(q, _)| *q == c.source).unwrap().1), "row {} {:?}", i, snap);
        }
        if !plan.ops.is_empty() {
            common::undo(&fs, &store, &summary.run_id);
        }
        prop_assert_eq!(fs.snapshot(), before);
    }
}

#[test]
fn directory_rename_with_files_inside() {
    let fs = FakeFs::new(false);
    fs.add_file("/r/old/x.txt", 1);
    fs.add_file("/r/old/y.txt", 2);
    let cands = vec![
        common::file("/r/old/x.txt", "/r/old/x2.txt"),
        common::cand("/r/old", "/r/new", ItemKind::Dir),
        common::file("/r/old/y.txt", "/r/old/sub/y.txt"),
    ];
    let plan = common::plan(&fs, &cands);
    assert!(plan.is_clean(), "{:?}", plan.rows);
    assert_eq!(plan.rows[0].final_path, Some(PathBuf::from("/r/new/x2.txt")));
    assert_eq!(plan.rows[2].final_path, Some(PathBuf::from("/r/new/sub/y.txt")));
    assert!(matches!(plan.ops[0], Op::Mkdir { .. }));
    assert!(matches!(plan.ops.last(), Some(Op::Rename { id, .. }) if id.kind == ItemKind::Dir));
    let (_tmp, store) = common::store();
    let before = fs.snapshot();
    let s = common::execute(&fs, &store, &plan);
    let paths: Vec<PathBuf> = fs.snapshot().into_iter().map(|(p, _)| p).collect();
    assert!(paths.contains(&PathBuf::from("/r/new/x2.txt")));
    assert!(paths.contains(&PathBuf::from("/r/new/sub/y.txt")));
    common::undo(&fs, &store, &s.run_id);
    assert_eq!(fs.snapshot(), before);
}

#[test]
fn conflicts_are_reported_not_resolved_silently() {
    let fs = FakeFs::new(false);
    fs.add_file("/r/a", 1);
    fs.add_file("/r/b", 2);
    fs.add_file("/r/keep", 3);
    let cands =
        vec![common::file("/r/a", "/r/same"), common::file("/r/b", "/r/same"), common::file("/r/keep", "/r/keep")];
    let plan = common::plan(&fs, &cands);
    assert_eq!(plan.problem_count(), 2);
    assert!(plan.ops.is_empty());

    let cands = vec![common::file("/r/a", "/r/keep")];
    let plan = common::plan(&fs, &cands);
    assert!(
        matches!(&plan.rows[0].status, RowStatus::Problems { problems } if problems == &vec![Problem::TargetExists])
    );
}

#[test]
fn one_name_for_very_many_files_stays_cheap() {
    let n = 100_000;
    let cands: Vec<Candidate> = (0..n).map(|i| common::file(format!("/r/{i}"), "/r/same")).collect();
    let fs = FakeFs::new(false);
    for c in &cands {
        fs.add_file(&c.source, 0);
    }
    let plan = common::plan(&fs, &cands);
    assert_eq!(plan.problem_count(), n);
    assert_eq!(
        plan.rows[7].status,
        RowStatus::Problems { problems: vec![Problem::DuplicateTarget { first: 0, others: n - 1 }] }
    );
}

/// Each folder is read once, however many files leave it for new ones.
#[test]
fn very_many_files_into_new_folders_stay_cheap() {
    let n = 100_000;
    let cands: Vec<Candidate> =
        (0..n).map(|i| common::file(format!("/r/{i}"), format!("/r/new/{}/{i}", i % 1000))).collect();
    let fs = FakeFs::new(false);
    for c in &cands {
        fs.add_file(&c.source, 0);
    }
    let plan = common::plan(&fs, &cands);
    assert!(plan.is_clean());
    assert_eq!(plan.ops.len(), n + 1001);
}

#[test]
fn suffixes_work_for_any_number_of_files() {
    let fs = FakeFs::new(false);
    let cands: Vec<Candidate> = (0..500).map(|i| common::file(format!("/r/{i}"), "/r/same.txt")).collect();
    for c in &cands {
        fs.add_file(&c.source, 0);
    }
    for k in 2..100 {
        fs.add_file(format!("/r/same ({k}).txt"), 0);
    }
    let (plan, changed) = build_with_policy(&fs, &cands, ConflictPolicy::Suffix);
    assert!(plan.is_clean());
    assert_eq!(changed.len(), 499);
    let target = |i: usize| plan.rows[i].target.clone().unwrap();
    assert_eq!(target(0), PathBuf::from("/r/same.txt"));
    assert_eq!(target(1), PathBuf::from("/r/same (100).txt"));
    assert_eq!(target(499), PathBuf::from("/r/same (598).txt"));
}

/// Each file waits for the next one's name, and the last name is taken.
#[test]
fn a_long_blocked_chain_is_found_in_one_pass() {
    let n = 100_000;
    let fs = FakeFs::new(false);
    for i in 0..=n {
        fs.add_file(format!("/r/{i:06}"), 0);
    }
    let cands: Vec<Candidate> =
        (0..n).map(|i| common::file(format!("/r/{i:06}"), format!("/r/{:06}", i + 1))).collect();
    let plan = common::plan(&fs, &cands);
    assert_eq!(plan.problem_count(), n);
}

#[test]
fn suffix_policy_resolves_duplicates_in_order() {
    let fs = FakeFs::new(false);
    fs.add_file("/r/a.txt", 1);
    fs.add_file("/r/b.txt", 2);
    fs.add_file("/r/c.txt", 3);
    fs.add_file("/r/x (2).txt", 4);
    let cands = vec![
        common::file("/r/a.txt", "/r/x.txt"),
        common::file("/r/b.txt", "/r/x.txt"),
        common::file("/r/c.txt", "/r/x.txt"),
    ];
    let (plan, changed) = build_with_policy(&fs, &cands, ConflictPolicy::Suffix);
    assert!(plan.is_clean(), "{:?}", plan.rows);
    let targets: Vec<_> = plan.rows.iter().map(|r| r.target.clone().unwrap()).collect();
    assert_eq!(targets, vec![PathBuf::from("/r/x.txt"), PathBuf::from("/r/x (3).txt"), PathBuf::from("/r/x (4).txt")]);
    assert_eq!(changed, vec![1, 2]);
}

#[test]
fn cross_device_file_becomes_a_transfer_folder_a_problem() {
    let fs = FakeFs::new(false);
    fs.add_file("/r/a", 1);
    fs.add_dir("/r/d");
    fs.add_dir("/r/mnt");
    fs.mount("/r/mnt", 7);
    let plan = common::plan(&fs, &[common::file("/r/a", "/r/mnt/a"), common::cand("/r/d", "/r/mnt/d", ItemKind::Dir)]);
    assert_eq!(plan.rows[0].status, RowStatus::Ok);
    assert!(matches!(plan.ops.as_slice(), [Op::Transfer { .. }]), "{:?}", plan.ops);
    assert!(
        matches!(&plan.rows[1].status, RowStatus::Problems { problems } if problems == &vec![Problem::OtherDevice])
    );
}

/// Only a rename on the same drive waits for the file at its target to go.
#[test]
fn a_taken_target_on_another_drive_is_a_problem() {
    let fs = FakeFs::new(false);
    fs.add_file("/r/a", 1);
    fs.add_dir("/mnt");
    fs.mount("/mnt", 7);
    fs.add_file("/mnt/a", 2);
    let plan = common::plan(&fs, &[common::file("/r/a", "/mnt/a"), common::file("/mnt/a", "/mnt/b")]);
    assert_eq!(plan.rows[0].status, RowStatus::Problems { problems: vec![Problem::TargetExists] });
    assert_eq!(plan.rows[1].status, RowStatus::Ok);
}

/// Going on would leave the file that lost its place under its temp name.
#[test]
fn an_interrupted_rollback_is_finished() {
    let fs = FakeFs::new(false);
    fs.add_file("/r/a", 1);
    fs.add_file("/r/b", 2);
    let before = fs.snapshot();
    let plan = common::plan(&fs, &[common::file("/r/a", "/r/b"), common::file("/r/b", "/r/a")]);
    let (_tmp, store) = common::store();
    let header = exec::header(&store, RunKind::Run, None, None, &plan.ops);
    let run_id = header.run_id.clone();
    let mut ex = Executor::begin(&fs, &store, header, plan.ops).unwrap();
    assert!(matches!(ex.run(&AtomicBool::new(false), &mut |_, _| {}), Stop::Finished));
    fs.fail_after(1);
    assert!(!ex.rollback().is_empty());
    drop(ex);

    let journal = store.find(&run_id).unwrap();
    let found = recover::analyse(&fs, &journal).unwrap();
    let mut ex = Executor::resume(&fs, &journal, found).unwrap();
    assert!(matches!(ex.run(&AtomicBool::new(false), &mut |_, _| {}), Stop::Finished));
    assert_eq!(ex.finish().unwrap().status, EndStatus::RolledBack);
    assert_eq!(fs.snapshot(), before);
}

#[test]
fn changed_source_is_detected_at_execution() {
    let fs = FakeFs::new(false);
    fs.add_file("/r/a", 1);
    let plan = common::plan(&fs, &[common::file("/r/a", "/r/b")]);
    // The file is replaced by another one between preview and run.
    let (_tmp, store) = common::store();
    fs.rename_noreplace("/r/a".as_ref(), "/r/z".as_ref()).unwrap();
    fs.add_file("/r/a", 9);
    let header = exec::header(&store, RunKind::Run, None, None, &plan.ops);
    let mut ex = Executor::begin(&fs, &store, header, plan.ops.clone()).unwrap();
    assert!(matches!(ex.run(&AtomicBool::new(false), &mut |_, _| {}), Stop::Failed { index: 0, .. }));
}
