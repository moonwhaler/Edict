//! Integration tests on the real filesystem (temp directories). Run on all
//! three CI systems; the Linux job also runs them on vfat/exfat/casefold mounts
//! via EDICT_TEST_ROOT.

#![allow(clippy::unwrap_used)]

mod common;

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use edict_engine::exec::{self, Executor, Stop};
use edict_engine::fs::{Fs, Identity, RealFs};
use edict_engine::journal::{EndStatus, Journal, RunKind};
use edict_engine::plan::{Candidate, RowStatus};
use edict_engine::{ItemKind, recover};
use proptest::prelude::*;

/// A temp dir, optionally below EDICT_TEST_ROOT (a special mount).
fn tempdir() -> tempfile::TempDir {
    match std::env::var_os("EDICT_TEST_ROOT") {
        Some(root) => tempfile::tempdir_in(root).unwrap(),
        None => tempfile::tempdir().unwrap(),
    }
}

/// Relative path -> content, for every file below `root`; dirs as "<dir>".
fn tree(root: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for e in walkdir::WalkDir::new(root).min_depth(1) {
        let e = e.unwrap();
        let rel = e.path().strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
        let content =
            if e.file_type().is_dir() { "<dir>".to_owned() } else { std::fs::read_to_string(e.path()).unwrap() };
        out.insert(rel, content);
    }
    out
}

fn write(root: &Path, rel: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, format!("content of {rel}")).unwrap();
}

fn run_and_undo(root: &Path, cands: Vec<Candidate>, expect: &[(&str, &str)]) {
    let before = tree(root);
    let plan = common::plan(&RealFs, &cands);
    assert!(plan.is_clean(), "{:#?}", plan.rows);
    let (_t, store) = common::store();
    let s = common::execute(&RealFs, &store, &plan);
    let after = tree(root);
    for (path, content_of) in expect {
        assert_eq!(
            after.get(*path).map(String::as_str),
            Some(format!("content of {content_of}").as_str()),
            "{after:#?}"
        );
    }
    assert!(!after.keys().any(|k| k.contains(".~rn-")));
    common::undo(&RealFs, &store, &s.run_id);
    assert_eq!(tree(root), before);
}

#[test]
fn swap_two_files() {
    let d = tempdir();
    let r = d.path();
    write(r, "a.txt");
    write(r, "b.txt");
    run_and_undo(
        r,
        vec![common::file(r.join("a.txt"), r.join("b.txt")), common::file(r.join("b.txt"), r.join("a.txt"))],
        &[("b.txt", "a.txt"), ("a.txt", "b.txt")],
    );
}

#[test]
fn three_cycle() {
    let d = tempdir();
    let r = d.path();
    for n in ["1", "2", "3"] {
        write(r, n);
    }
    run_and_undo(
        r,
        vec![
            common::file(r.join("1"), r.join("2")),
            common::file(r.join("2"), r.join("3")),
            common::file(r.join("3"), r.join("1")),
        ],
        &[("2", "1"), ("3", "2"), ("1", "3")],
    );
}

#[test]
fn case_only_rename() {
    let d = tempdir();
    let r = d.path();
    write(r, "photo.jpg");
    run_and_undo(r, vec![common::file(r.join("photo.jpg"), r.join("Photo.JPG"))], &[("Photo.JPG", "photo.jpg")]);
}

#[test]
fn move_into_new_subfolders() {
    let d = tempdir();
    let r = d.path();
    write(r, "song.flac");
    run_and_undo(
        r,
        vec![common::file(r.join("song.flac"), r.join("Artist").join("Album").join("01 Song.flac"))],
        &[("Artist/Album/01 Song.flac", "song.flac")],
    );
}

#[test]
fn rename_folder_and_its_files() {
    let d = tempdir();
    let r = d.path();
    write(r, "old/x.txt");
    write(r, "old/y.txt");
    run_and_undo(
        r,
        vec![
            common::file(r.join("old/x.txt"), r.join("old/x2.txt")),
            common::cand(r.join("old"), r.join("new"), ItemKind::Dir),
        ],
        &[("new/x2.txt", "old/x.txt"), ("new/y.txt", "old/y.txt")],
    );
}

#[test]
fn existing_target_is_never_overwritten() {
    let d = tempdir();
    let r = d.path();
    write(r, "a");
    write(r, "b");
    let plan = common::plan(&RealFs, &[common::file(r.join("a"), r.join("b"))]);
    assert!(!plan.is_clean());
    // Even if a caller ignores the plan, the rename primitive refuses.
    let err = RealFs.rename_noreplace(&r.join("a"), &r.join("b")).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read_to_string(r.join("b")).unwrap(), "content of b");
}

#[cfg(windows)]
#[test]
fn reserved_names_are_problems() {
    use edict_engine::names::{NameRules, check_name};
    assert!(!check_name("aux.txt", NameRules::CurrentOs).is_empty());
}

#[cfg(target_os = "macos")]
#[test]
fn nfd_names_round_trip() {
    let d = tempdir();
    let r = d.path();
    let nfd = "Cafe\u{301}.txt";
    std::fs::write(r.join(nfd), "content of x").unwrap();
    let plan = common::plan(&RealFs, &[common::file(r.join(nfd), r.join("Caf\u{e9}.txt"))]);
    assert!(plan.is_clean(), "{:#?}", plan.rows);
}

/// RealFs that fails the n-th mutating operation once.
struct Faulty {
    left: Mutex<Option<usize>>,
}

impl Faulty {
    fn tick(&self) -> io::Result<()> {
        let mut left = self.left.lock().unwrap();
        match *left {
            Some(0) => {
                *left = None;
                Err(io::Error::new(io::ErrorKind::PermissionDenied, "injected"))
            }
            Some(n) => {
                *left = Some(n - 1);
                Ok(())
            }
            None => Ok(()),
        }
    }
}

impl Fs for Faulty {
    fn stat(&self, path: &Path) -> io::Result<Identity> {
        RealFs.stat(path)
    }
    fn read_dir(&self, path: &Path) -> io::Result<Vec<std::ffi::OsString>> {
        RealFs.read_dir(path)
    }
    fn rename_noreplace(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.tick()?;
        RealFs.rename_noreplace(from, to)
    }
    fn create_dir(&self, path: &Path) -> io::Result<()> {
        self.tick()?;
        RealFs.create_dir(path)
    }
    fn remove_dir(&self, path: &Path) -> io::Result<()> {
        self.tick()?;
        RealFs.remove_dir(path)
    }
    fn copy_file(&self, from: &Path, to: &Path, cancel: &AtomicBool) -> io::Result<()> {
        self.tick()?;
        RealFs.copy_file(from, to, cancel)
    }
    fn remove_file(&self, path: &Path) -> io::Result<()> {
        self.tick()?;
        RealFs.remove_file(path)
    }
}

const POOL: &[&str] = &["a", "b", "c", "A", "e.txt", "sub/a", "f"];

proptest! {
    #![proptest_config(ProptestConfig::with_cases(common::cases(48)))]

    /// Same sequences as the in-memory property tests, against the real disk,
    /// to validate that FakeFs models reality.
    #[test]
    fn real_disk_crash_recovery(
        files in proptest::sample::subsequence(&POOL[..5], 1..=5),
        targets in proptest::collection::vec(proptest::sample::select(POOL), 5),
        crash in 0.0f64..1.0,
        resume in any::<bool>(),
    ) {
        let d = tempdir();
        let r = d.path();
        // Skip pairs that collide on case-insensitive filesystems.
        let mut files: Vec<&str> = files;
        let mut seen = std::collections::BTreeSet::new();
        files.retain(|f| seen.insert(f.to_lowercase()));
        for f in &files {
            write(r, f);
        }
        let cands: Vec<Candidate> = files.iter().zip(&targets).map(|(f, t)| common::file(r.join(f), r.join(t))).collect();
        let before = tree(r);
        let plan = common::plan(&RealFs, &cands);
        let ok_rows: Vec<PathBuf> =
            plan.rows.iter().filter(|r| r.status == RowStatus::Ok).filter_map(|r| r.final_path.clone()).collect();
        if plan.ops.is_empty() {
            return Ok(());
        }
        let crash = ((crash * plan.ops.len() as f64) as usize).min(plan.ops.len() - 1);
        let (_t, store) = common::store();
        let faulty = Faulty { left: Mutex::new(Some(crash)) };
        let run_id = {
            let header = exec::header(&store, RunKind::Run, None, None, &plan.ops);
            let id = header.run_id.clone();
            let mut ex = Executor::begin(&faulty, &store, header, plan.ops.clone()).unwrap();
            let stop = ex.run(&AtomicBool::new(false), &mut |_, _| {});
            prop_assert!(matches!(stop, Stop::Failed { .. }), "{:?}", stop);
            id
        };
        let journal = Journal::read(&store.journal_path(&run_id)).unwrap();
        let status = recover::analyse(&RealFs, &journal).unwrap();
        let done = status.iter().take_while(|s| **s == exec::OpStatus::Done).count();
        prop_assert_eq!(done, crash);
        let mut ex = Executor::resume(&RealFs, &journal, status).unwrap();
        if resume {
            let stop = ex.run(&AtomicBool::new(false), &mut |_, _| {});
            prop_assert!(matches!(stop, Stop::Finished), "{:?}", stop);
            ex.finish(EndStatus::Complete).unwrap();
            for p in ok_rows {
                prop_assert!(p.exists(), "{:?} missing", p);
            }
            prop_assert!(!tree(r).keys().any(|k| k.contains(".~rn-")));
        } else {
            prop_assert!(ex.rollback().is_empty());
            ex.finish(EndStatus::RolledBack).unwrap();
            prop_assert_eq!(tree(r), before);
        }
    }
}

#[test]
fn copy_keeps_times_and_permissions_and_undo_spares_edited_copies() {
    let d = tempdir();
    let r = d.path();
    let src = r.join("a.txt");
    std::fs::write(&src, b"hello").unwrap();
    let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
    std::fs::File::options().write(true).open(&src).unwrap().set_modified(old).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o640)).unwrap();
    }
    let (_t, store) = common::store();
    let mut c = common::file(&src, r.join("out/b.txt"));
    c.action = edict_engine::plan::Action::Copy;
    c.verify = true;
    let p = common::plan(&RealFs, &[c]);
    let run = common::execute(&RealFs, &store, &p);
    let copy = r.join("out/b.txt");
    assert_eq!(std::fs::read(&copy).unwrap(), b"hello");
    assert_eq!(std::fs::metadata(&copy).unwrap().modified().unwrap(), old);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&copy).unwrap().permissions().mode() & 0o777, 0o640);
    }
    assert!(
        std::fs::read_dir(r.join("out")).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".~rn-"))
    );
    // Edit the copy: undo must keep it.
    std::fs::write(&copy, b"edited!").unwrap();
    let j = common::journal(&store, &run.run_id);
    let ops = recover::undo_ops(&j).unwrap();
    let header = exec::header(&store, RunKind::Undo, Some(run.run_id), None, &ops);
    let mut ex = Executor::begin(&RealFs, &store, header, ops).unwrap();
    assert!(matches!(ex.run(&AtomicBool::new(false), &mut |_, _| {}), Stop::Failed { .. }));
    assert_eq!(std::fs::read(&copy).unwrap(), b"edited!");
    assert!(src.exists());
}

/// Across two real volumes (the special-filesystems CI job: the test root is
/// a loop mount, the system temp dir another filesystem): a move becomes a
/// transfer, and undo brings the file back.
#[test]
fn transfer_between_volumes() {
    let Some(root) = std::env::var_os("EDICT_TEST_ROOT") else { return };
    let src_dir = tempfile::tempdir_in(root).unwrap();
    let dst_dir = tempfile::tempdir().unwrap();
    let (a, b) = (src_dir.path().join("a.txt"), dst_dir.path().join("sub/a.txt"));
    std::fs::write(&a, b"payload").unwrap();
    let (_t, store) = common::store();
    let mut c = common::file(&a, &b);
    c.action = edict_engine::plan::Action::MoveTo;
    let p = common::plan(&RealFs, &[c]);
    assert_eq!(p.rows[0].status, RowStatus::Ok, "{:?}", p.rows);
    assert!(p.ops.iter().any(|o| matches!(o, edict_engine::Op::Transfer { .. })), "{:?}", p.ops);
    let run = common::execute(&RealFs, &store, &p);
    assert!(!a.exists());
    assert_eq!(std::fs::read(&b).unwrap(), b"payload");
    common::undo(&RealFs, &store, &run.run_id);
    assert_eq!(std::fs::read(&a).unwrap(), b"payload");
    assert!(!b.exists());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(common::cases(48)))]

    /// A power cut: the run stops at some operation and the journal loses
    /// its last bytes (written but never reached the disk), anywhere from
    /// nothing to everything logged since the run began. Recovery works from
    /// what is on disk, so rolling back still restores every file.
    #[test]
    fn power_cut_with_a_torn_journal_rolls_back_cleanly(
        files in proptest::sample::subsequence(&POOL[..5], 1..=5),
        targets in proptest::collection::vec(proptest::sample::select(POOL), 5),
        crash in 0.0f64..1.0,
        lost in 0.0f64..1.0,
    ) {
        let d = tempdir();
        let r = d.path();
        let mut files: Vec<&str> = files;
        let mut seen = std::collections::BTreeSet::new();
        files.retain(|f| seen.insert(f.to_lowercase()));
        for f in &files {
            write(r, f);
        }
        let cands: Vec<Candidate> = files.iter().zip(&targets).map(|(f, t)| common::file(r.join(f), r.join(t))).collect();
        let before = tree(r);
        let plan = common::plan(&RealFs, &cands);
        if plan.ops.is_empty() {
            return Ok(());
        }
        let crash = ((crash * plan.ops.len() as f64) as usize).min(plan.ops.len() - 1);
        let (_t, store) = common::store();
        let faulty = Faulty { left: Mutex::new(Some(crash)) };
        let header = exec::header(&store, RunKind::Run, None, None, &plan.ops);
        let path = store.journal_path(&header.run_id);
        let logged_at_start = {
            let mut ex = Executor::begin(&faulty, &store, header, plan.ops.clone()).unwrap();
            let at_start = std::fs::metadata(&path).unwrap().len();
            let stop = ex.run(&AtomicBool::new(false), &mut |_, _| {});
            prop_assert!(matches!(stop, Stop::Failed { .. }), "{:?}", stop);
            at_start
        };
        // Cut the journal somewhere between "run began" and its end.
        let full = std::fs::metadata(&path).unwrap().len();
        let keep = logged_at_start + ((full - logged_at_start) as f64 * (1.0 - lost)) as u64;
        std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_len(keep).unwrap();

        let journal = Journal::read(&path).unwrap();
        let status = recover::analyse(&RealFs, &journal).unwrap();
        let mut ex = Executor::resume(&RealFs, &journal, status).unwrap();
        prop_assert!(ex.rollback().is_empty());
        ex.finish(EndStatus::RolledBack).unwrap();
        prop_assert_eq!(tree(r), before);
    }
}
