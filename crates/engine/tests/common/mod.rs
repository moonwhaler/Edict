#![allow(dead_code, clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use edict_engine::ItemKind;
use edict_engine::exec::{self, Executor, Stop, Summary};
use edict_engine::fs::Fs;
use edict_engine::journal::{EndStatus, Journal, RunKind};
use edict_engine::plan::{self, Candidate, Plan};
use edict_engine::recover;
use edict_engine::store::Store;

/// Case count: `PROPTEST_CASES` if set, else the given default.
pub fn cases(default: u32) -> u32 {
    std::env::var("PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

pub fn store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("data")).unwrap();
    (dir, store)
}

pub fn cand(source: impl Into<PathBuf>, target: impl Into<PathBuf>, kind: ItemKind) -> Candidate {
    Candidate { source: source.into(), kind, target: Ok(target.into()) }
}

pub fn file(source: impl Into<PathBuf>, target: impl Into<PathBuf>) -> Candidate {
    cand(source, target, ItemKind::File)
}

/// Runs a plan to completion; panics on failure.
pub fn execute(fs: &dyn Fs, store: &Store, plan: &Plan) -> Summary {
    let header = exec::header(store, RunKind::Run, None, None, &plan.ops);
    let mut ex = Executor::begin(fs, store, header, plan.ops.clone()).unwrap();
    match ex.run(&AtomicBool::new(false), &mut |_, _| {}) {
        Stop::Finished => ex.finish(EndStatus::Complete).unwrap(),
        other => panic!("run stopped: {other:?}"),
    }
}

/// Undoes a finished run; returns the summary of the undo run.
pub fn undo(fs: &dyn Fs, store: &Store, run_id: &str) -> Summary {
    let journal = store.find(run_id).unwrap();
    let ops = recover::undo_ops(&journal).unwrap();
    let header = exec::header(store, RunKind::Undo, Some(run_id.to_owned()), None, &ops);
    let mut ex = Executor::begin(fs, store, header, ops).unwrap();
    match ex.run(&AtomicBool::new(false), &mut |_, _| {}) {
        Stop::Finished => ex.finish(EndStatus::Complete).unwrap(),
        other => panic!("undo stopped: {other:?}"),
    }
}

pub fn plan(fs: &dyn Fs, cands: &[Candidate]) -> Plan {
    plan::build(fs, cands)
}

pub fn journal(store: &Store, run_id: &str) -> Journal {
    store.find(run_id).unwrap()
}

pub fn under(root: &Path, name: &str) -> PathBuf {
    root.join(name)
}
