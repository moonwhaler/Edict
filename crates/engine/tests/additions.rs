//! Engine additions for the app: cache, cancellation, journal pruning.

#![allow(clippy::unwrap_used)]

mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use edict_engine::fs::{CachedFs, FakeFs};
use edict_engine::plan::{self, Candidate, ConflictPolicy, RowStatus};
use edict_engine::recipe;
use edict_engine::steps::Batch;
use edict_engine::{Item, ItemKind};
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
    assert!(store.undone().unwrap().contains(&r1.run_id));

    // Keep one chain: the newest. Run 1 and its undo go together.
    let removed = store.prune(1, 0).unwrap();
    assert_eq!(removed, 3);
    let left: Vec<String> = store.journals().unwrap().into_iter().map(|j| j.unwrap().header.run_id).collect();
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
        let header =
            edict_engine::exec::header(&store, edict_engine::journal::RunKind::Run, None, None, &plan.ops);
        let _ex = edict_engine::exec::Executor::begin(&fs, &store, header, plan.ops).unwrap();
        // dropped without finishing: incomplete
    }
    common::execute(&fs, &store, &common::plan(&fs, &[common::file("/r/b", "/r/b1")]));
    assert_eq!(store.prune(1, 0).unwrap(), 0);
    assert_eq!(store.incomplete().unwrap().len(), 1);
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
