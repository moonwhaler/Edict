//! Move and copy output: copies, cross-drive transfers, their undo, and
//! recovery after a crash at any step.

#![allow(clippy::unwrap_used)]

mod common;

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use edict_engine::exec::{self, Executor, OpStatus, Stop};
use edict_engine::fs::{FakeFs, Fs, Identity};
use edict_engine::journal::{EndStatus, RunKind};
use edict_engine::plan::{self, Action, Candidate, Op, RowStatus};
use edict_engine::recipe::{self, OutputMode};
use edict_engine::steps::Batch;
use edict_engine::{Item, ItemKind, Problem, recover};
use proptest::prelude::*;

fn files(fs: &FakeFs) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs
        .snapshot()
        .into_iter()
        .map(|(p, _)| p)
        .filter(|p| fs.stat(p).is_ok_and(|i| i.kind == ItemKind::File))
        .collect();
    v.sort();
    v
}

fn paths(v: &[&str]) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = v.iter().map(PathBuf::from).collect();
    v.sort();
    v
}

fn copy(from: &str, to: &str) -> Candidate {
    let mut c = common::file(from, to);
    c.action = Action::Copy;
    c
}

fn move_to(from: &str, to: &str) -> Candidate {
    let mut c = common::file(from, to);
    c.action = Action::MoveTo;
    c
}

#[test]
fn copy_undo_redo() {
    let fs = FakeFs::new(false);
    fs.add_file_mtime("/r/a", 3, 111);
    fs.add_file_mtime("/r/b", 4, 222);
    let (_t, store) = common::store();
    let p = common::plan(&fs, &[copy("/r/a", "/out/x/a"), copy("/r/b", "/out/b")]);
    assert!(p.rows.iter().all(|r| r.status == RowStatus::Ok), "{:?}", p.rows);
    let run = common::execute(&fs, &store, &p);
    assert_eq!(files(&fs), paths(&["/out/b", "/out/x/a", "/r/a", "/r/b"]));
    let j = common::journal(&store, &run.run_id);
    assert_eq!(j.results.len(), 2);
    let undo = common::undo(&fs, &store, &run.run_id);
    assert_eq!(files(&fs), paths(&["/r/a", "/r/b"]));
    // Redo = undo of the undo: the copies come back.
    common::undo(&fs, &store, &undo.run_id);
    assert_eq!(files(&fs), paths(&["/out/b", "/out/x/a", "/r/a", "/r/b"]));
}

#[test]
fn undo_keeps_a_changed_copy() {
    let fs = FakeFs::new(false);
    fs.add_file_mtime("/r/a", 3, 111);
    let (_t, store) = common::store();
    let run = common::execute(&fs, &store, &common::plan(&fs, &[copy("/r/a", "/out/a")]));
    // Someone edits the copy.
    fs.remove_file(Path::new("/out/a")).unwrap();
    fs.add_file_mtime("/out/a", 9, 999);
    let j = common::journal(&store, &run.run_id);
    let ops = recover::undo_ops(&j).unwrap();
    assert!(matches!(ops.as_slice(), [Op::Uncopy { .. }, ..]));
    let header = exec::header(&store, RunKind::Undo, Some(run.run_id.clone()), None, &ops);
    let mut ex = Executor::begin(&fs, &store, header, ops).unwrap();
    let Stop::Failed { error, .. } = ex.run(&AtomicBool::new(false), &mut |_, _| {}) else { panic!("must refuse") };
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    ex.skip("kept");
    // The folder it is in can't be removed either.
    while let Stop::Failed { .. } = ex.run(&AtomicBool::new(false), &mut |_, _| {}) {
        ex.skip("kept");
    }
    ex.finish(EndStatus::Partial).unwrap();
    assert!(files(&fs).contains(&PathBuf::from("/out/a")), "a changed copy is never deleted");
}

#[test]
fn transfer_across_drives_and_back() {
    let fs = FakeFs::new(false);
    fs.add_file_mtime("/r/a", 3, 111);
    fs.add_dir("/mnt");
    fs.mount("/mnt", 7);
    let (_t, store) = common::store();
    let p = common::plan(&fs, &[move_to("/r/a", "/mnt/out/a")]);
    assert!(p.ops.iter().any(|o| matches!(o, Op::Transfer { .. })), "{:?}", p.ops);
    let run = common::execute(&fs, &store, &p);
    assert_eq!(files(&fs), paths(&["/mnt/out/a"]));
    common::undo(&fs, &store, &run.run_id);
    assert_eq!(files(&fs), paths(&["/r/a"]));
}

#[test]
fn copies_need_free_space_and_never_replace() {
    let fs = FakeFs::new(false);
    fs.add_file("/r/a", 600);
    fs.add_file("/r/b", 600);
    fs.add_file("/out/b", 1);
    fs.set_space(1000);
    let p = common::plan(&fs, &[copy("/r/a", "/out/a"), copy("/r/b", "/out/b"), copy("/r/a", "/r/a")]);
    // b's target is taken, so only a counts against the free space.
    assert_eq!(p.rows[0].status, RowStatus::Ok);
    assert_eq!(p.rows[1].status, RowStatus::Problems { problems: vec![Problem::TargetExists] });
    assert_eq!(p.rows[2].status, RowStatus::Problems { problems: vec![Problem::SameAsSource] });
    fs.set_space(500);
    let p = common::plan(&fs, &[copy("/r/a", "/out/a")]);
    assert_eq!(
        p.rows[0].status,
        RowStatus::Problems { problems: vec![Problem::NotEnoughSpace { needed: 600, available: 500 }] }
    );
}

#[test]
fn recipe_output_targets() {
    let l = recipe::parse(
        "schema = 1\nname = \"x\"\n[[param]]\nid = \"dest\"\ndefault = \"/backup\"\n[output]\nmode = \"copy\"\nto = \"{$dest}/photos\"\n[[step]]\ntype = \"template\"\nscope = \"path\"\npattern = \"{ext}/{stem}\"\n",
    )
    .unwrap();
    assert!(l.runnable(), "{:?}", l.issues);
    let params = l.recipe.param_values(&Default::default()).unwrap();
    let out = l.recipe.output_target(&params, None).unwrap();
    assert_eq!(out.action, Action::Copy);
    let dest = std::path::absolute("/backup/photos").unwrap();
    assert_eq!(out.dest.as_ref(), Some(&dest));
    let batch = Batch { output: out, tz: jiff::tz::TimeZone::UTC, ..Default::default() };
    let items = vec![
        Item::new("/r/a.jpg".into(), "/r".into(), ItemKind::File),
        Item::new("/r/d".into(), "/r".into(), ItemKind::Dir),
    ];
    let c = edict_engine::evaluate(&items, &l.recipe, &batch).candidates;
    assert_eq!(c[0].target.as_ref().unwrap(), &dest.join("jpg").join("a.jpg"));
    assert_eq!(c[0].action, Action::Copy);
    assert!(matches!(&c[1].target, Err(p) if p.contains(&Problem::CopyFolder)));
    // The CLI override wins; rename mode ignores a destination.
    let o = l.recipe.output_target(&params, Some((OutputMode::Move, "/elsewhere".into()))).unwrap();
    assert_eq!(
        (o.action, o.dest.as_deref()),
        (Action::MoveTo, Some(std::path::absolute("/elsewhere").unwrap().as_path()))
    );
    let bad = recipe::parse("schema = 1\nname = \"x\"\n[output]\nmode = \"copy\"\nto = \"/x/{stem}\"\n").unwrap();
    assert!(bad.issues.iter().any(|i| i.path == "output.to"), "{:?}", bad.issues);
}

/// FakeFs that "loses power" after a number of mutating calls: every later
/// mutation (including directory syncs) fails.
struct Crashing {
    inner: Arc<FakeFs>,
    left: AtomicUsize,
}

impl Crashing {
    fn tick(&self) -> io::Result<()> {
        let mut cur = self.left.load(Ordering::SeqCst);
        let ok = loop {
            let Some(next) = cur.checked_sub(1) else { break false };
            match self.left.compare_exchange(cur, next, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => break true,
                Err(actual) => cur = actual,
            }
        };
        if ok { Ok(()) } else { Err(io::Error::other("power lost")) }
    }
}

impl Fs for Crashing {
    fn stat(&self, p: &Path) -> io::Result<Identity> {
        self.inner.stat(p)
    }
    fn read_dir(&self, p: &Path) -> io::Result<Vec<OsString>> {
        self.inner.read_dir(p)
    }
    fn rename_noreplace(&self, a: &Path, b: &Path) -> io::Result<()> {
        self.tick()?;
        self.inner.rename_noreplace(a, b)
    }
    fn create_dir(&self, p: &Path) -> io::Result<()> {
        self.tick()?;
        self.inner.create_dir(p)
    }
    fn remove_dir(&self, p: &Path) -> io::Result<()> {
        self.tick()?;
        self.inner.remove_dir(p)
    }
    fn copy_file(&self, a: &Path, b: &Path, c: &AtomicBool) -> io::Result<()> {
        self.tick()?;
        self.inner.copy_file(a, b, c)
    }
    fn remove_file(&self, p: &Path) -> io::Result<()> {
        self.tick()?;
        self.inner.remove_file(p)
    }
    fn sync_dir(&self, p: &Path) -> io::Result<()> {
        self.tick()?;
        self.inner.sync_dir(p)
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(common::cases(300)))]

    /// Crash at any step of a batch of copies and cross-drive moves, then
    /// either resume or roll back: nothing is lost, nothing foreign is
    /// touched, no temp file remains, and the end state is exactly the
    /// planned one (resume) or the original one (rollback).
    #[test]
    fn crash_anywhere_then_recover(
        kinds in proptest::collection::vec(any::<bool>(), 1..5),
        crash_at in 0usize..30,
        resume in any::<bool>(),
        foreign in any::<bool>(),
    ) {
        let fake = Arc::new(FakeFs::new(false));
        fake.add_dir("/mnt");
        fake.mount("/mnt", 7);
        let mut cands = Vec::new();
        let mut planned = Vec::new();
        let mut original = Vec::new();
        for (k, is_copy) in kinds.iter().enumerate() {
            let src = format!("/r/f{k}");
            fake.add_file_mtime(&src, 10 + k as u64, 100 + k as i64);
            original.push(PathBuf::from(&src));
            if *is_copy {
                let to = format!("/r/out/f{k}");
                cands.push(copy(&src, &to));
                planned.push(PathBuf::from(&src));
                planned.push(PathBuf::from(&to));
            } else {
                let to = format!("/mnt/f{k}");
                cands.push(move_to(&src, &to));
                planned.push(PathBuf::from(&to));
            }
        }
        let p = plan::build(&*fake, &cands);
        prop_assert!(p.rows.iter().all(|r| r.status == RowStatus::Ok), "{:?}", p.rows);
        let (_t, store) = common::store();
        let crashing = Crashing { inner: fake.clone(), left: AtomicUsize::new(crash_at) };
        let header = exec::header(&store, RunKind::Run, None, None, &p.ops);
        let run_id = header.run_id.clone();
        {
            let mut ex = Executor::begin(&crashing, &store, header, p.ops.clone()).unwrap();
            let stop = ex.run(&AtomicBool::new(false), &mut |_, _| {});
            if matches!(stop, Stop::Finished) {
                ex.finish(EndStatus::Complete).unwrap();
            }
            // Otherwise: the process dies here, the journal stays incomplete.
        }
        let journal = common::journal(&store, &run_id);
        if journal.end.is_some() {
            prop_assert_eq!(files(&fake), { let mut v = planned.clone(); v.sort(); v });
            return Ok(());
        }
        // A foreign file may appear at a target that is not ours yet.
        let mut foreign_path = None;
        if foreign
            && let Some(Op::Copy { to, .. } | Op::Transfer { to, .. }) =
                journal.ops.iter().enumerate().find(|(i, _)| !journal.results.contains_key(i)).map(|(_, o)| o)
            && fake.stat(to).is_err()
            && fake.stat(to.parent().unwrap()).is_ok()
        {
            fake.add_file_mtime(to, 1, 5);
            foreign_path = Some(to.clone());
        }
        let status = recover::analyse(&*fake, &journal).unwrap();
        let mut ex = Executor::resume(&*fake, &journal, status).unwrap();
        if resume {
            loop {
                match ex.run(&AtomicBool::new(false), &mut |_, _| {}) {
                    Stop::Finished => break,
                    Stop::Failed { .. } => { ex.skip("blocked"); }
                    Stop::Cancelled => unreachable!(),
                }
            }
            let st = ex.natural_status();
            ex.finish(st).unwrap();
        } else {
            let issues = ex.rollback();
            prop_assert!(issues.is_empty(), "{:?}", issues);
            ex.finish(EndStatus::RolledBack).unwrap();
        }
        let now = files(&fake);
        prop_assert!(!now.iter().any(|p| p.to_string_lossy().contains(".~rn-")), "temp left: {:?}", now);
        if let Some(f) = &foreign_path {
            prop_assert!(fake.stat(f).is_ok_and(|i| i.len == 1), "foreign file touched");
        }
        // Every original file still exists somewhere (source or its target).
        for (k, src) in original.iter().enumerate() {
            let target = if kinds[k] { None } else { Some(PathBuf::from(format!("/mnt/f{k}"))) };
            let present = now.contains(src) || target.as_ref().is_some_and(|t| now.contains(t) && Some(t) != foreign_path.as_ref());
            prop_assert!(present, "lost f{}: {:?}", k, now);
        }
        let mut expect: Vec<PathBuf> = if resume || foreign_path.is_some() {
            Vec::new()
        } else {
            original.clone()
        };
        if !resume && foreign_path.is_none() {
            expect.sort();
            prop_assert_eq!(now, expect);
        } else if resume && foreign_path.is_none() {
            let mut v = planned.clone();
            v.sort();
            prop_assert_eq!(now, v);
        }
        let _ = OpStatus::Done;
    }
}
