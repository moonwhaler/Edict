//! Engine additions for the app: cache, cancellation, journal pruning.

#![allow(clippy::unwrap_used)]

mod common;

use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use edict_engine::exec::{Executor, Stop};
use edict_engine::fs::{CachedFs, FakeFs, Fs};
use edict_engine::journal::{EndStatus, RunKind};
use edict_engine::plan::{self, Candidate, ConflictPolicy, RowStatus};
use edict_engine::recover::UndoError;
use edict_engine::steps::Batch;
use edict_engine::{Item, ItemKind};
use edict_engine::{recipe, recover};
use proptest::prelude::*;

#[test]
fn prune_keeps_undo_chains_whole() {
    let fs = FakeFs::new(false);
    for n in ["a", "b", "c"] {
        fs.add_file(format!("/r/{n}"), 0);
    }
    let (_t, store) = common::store();
    // run 1 (a -> a1), undone; run 2 (b -> b1); run 3 (c -> c1).
    let r1 = common::execute(&fs, &store, &common::plan(&fs, &[common::file("/r/a", "/r/a1")]));
    let u1 = common::undo(&fs, &store, &r1.run_id);
    let _r2 = common::execute(&fs, &store, &common::plan(&fs, &[common::file("/r/b", "/r/b1")]));
    let r3 = common::execute(&fs, &store, &common::plan(&fs, &[common::file("/r/c", "/r/c1")]));
    assert!(store.undone().unwrap().fully.contains(&r1.run_id));

    // Keep one chain: the newest. Run 1 and its undo go together.
    let removed = store.prune(1, 0).unwrap();
    assert_eq!(removed, 3);
    let left: Vec<String> = store.runs().unwrap().into_iter().map(|j| j.unwrap().header.run_id).collect();
    assert_eq!(left, vec![r3.run_id.clone()]);
    assert!(!left.contains(&u1.run_id));

    // Generous limits delete nothing.
    assert_eq!(store.prune(100, 0).unwrap(), 0);
    assert_eq!(store.prune(0, 30).unwrap(), 0);
}

#[test]
fn incomplete_journals_survive_pruning() {
    let fs = FakeFs::new(false);
    fs.add_file("/r/a", 0);
    fs.add_file("/r/b", 0);
    let (_t, store) = common::store();
    {
        let plan = common::plan(&fs, &[common::file("/r/a", "/r/a1")]);
        let header = edict_engine::exec::header(&store, RunKind::Run, None, None, &plan.ops);
        let _ex = Executor::begin(&fs, &store, header, plan.ops).unwrap();
        // dropped without finishing: incomplete
    }
    common::execute(&fs, &store, &common::plan(&fs, &[common::file("/r/b", "/r/b1")]));
    assert_eq!(store.prune(1, 0).unwrap(), 0);
    assert_eq!(store.incomplete().unwrap().len(), 1);
}

#[test]
fn a_torn_journal_tail_does_not_block_recovery() {
    let fs = FakeFs::new(false);
    fs.add_file("/r/a", 0);
    for tail in [&b"{\"t\":\"do"[..], b"\0\0\0\0", b"{\"t\":\"done\",\"upto\":1}", b"\xff\n{\"t\":\"ready\"}\n"] {
        let (_t, store) = common::store();
        let plan = common::plan(&fs, &[common::file("/r/a", "/r/b")]);
        let header = edict_engine::exec::header(&store, RunKind::Run, None, None, &plan.ops);
        let path = store.journal_path(&header.run_id);
        drop(Executor::begin(&fs, &store, header, plan.ops).unwrap());
        std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(tail).unwrap();

        let journal = store.incomplete().unwrap().remove(0);
        let status = recover::analyse(&fs, &journal).unwrap();
        let mut ex = Executor::resume(&fs, &journal, status).unwrap();
        assert!(matches!(ex.run(&AtomicBool::new(false), &mut |_, _| {}), Stop::Finished));
        let run = ex.finish().unwrap();
        assert!(store.incomplete().unwrap().is_empty(), "tail {tail:?}");
        common::undo(&fs, &store, &run.run_id);
    }
}

/// Only the line break after the end marker is missing.
#[test]
fn a_torn_end_marker_is_recovered() {
    let fs = FakeFs::new(false);
    fs.add_file("/r/a", 0);
    let (_t, store) = common::store();
    let run = common::execute(&fs, &store, &common::plan(&fs, &[common::file("/r/a", "/r/b")]));
    let path = store.journal_path(&run.run_id);
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text.trim_end()).unwrap();

    let journal = store.incomplete().unwrap().remove(0);
    let status = recover::analyse(&fs, &journal).unwrap();
    Executor::resume(&fs, &journal, status).unwrap().finish().unwrap();
    assert!(store.incomplete().unwrap().is_empty());
    common::undo(&fs, &store, &run.run_id);
}

#[test]
fn a_journal_cut_before_ready_blocks_nothing_and_is_pruned() {
    let fs = FakeFs::new(false);
    fs.add_file("/r/a", 0);
    let (_t, store) = common::store();
    let plan = common::plan(&fs, &[common::file("/r/a", "/r/b")]);
    let header = edict_engine::exec::header(&store, RunKind::Run, None, None, &plan.ops);
    let path = store.journal_path(&header.run_id);
    drop(Executor::begin(&fs, &store, header, plan.ops).unwrap());
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, &text[..text.find("ready").unwrap()]).unwrap();
    assert!(store.incomplete().unwrap().is_empty());
    {
        let _running = store.lock().unwrap();
        assert_eq!(store.prune(100, 100).unwrap(), 0, "a run in progress may be writing it");
    }
    assert_eq!(store.prune(100, 100).unwrap(), 1);
    assert!(!path.exists());
}

/// An undo stopped inside a swap leaves nothing half swapped, and undoing
/// the run again finishes it.
#[test]
fn a_stopped_undo_can_be_continued() {
    let fs = FakeFs::new(false);
    for n in ["a", "b", "c", "d"] {
        fs.add_file(format!("/r/{n}"), 0);
    }
    let before = fs.snapshot();
    let (_t, store) = common::store();
    let swaps = [("a", "b"), ("b", "a"), ("c", "d"), ("d", "c")]
        .map(|(f, t)| common::file(format!("/r/{f}"), format!("/r/{t}")));
    let run = common::execute(&fs, &store, &common::plan(&fs, &swaps));

    let ops = store.undo_ops(&run.run_id).unwrap();
    assert_eq!(ops.len(), 6);
    let header = edict_engine::exec::header(&store, RunKind::Undo, Some(run.run_id.clone()), None, &ops);
    let mut ex = Executor::begin(&fs, &store, header, ops).unwrap();
    let cancel = AtomicBool::new(false);
    let stop = ex.run(&cancel, &mut |done, _| cancel.store(done == 4, Ordering::Relaxed));
    assert!(matches!(stop, Stop::Cancelled));
    assert!(ex.settle().is_empty());
    assert_eq!(ex.finish().unwrap().status, EndStatus::Partial);
    assert!(fs.snapshot().iter().all(|(p, _)| !p.to_string_lossy().contains(".~rn-")), "{:?}", fs.snapshot());

    let undone = store.undone().unwrap();
    assert!(!undone.fully.contains(&run.run_id));
    assert!(undone.partly.contains_key(&run.run_id));
    assert_eq!(store.last_undoable().unwrap().as_ref(), Some(&run.run_id));
    let rest = store.undo_ops(&run.run_id).unwrap();
    assert_eq!(rest.len(), 3);
    let header = edict_engine::exec::header(&store, RunKind::Undo, Some(run.run_id.clone()), None, &rest);
    let mut ex = Executor::begin(&fs, &store, header, rest).unwrap();
    assert!(matches!(ex.run(&AtomicBool::new(false), &mut |_, _| {}), Stop::Finished));
    assert_eq!(ex.finish().unwrap().status, EndStatus::Complete);
    assert_eq!(fs.snapshot(), before);
    assert!(store.undone().unwrap().fully.contains(&run.run_id));
    assert!(matches!(store.undo_ops(&run.run_id), Err(UndoError::AlreadyUndone(_))));
}

/// A run or undo that skipped every file changed nothing: it ends as partial,
/// and is neither undone itself nor makes another run count as undone.
#[test]
fn skipping_everything_leaves_nothing_in_effect() {
    let fs = FakeFs::new(false);
    for n in ["a", "b", "c"] {
        fs.add_file(format!("/r/{n}"), 0);
    }
    let (_t, store) = common::store();
    let skip_all = |kind, undo_of, ops: Vec<plan::Op>| {
        let header = edict_engine::exec::header(&store, kind, undo_of, None, &ops);
        let mut ex = Executor::begin(&fs, &store, header, ops).unwrap();
        while let Stop::Failed { error, .. } = ex.run(&AtomicBool::new(false), &mut |_, _| {}) {
            ex.skip(&error.to_string());
        }
        let summary = ex.finish().unwrap();
        assert_eq!((summary.status, summary.done), (EndStatus::Partial, 0));
        assert!(!store.runs().unwrap().pop().unwrap().unwrap().in_effect());
        summary.run_id
    };
    let pairs = [common::file("/r/a", "/r/a1"), common::file("/r/b", "/r/b1")];
    let run = common::execute(&fs, &store, &common::plan(&fs, &pairs)).run_id;

    for (from, to) in [("/r/a1", "/r/a2"), ("/r/b1", "/r/b2")] {
        fs.rename_noreplace(from.as_ref(), to.as_ref()).unwrap();
    }
    skip_all(RunKind::Undo, Some(run.clone()), store.undo_ops(&run).unwrap());
    let undone = store.undone().unwrap();
    assert!(undone.fully.is_empty() && undone.partly.is_empty());

    let ops = common::plan(&fs, &[common::file("/r/c", "/r/c1")]).ops;
    fs.rename_noreplace("/r/c".as_ref(), "/r/c2".as_ref()).unwrap();
    let nothing = skip_all(RunKind::Run, None, ops);
    assert!(matches!(store.undo_ops(&nothing), Err(UndoError::NothingToUndo(_))));
    assert_eq!(store.last_undoable().unwrap(), Some(run.clone()));

    for (from, to) in [("/r/a2", "/r/a1"), ("/r/b2", "/r/b1")] {
        fs.rename_noreplace(from.as_ref(), to.as_ref()).unwrap();
    }
    assert_eq!(common::undo(&fs, &store, &run).status, EndStatus::Complete);
}

#[test]
fn run_info_matches_the_whole_journal() {
    let fs = FakeFs::new(false);
    fs.add_file("/r/a", 0);
    let (_t, store) = common::store();
    let run = common::execute(&fs, &store, &common::plan(&fs, &[common::file("/r/a", "/r/new/a")]));
    let info = store.runs().unwrap().remove(0).unwrap();
    assert_eq!((info.end, info.rename_count()), (Some(EndStatus::Complete), 1));
    assert!(info.in_effect() && info.reached_the_end());
    // Journals written without the count are read in full for it.
    let path = store.journal_path(&run.run_id);
    let text = std::fs::read_to_string(&path).unwrap().replacen(",\"renames\":1", "", 1);
    std::fs::write(&path, text).unwrap();
    let info = store.runs().unwrap().remove(0).unwrap();
    assert_eq!((info.header.renames, info.rename_count()), (None, 1));
}

#[test]
fn cancelled_work_returns_none() {
    let cancel = AtomicBool::new(true);
    let fs = FakeFs::new(false);
    fs.add_file("/r/a", 0);
    let cands = vec![common::file("/r/a", "/r/b")];
    assert!(plan::build_cancellable(&fs, &cands, &cancel).is_none());
    assert!(plan::build_with_policy_cancellable(&fs, &cands, ConflictPolicy::Suffix, &cancel).is_none());
    let r = recipe::parse("schema = 1\nname = \"x\"\n[[step]]\ntype = \"case\"\nmode = \"upper\"\n").unwrap().recipe;
    let items = vec![Item::new("/r/a".into(), "/r".into(), ItemKind::File)];
    assert!(edict_engine::pipeline::evaluate_cancellable(&items, &r, &Batch::default(), &cancel).is_none());
    assert!(edict_engine::scan::scan_cancellable(&[PathBuf::from(".")], &Default::default(), &cancel).is_none());
    let go = AtomicBool::new(false);
    assert!(plan::build_cancellable(&fs, &cands, &go).is_some());
}

#[test]
fn token_metadata_goes_through_the_batch_fs() {
    let fake = Arc::new(FakeFs::new(false));
    fake.add_file("/r/a.txt", 1234);
    let batch = Batch { fs: fake, tz: jiff::tz::TimeZone::UTC, ..Default::default() };
    let r = recipe::parse("schema = 1\nname = \"x\"\n[[step]]\ntype = \"template\"\npattern = \"{size}\"\n")
        .unwrap()
        .recipe;
    let items = vec![Item::new("/r/a.txt".into(), "/r".into(), ItemKind::File)];
    let c = edict_engine::evaluate(&items, &r, &batch).candidates;
    assert_eq!(c[0].target.as_ref().unwrap(), &PathBuf::from("/r/1234.txt"));
}

const POOL: &[&str] = &["a", "b", "c", "A", "e.txt", "sub/a", "f"];

proptest! {
    #![proptest_config(ProptestConfig::with_cases(common::cases(200)))]

    /// Planning through the cache gives exactly the plan the real thing gives.
    #[test]
    fn cached_fs_plans_identically(
        insensitive in any::<bool>(),
        files in proptest::sample::subsequence(&POOL[..5], 1..=5),
        targets in proptest::collection::vec(proptest::sample::select(POOL), 5),
    ) {
        let fake = Arc::new(FakeFs::new(insensitive));
        let mut files: Vec<&str> = files;
        if insensitive {
            let mut seen = std::collections::BTreeSet::new();
            files.retain(|f| seen.insert(f.to_lowercase()));
        }
        for (i, f) in files.iter().enumerate() {
            fake.add_file(format!("/r/{f}"), i as u64);
        }
        let cands: Vec<Candidate> = files.iter().zip(&targets).map(|(f, t)| common::file(format!("/r/{f}"), format!("/r/{t}"))).collect();
        let direct = plan::build(&*fake, &cands);
        let cached = CachedFs::new(fake.clone());
        // Twice: the second run is served from the cache.
        let first = plan::build(&cached, &cands);
        let second = plan::build(&cached, &cands);
        for p in [&first, &second] {
            prop_assert_eq!(p.rows.len(), direct.rows.len());
            for (a, b) in p.rows.iter().zip(&direct.rows) {
                prop_assert_eq!(&a.status, &b.status);
                prop_assert_eq!(&a.final_path, &b.final_path);
            }
            let ok = |pl: &plan::Plan| pl.rows.iter().filter(|r| r.status == RowStatus::Ok).count();
            prop_assert_eq!(ok(p), ok(&direct));
            prop_assert_eq!(p.ops.len(), direct.ops.len());
        }
    }
}
