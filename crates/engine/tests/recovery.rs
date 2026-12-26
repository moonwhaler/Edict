//! Recovery when the world changed between the crash and the next start, and
//! undo over several runs: other device or inode numbers, a missing drive,
//! files moved or replaced by hand.

#![allow(clippy::unwrap_used)]

mod common;

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use edict_engine::ItemKind;
use edict_engine::exec::{self, Executor, OpStatus, Stop, Summary};
use edict_engine::fs::{FakeFs, FileId, Fs, Identity, RealFs};
use edict_engine::journal::{EndStatus, Journal, RunKind};
use edict_engine::plan::{Action, Candidate, Op, Plan, build};
use edict_engine::recover::{self, Obstacle, Recovery, UndoError};
use edict_engine::store::Store;

fn go(ex: &mut Executor<'_>) -> Stop {
    ex.run(&AtomicBool::new(false), &mut |_, _| {})
}

/// Undoes a run as the app and the command line do: what fails is skipped.
fn undo_what_works(fs: &dyn Fs, store: &Store, run_id: &str) -> (Summary, Vec<String>) {
    let ops = store.undo_ops(run_id).unwrap();
    undo_with(fs, store, run_id, ops)
}

fn undo_with(fs: &dyn Fs, store: &Store, run_id: &str, ops: Vec<Op>) -> (Summary, Vec<String>) {
    let header = exec::header(store, RunKind::Undo, Some(run_id.to_owned()), None, &ops);
    let mut ex = Executor::begin(fs, store, header, ops).unwrap();
    let mut errors = Vec::new();
    while let Stop::Failed { error, .. } = go(&mut ex) {
        errors.push(error.to_string());
        ex.skip(&error.to_string());
    }
    (ex.finish().unwrap(), errors)
}

/// A run that dies after `crash` of its ops.
fn crashed(fs: &FakeFs, store: &Store, plan: &Plan, crash: usize) -> Journal {
    let header = exec::header(store, RunKind::Run, None, None, &plan.ops);
    let run_id = header.run_id.clone();
    let mut ex = Executor::begin(fs, store, header, plan.ops.clone()).unwrap();
    if crash < plan.ops.len() {
        fs.fail_after(crash);
        assert!(matches!(go(&mut ex), Stop::Failed { index, .. } if index == crash));
    } else {
        assert!(matches!(go(&mut ex), Stop::Finished));
    }
    drop(ex);
    common::journal(store, &run_id)
}

fn status_after(total: usize, done: usize) -> Vec<OpStatus> {
    (0..total).map(|i| if i < done { OpStatus::Done } else { OpStatus::Pending }).collect()
}

fn recover_with(fs: &dyn Fs, journal: &Journal, found: Recovery, resume: bool) -> Summary {
    let mut ex = Executor::resume(fs, journal, found).unwrap();
    if resume {
        assert!(matches!(go(&mut ex), Stop::Finished));
    } else {
        let issues = ex.rollback();
        assert!(issues.is_empty(), "{issues:?}");
    }
    ex.finish().unwrap()
}

/// Where a plan's files are before and after, by inode.
fn places(fs: &FakeFs) -> Vec<(u64, PathBuf)> {
    let mut v: Vec<_> = fs.snapshot().into_iter().map(|(p, ino)| (ino, p)).collect();
    v.sort();
    v
}

/// A swap, a cycle, a chain, a new spelling, files leaving for a new folder
/// and a folder renamed together with what is in it.
fn everything() -> (FakeFs, Vec<Candidate>) {
    let fs = FakeFs::new(true);
    let pairs = [
        ("swap/a", "swap/b"),
        ("swap/b", "swap/a"),
        ("cycle/1", "cycle/2"),
        ("cycle/2", "cycle/3"),
        ("cycle/3", "cycle/1"),
        ("chain/1", "chain/2"),
        ("chain/2", "chain/3"),
        ("chain/3", "chain/4"),
        ("case/photo.jpg", "case/Photo.JPG"),
        ("out/x", "out/new/x"),
        ("out/y", "out/new/y"),
        ("old/x", "old/x2"),
        ("old/y", "old/sub/y"),
    ];
    let mut rows = Vec::new();
    for (i, (from, to)) in pairs.into_iter().enumerate() {
        fs.add_file_mtime(format!("/m/r/{from}"), 7, 1000 + i as i64);
        rows.push(common::file(format!("/m/r/{from}"), format!("/m/r/{to}")));
    }
    fs.add_file_mtime("/m/r/old/untouched", 7, 1);
    rows.push(common::cand("/m/r/old", "/m/r/new", ItemKind::Dir));
    (fs, rows)
}

/// What happens to the drive between the crash and the recovery.
#[derive(Debug, Clone, Copy)]
enum Drive {
    Stays,
    /// It gets another device number.
    Remounted,
    /// Its files get other inode numbers too.
    Renumbered,
}

#[test]
fn progress_is_found_at_every_crash_point_whatever_the_drive_does() {
    for drive in [Drive::Stays, Drive::Remounted, Drive::Renumbered] {
        for resume in [true, false] {
            let steps = build(&everything().0, &everything().1).ops.len();
            for crash in 0..=steps {
                let (fs, rows) = everything();
                let plan = common::plan(&fs, &rows);
                assert!(plan.is_clean(), "{:?}", plan.rows);
                let (_t, store) = common::store();
                let paths = || fs.snapshot().into_iter().map(|(p, _)| (fs.stat(&p).unwrap().mtime_ns, p));
                let before: Vec<_> = paths().collect();
                let journal = crashed(&fs, &store, &plan, crash);
                match drive {
                    Drive::Stays => {}
                    Drive::Remounted => fs.mount("/m", 40),
                    Drive::Renumbered => {
                        fs.mount("/m", 40);
                        fs.renumber();
                    }
                }
                // A drive that isn't there: nothing is touched.
                fs.rename_noreplace(Path::new("/m/r"), Path::new("/m/away")).unwrap();
                fs.add_dir("/m/r");
                let found = recover::analyse(&fs, &journal).unwrap();
                assert!(
                    matches!(&found.obstacle, Some(Obstacle::NotFound { all: true, folder, .. }) if folder == Path::new("/m/r")),
                    "{found:?}"
                );
                assert!(Executor::resume(&fs, &journal, found).is_err());
                assert!(common::journal(&store, &journal.header.run_id).end.is_none());
                fs.remove_dir(Path::new("/m/r")).unwrap();
                fs.rename_noreplace(Path::new("/m/away"), Path::new("/m/r")).unwrap();

                let found = recover::analyse(&fs, &journal).unwrap();
                assert_eq!(found.obstacle, None, "{drive:?} {crash}");
                assert_eq!(found.status, status_after(steps, crash), "{drive:?} {crash}");
                assert!(found.missing.is_empty() && found.moved_back.is_empty());
                let end = recover_with(&fs, &journal, found, resume);
                if resume {
                    assert_eq!(end.status, EndStatus::Complete);
                    for row in &plan.rows {
                        assert!(fs.snapshot().iter().any(|(p, _)| Some(p) == row.final_path.as_ref()));
                    }
                    common::undo(&fs, &store, &end.run_id);
                }
                assert_eq!(paths().collect::<Vec<_>>(), before, "{drive:?} {crash}");
            }
        }
    }
}

/// Whichever file is put back by hand after the crash, the others are judged
/// as if nothing had happened.
#[test]
fn a_file_moved_back_does_not_change_the_others() {
    let steps = build(&everything().0, &everything().1).ops.len();
    let mut moved = 0;
    for crash in 1..=steps {
        for row in 0..everything().1.len() - 1 {
            for resume in [true, false] {
                let (fs, rows) = everything();
                let before = fs.snapshot();
                let inode = before.iter().find(|(p, _)| *p == rows[row].source).unwrap().1;
                let plan = common::plan(&fs, &rows);
                let (_t, store) = common::store();
                let journal = crashed(&fs, &store, &plan, crash);
                let now = places(&fs).into_iter().find(|(i, _)| *i == inode).unwrap().1;
                // The old name, in the folder as it is called now.
                let mut home = rows[row].source.clone();
                if fs.stat(Path::new("/m/r/new")).is_ok()
                    && let Ok(rest) = home.strip_prefix("/m/r/old")
                {
                    home = Path::new("/m/r/new").join(rest);
                }
                if now == home || fs.stat(&home).is_ok() {
                    continue;
                }
                fs.rename_noreplace(&now, &home).unwrap();
                moved += 1;
                let found = recover::analyse(&fs, &journal).unwrap();
                assert_eq!(found.obstacle, None, "{crash} {home:?}");
                for (i, s) in found.status.iter().enumerate() {
                    let own = journal.ops[i].identity().is_some_and(|id| id.id.unwrap().ino == inode);
                    assert!(own || (*s == OpStatus::Done) == (i < crash), "{crash} {home:?} op {i} is {s:?}");
                }
                let end = recover_with(&fs, &journal, found, resume);
                if resume {
                    assert!(fs.snapshot().iter().all(|(p, _)| !p.to_string_lossy().contains(".~rn-")));
                    common::undo(&fs, &store, &end.run_id);
                }
                assert_eq!(fs.snapshot(), before, "{crash} {home:?} {resume}");
            }
        }
    }
    assert!(moved > 50, "{moved}");
}

/// Two names of one file: at every cut both names of the inode are taken, and
/// only together they tell how far the run came.
#[test]
fn a_chain_of_hard_links_is_told_apart() {
    for crash in 0..=2 {
        let fs = FakeFs::new(false);
        fs.add_file("/r/a", 1);
        fs.hard_link("/r/a", "/r/b");
        let plan = common::plan(&fs, &[common::file("/r/a", "/r/b"), common::file("/r/b", "/r/c")]);
        assert_eq!(plan.ops.len(), 2);
        let (_t, store) = common::store();
        let journal = crashed(&fs, &store, &plan, crash);
        let found = recover::analyse(&fs, &journal).unwrap();
        assert_eq!((found.status, found.obstacle), (status_after(2, crash), None));
    }
}

/// With new inode numbers, two files of the same size and time can't be told
/// apart. Before and after their swap everything looks the same.
#[test]
fn a_swap_of_files_that_look_the_same_is_never_guessed() {
    for crash in 0..=3 {
        let fs = FakeFs::new(false);
        fs.add_file_mtime("/r/a", 5, 100);
        fs.add_file_mtime("/r/b", 5, 100);
        let plan = common::plan(&fs, &[common::file("/r/a", "/r/b"), common::file("/r/b", "/r/a")]);
        let (_t, store) = common::store();
        let journal = crashed(&fs, &store, &plan, crash);
        fs.renumber();
        let there = fs.snapshot();
        let found = recover::analyse(&fs, &journal).unwrap();
        if crash == 0 || crash == 3 {
            assert_eq!(found.obstacle, Some(Obstacle::Alike { files: 2 }));
            assert!(Executor::resume(&fs, &journal, found.clone()).is_err());
            // Giving up on them leaves both as they are.
            recover_with(&fs, &journal, found.leave_out(), true);
            assert_eq!(fs.snapshot(), there);
        } else {
            assert_eq!((found.status, found.obstacle), (status_after(3, crash), None));
        }
    }
}

/// The time of a folder changes with the files in it, so on a drive that
/// renumbers its files a folder is known by its name alone.
#[test]
fn a_folder_that_was_changed_is_renamed_back_on_a_renumbered_drive() {
    let fs = FakeFs::new(false);
    fs.add_file("/r/old/a", 1);
    let (_t, store) = common::store();
    let folder = common::cand("/r/old", "/r/new", ItemKind::Dir);
    let mut ops = common::plan(&fs, &[folder]).ops;
    // The folder had another time when it was renamed.
    if let Op::Rename { id, .. } = &mut ops[0] {
        id.mtime_ns = Some(1);
    }
    let header = exec::header(&store, RunKind::Run, None, None, &ops);
    let run = header.run_id.clone();
    let mut ex = Executor::begin(&fs, &store, header, ops).unwrap();
    assert!(matches!(go(&mut ex), Stop::Finished));
    ex.finish().unwrap();
    fs.renumber();
    let (_, errors) = undo_what_works(&fs, &store, &run);
    assert!(errors.is_empty(), "{errors:?}");
    assert!(fs.stat(Path::new("/r/old/a")).is_ok());
}

/// Six files, of which three were renamed when the run died.
fn half_done(store: &Store) -> (FakeFs, Journal) {
    let fs = FakeFs::new(false);
    let rows: Vec<Candidate> = (0..6)
        .map(|i| {
            fs.add_file_mtime(format!("/r/a{i}"), 1, i);
            common::file(format!("/r/a{i}"), format!("/r/b{i}"))
        })
        .collect();
    let plan = common::plan(&fs, &rows);
    let journal = crashed(&fs, store, &plan, 3);
    (fs, journal)
}

#[test]
fn files_around_a_missing_one_tell_whether_it_was_renamed() {
    for (gone, op) in [("/r/b0", 0), ("/r/b1", 1), ("/r/a4", 4), ("/r/a5", 5)] {
        let (_t, store) = common::store();
        let (fs, journal) = half_done(&store);
        fs.remove_file(Path::new(gone)).unwrap();
        let found = recover::analyse(&fs, &journal).unwrap();
        assert_eq!((&found.status, &found.obstacle), (&status_after(6, 3), &None), "{gone}");
        assert_eq!(found.missing, [[op]]);
    }
}

#[test]
fn a_missing_file_that_leaves_its_op_open_stops_the_recovery() {
    for (gone, op) in [("/r/b2", 2), ("/r/a3", 3)] {
        let (_t, store) = common::store();
        let (fs, journal) = half_done(&store);
        fs.remove_file(Path::new(gone)).unwrap();
        let there = fs.snapshot();
        let found = recover::analyse(&fs, &journal).unwrap();
        assert_eq!(found.undecided, [op]);
        assert!(matches!(&found.obstacle, Some(Obstacle::NotFound { files: 1, all: false, .. })), "{found:?}");
        assert!(Executor::resume(&fs, &journal, found.clone()).is_err());
        assert_eq!(fs.snapshot(), there);
        // Without it, the others are finished, and undone later.
        let end = recover_with(&fs, &journal, found.leave_out(), true);
        assert_eq!((end.status, end.done, end.skipped), (EndStatus::Partial, 5, 1));
        assert!((0..6).all(|i| i == op || fs.stat(&PathBuf::from(format!("/r/b{i}"))).is_ok()));
        assert_eq!(common::undo(&fs, &store, &end.run_id).done, 5);
    }
}

/// A crash after an op of a swap was given up and before the swap was taken
/// back: finishing the run must not leave a temporary name.
#[test]
fn a_group_that_was_being_skipped_is_settled_first() {
    for reverted in 0..=2 {
        let fs = FakeFs::new(false);
        fs.add_file("/r/a", 1);
        fs.add_file("/r/b", 2);
        fs.add_file("/r/c", 3);
        let before = fs.snapshot();
        let rows =
            [("a", "b"), ("b", "a"), ("c", "d")].map(|(f, t)| common::file(format!("/r/{f}"), format!("/r/{t}")));
        let plan = common::plan(&fs, &rows);
        let (_t, store) = common::store();
        let journal = crashed(&fs, &store, &plan, 2);
        for op in journal.ops[..2].iter().rev().take(reverted) {
            exec::apply(&fs, &op.undo(None, "").unwrap()).unwrap();
        }
        let skip = "{\"t\":\"skip\",\"i\":2,\"error\":\"x\"}\n";
        let text = std::fs::read_to_string(&journal.path).unwrap() + skip;
        std::fs::write(&journal.path, text).unwrap();

        let journal = common::journal(&store, &journal.header.run_id);
        let found = recover::analyse(&fs, &journal).unwrap();
        let end = recover_with(&fs, &journal, found, true);
        assert_eq!(end.done, 1);
        assert!(fs.stat(Path::new("/r/d")).is_ok());
        common::undo(&fs, &store, &end.run_id);
        assert_eq!(fs.snapshot(), before);
    }
}

/// The ops that never ran start where the ones that were taken back had led.
#[test]
fn a_rollback_that_is_cut_off_again_is_finished() {
    for (crash, reverted) in [(1, 1), (2, 1), (2, 2), (3, 1), (3, 2), (3, 3)] {
        let fs = FakeFs::new(false);
        fs.add_file("/r/a", 1);
        fs.add_file("/r/b", 2);
        let before = fs.snapshot();
        let plan = common::plan(&fs, &[common::file("/r/a", "/r/b"), common::file("/r/b", "/r/a")]);
        let (_t, store) = common::store();
        let journal = crashed(&fs, &store, &plan, crash);
        let mut text = std::fs::read_to_string(&journal.path).unwrap() + "{\"t\":\"rollback\"}\n";
        for i in (0..crash).rev().take(reverted) {
            exec::apply(&fs, &journal.ops[i].undo(None, "").unwrap()).unwrap();
            text += &format!("{{\"t\":\"revert\",\"i\":{i}}}\n");
        }
        std::fs::write(&journal.path, text).unwrap();

        let journal = common::journal(&store, &journal.header.run_id);
        let found = recover::analyse(&fs, &journal).unwrap();
        assert_eq!((found.done(), &found.obstacle), (crash - reverted, &None), "{crash} {reverted}");
        assert_eq!(recover_with(&fs, &journal, found, false).status, EndStatus::RolledBack);
        assert_eq!(fs.snapshot(), before);
    }
}

/// An undo that could not give a folder its name back finds nothing under it.
#[test]
fn files_in_a_folder_that_was_skipped_are_not_missing() {
    let fs = FakeFs::new(false);
    fs.add_file("/r/old/a", 1);
    fs.add_file("/r/old/b", 1);
    let rows = [
        common::file("/r/old/a", "/r/old/a2"),
        common::file("/r/old/b", "/r/old/b2"),
        common::cand("/r/old", "/r/new", ItemKind::Dir),
    ];
    let (_t, store) = common::store();
    let run = common::execute(&fs, &store, &common::plan(&fs, &rows)).run_id;
    let ops = store.undo_ops(&run).unwrap();
    let header = exec::header(&store, RunKind::Undo, Some(run), None, &ops);
    let undo = header.run_id.clone();
    let mut ex = Executor::begin(&fs, &store, header, ops).unwrap();
    fs.fail_after(0);
    assert!(matches!(go(&mut ex), Stop::Failed { index: 0, .. }));
    ex.skip("locked");
    drop(ex);
    let found = recover::analyse(&fs, &common::journal(&store, &undo)).unwrap();
    assert_eq!((found.obstacle, found.missing.len()), (None, 0));
    assert_eq!(found.status, [OpStatus::Skipped, OpStatus::Pending, OpStatus::Pending]);
}

/// The undo of a move to another drive waits for the folder to have its name.
#[test]
fn a_move_out_of_a_folder_that_is_renamed_next_is_undone_after_a_crash() {
    for crash in 0..=2 {
        let fs = FakeFs::new(false);
        fs.add_file("/stick/a", 1);
        fs.add_file("/r/old/b", 2);
        fs.mount("/stick", 7);
        let rows = [common::file("/stick/a", "/r/old/a"), common::cand("/r/old", "/r/new", ItemKind::Dir)];
        let (_t, store) = common::store();
        let run = common::execute(&fs, &store, &common::plan(&fs, &rows)).run_id;
        let ops = store.undo_ops(&run).unwrap();
        let header = exec::header(&store, RunKind::Undo, Some(run), None, &ops);
        let undo = header.run_id.clone();
        let mut ex = Executor::begin(&fs, &store, header, ops).unwrap();
        fs.fail_after(crash);
        go(&mut ex);
        drop(ex);
        let journal = common::journal(&store, &undo);
        let found = recover::analyse(&fs, &journal).unwrap();
        assert_eq!((found.done(), &found.obstacle), (crash.min(1), &None), "{crash}");
        recover_with(&fs, &journal, found, true);
        assert!(fs.stat(Path::new("/stick/a")).is_ok() && fs.stat(Path::new("/r/old/b")).is_ok());
    }
}

#[test]
fn an_interrupted_undo_of_a_remounted_drive_is_recovered() {
    let steps = build(&everything().0, &everything().1).ops.len();
    for crash in 0..steps {
        for resume in [true, false] {
            let (fs, rows) = everything();
            // A folder that is made again is another one.
            let paths = || fs.snapshot().into_iter().map(|(p, _)| (fs.stat(&p).unwrap().mtime_ns, p));
            let before: Vec<_> = paths().collect();
            let (_t, store) = common::store();
            let run = common::execute(&fs, &store, &common::plan(&fs, &rows));
            let renamed: Vec<_> = paths().collect();
            fs.mount("/m", 40);
            let ops = store.undo_ops(&run.run_id).unwrap();
            let header = exec::header(&store, RunKind::Undo, Some(run.run_id), None, &ops);
            let undo_id = header.run_id.clone();
            let mut ex = Executor::begin(&fs, &store, header, ops).unwrap();
            fs.fail_after(crash);
            assert!(matches!(go(&mut ex), Stop::Failed { index, .. } if index == crash));
            drop(ex);
            fs.mount("/m", 41);
            let journal = common::journal(&store, &undo_id);
            let found = recover::analyse(&fs, &journal).unwrap();
            assert_eq!((&found.status, &found.obstacle), (&status_after(steps, crash), &None));
            recover_with(&fs, &journal, found, resume);
            assert_eq!(paths().collect::<Vec<_>>(), if resume { before } else { renamed });
        }
    }
}

#[test]
fn undoing_twice_covers_what_the_first_undo_could_not() {
    let fs = FakeFs::new(false);
    let rows: Vec<Candidate> = (0..4)
        .map(|i| {
            fs.add_file(format!("/r/a{i}"), 1);
            common::file(format!("/r/a{i}"), format!("/r/new/b{i}"))
        })
        .collect();
    let before = fs.snapshot();
    let (_t, store) = common::store();
    let run = common::execute(&fs, &store, &common::plan(&fs, &rows)).run_id;
    let in_the_way = Path::new("/r/a1");
    fs.add_file(in_the_way, 9);
    let (first, _) = undo_what_works(&fs, &store, &run);
    assert_eq!((first.done, first.skipped), (3, 2), "one file, and the folder it is in");
    let undone = store.undone().unwrap();
    assert!(undone.fully.is_empty());
    assert_eq!(undone.partly.get(&run), Some(&2));
    assert_eq!(store.last_undoable().unwrap(), Some(run.clone()));

    // A redo of the first undo, and all over again.
    let (redo, errors) = undo_what_works(&fs, &store, &first.run_id);
    assert!(errors.is_empty() && redo.done == 3);
    let undone = store.undone().unwrap();
    assert!(!undone.fully.contains(&run) && !undone.partly.contains_key(&run), "all of it stands again: {undone:?}");
    assert!(undone.fully.contains(&first.run_id));
    assert_eq!(undo_what_works(&fs, &store, &run).0.done, 3);

    fs.remove_file(in_the_way).unwrap();
    assert_eq!(store.undo_ops(&run).unwrap().len(), 2);
    let (last, errors) = undo_what_works(&fs, &store, &run);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(last.status, EndStatus::Complete);
    assert_eq!(fs.snapshot(), before);
    assert!(store.undone().unwrap().fully.contains(&run));
    assert!(matches!(store.undo_ops(&run), Err(UndoError::AlreadyUndone(_))));
    // Redoing the last undo brings back only what that one took back.
    assert_eq!(undo_what_works(&fs, &store, &last.run_id).0.done, 2);
    assert_eq!(store.undone().unwrap().partly.get(&run), Some(&2));
}

/// A redo that skipped files: the run is in effect again only in part.
#[test]
fn a_partial_redo_counts_file_by_file() {
    let fs = FakeFs::new(false);
    let rows: Vec<Candidate> = (0..3)
        .map(|i| {
            fs.add_file(format!("/r/a{i}"), 1);
            common::file(format!("/r/a{i}"), format!("/r/b{i}"))
        })
        .collect();
    let before = fs.snapshot();
    let (_t, store) = common::store();
    let run = common::execute(&fs, &store, &common::plan(&fs, &rows)).run_id;
    let undo = common::undo(&fs, &store, &run).run_id;
    fs.add_file("/r/b1", 9);
    assert_eq!(undo_what_works(&fs, &store, &undo).0.done, 2);
    fs.remove_file(Path::new("/r/b1")).unwrap();
    assert_eq!(store.undone().unwrap().partly.get(&run), Some(&2));
    assert_eq!(store.last_undoable().unwrap(), Some(run.clone()));
    assert_eq!(common::undo(&fs, &store, &run).done, 2);
    assert_eq!(fs.snapshot(), before);
    assert_eq!(store.last_undoable().unwrap(), None);
}

#[test]
fn a_folder_that_got_other_files_does_not_keep_a_run_from_being_undone() {
    let fs = FakeFs::new(false);
    fs.add_file("/r/a", 1);
    let (_t, store) = common::store();
    let run = common::execute(&fs, &store, &common::plan(&fs, &[common::file("/r/a", "/r/new/a")])).run_id;
    fs.add_file("/r/new/other", 1);
    undo_what_works(&fs, &store, &run);
    assert!(fs.stat(Path::new("/r/a")).is_ok());
    assert!(store.undone().unwrap().fully.contains(&run));
    assert_eq!(store.last_undoable().unwrap(), None);
}

fn move_to(from: &str, to: &str) -> Candidate {
    Candidate { action: Action::MoveTo, ..common::file(from, to) }
}

/// A move to another drive and back makes a new file under the old name; the
/// rename before it is undone all the same.
#[test]
fn a_rename_is_undone_after_a_later_move_was() {
    let fs = FakeFs::new(false);
    fs.add_file_mtime("/r/a", 3, 111);
    fs.add_dir("/mnt");
    fs.mount("/mnt", 7);
    let (_t, store) = common::store();
    let rename = common::execute(&fs, &store, &common::plan(&fs, &[common::file("/r/a", "/r/b")])).run_id;
    let plan = common::plan(&fs, &[move_to("/r/b", "/mnt/b")]);
    let moved = common::execute(&fs, &store, &plan).run_id;
    for _ in 0..2 {
        let back = common::undo(&fs, &store, &moved).run_id;
        common::undo(&fs, &store, &back);
    }
    common::undo(&fs, &store, &moved);

    // A move that failed and was rolled back makes a new file too.
    let mut failing = common::plan(&fs, &[move_to("/r/b", "/mnt/b")]).ops;
    failing.push(Op::Rmdir { path: "/r/none".into() });
    let header = exec::header(&store, RunKind::Run, None, None, &failing);
    let mut ex = Executor::begin(&fs, &store, header, failing).unwrap();
    assert!(matches!(go(&mut ex), Stop::Failed { index: 1, .. }));
    assert!(ex.rollback().is_empty());
    ex.finish().unwrap();

    common::undo(&fs, &store, &rename);
    assert!(fs.stat(Path::new("/r/a")).is_ok() && fs.stat(Path::new("/r/b")).is_err());
}

/// The drive got another number between the rename and the move.
#[test]
fn a_rename_is_undone_after_a_later_move_from_a_remounted_drive_was() {
    let fs = FakeFs::new(false);
    fs.add_file_mtime("/r/a", 3, 111);
    fs.add_dir("/mnt");
    fs.mount("/mnt", 7);
    let (_t, store) = common::store();
    let rename = common::execute(&fs, &store, &common::plan(&fs, &[common::file("/r/a", "/r/b")])).run_id;
    fs.mount("/r", 40);
    let plan = common::plan(&fs, &[move_to("/r/b", "/mnt/b")]);
    let moved = common::execute(&fs, &store, &plan).run_id;
    common::undo(&fs, &store, &moved);
    common::undo(&fs, &store, &rename);
    assert!(fs.stat(Path::new("/r/a")).is_ok());
}

/// A copy that was edited, moved to another drive and brought back holds the
/// only version of the edit.
#[test]
fn an_edited_copy_survives_the_undo_of_the_copy_after_a_later_move_was_undone() {
    for edited in [false, true] {
        let fs = FakeFs::new(false);
        fs.add_file_mtime("/r/a", 3, 111);
        fs.add_dir("/mnt");
        fs.mount("/mnt", 7);
        let (_t, store) = common::store();
        let copy = Candidate { action: Action::Copy, ..common::file("/r/a", "/r/copy") };
        let copied = common::execute(&fs, &store, &common::plan(&fs, &[copy])).run_id;
        if edited {
            fs.edit_file("/r/copy", 4, 222);
        }
        let plan = common::plan(&fs, &[move_to("/r/copy", "/mnt/copy")]);
        let moved = common::execute(&fs, &store, &plan).run_id;
        common::undo(&fs, &store, &moved);
        let (_, errors) = undo_what_works(&fs, &store, &copied);
        assert_eq!(errors.len(), usize::from(edited), "{errors:?}");
        assert_eq!(fs.stat(Path::new("/r/copy")).is_ok(), edited);
    }
}

/// Undoing a copy deletes it and redoing makes a new one; a rename of the
/// copy in between is redone on that one.
#[test]
fn a_rename_of_a_copy_is_redone_after_the_copy_was() {
    let fs = FakeFs::new(false);
    fs.add_file_mtime("/r/a", 3, 111);
    let (_t, store) = common::store();
    let copy = Candidate { action: Action::Copy, ..common::file("/r/a", "/r/copy") };
    let copied = common::execute(&fs, &store, &common::plan(&fs, &[copy])).run_id;
    let renamed = common::execute(&fs, &store, &common::plan(&fs, &[common::file("/r/copy", "/r/c")])).run_id;
    let name_back = common::undo(&fs, &store, &renamed).run_id;
    let deleted = common::undo(&fs, &store, &copied).run_id;
    common::undo(&fs, &store, &deleted);
    common::undo(&fs, &store, &name_back);
    assert!(fs.stat(Path::new("/r/c")).is_ok());
}

/// Whether a swapped file is replaced or not, the undo gives both their names
/// back, and a file that is not the run's own is only renamed on request.
#[test]
fn replaced_files_go_back_on_request() {
    let fs = FakeFs::new(false);
    fs.add_file_mtime("/r/a", 1, 1);
    fs.add_file_mtime("/r/b", 2, 2);
    let (_t, store) = common::store();
    let rows = [common::file("/r/a", "/r/b"), common::file("/r/b", "/r/a")];
    let run = common::execute(&fs, &store, &common::plan(&fs, &rows)).run_id;
    fs.remove_file(Path::new("/r/b")).unwrap();
    fs.add_file_mtime("/r/b", 10, 10);
    let (end, errors) = undo_what_works(&fs, &store, &run);
    assert_eq!(end.done, 0, "one of a pair can't go back alone");
    assert_eq!(errors, ["the file was replaced since the rename"]);
    let mut ops = store.undo_ops(&run).unwrap();
    recover::accept_replaced(&fs, &mut ops).unwrap();
    let (end, errors) = undo_with(&fs, &store, &run, ops);
    assert!(errors.is_empty() && end.status == EndStatus::Complete, "{errors:?}");
    let len = |p: &str| fs.stat(Path::new(p)).unwrap().len;
    assert_eq!((len("/r/a"), len("/r/b")), (10, 2));
}

/// A journal is searched by path when several runs are followed: a run id is
/// always newer than the ones before, whatever the clock says.
#[test]
fn an_undo_comes_after_its_run_when_the_clock_was_set_back() {
    let fs = FakeFs::new(false);
    fs.add_file("/r/a", 1);
    let (_t, store) = common::store();
    let plan = common::plan(&fs, &[common::file("/r/a", "/r/b")]);
    let mut header = exec::header(&store, RunKind::Run, None, None, &plan.ops);
    header.run_id = "20991231T235959-000000007".into();
    let mut ex = Executor::begin(&fs, &store, header, plan.ops).unwrap();
    go(&mut ex);
    let run = ex.finish().unwrap().run_id;
    let undo = common::undo(&fs, &store, &run).run_id;
    assert_eq!(undo, "20991231T235959-000000008");
    assert!(store.undone().unwrap().fully.contains(&run));
}

/// The real filesystem, whose drives have other numbers from some moment on.
/// Counts the syncs of folders.
#[derive(Default)]
struct Remountable {
    added: AtomicU64,
    synced: AtomicUsize,
}

impl Fs for Remountable {
    fn stat(&self, p: &Path) -> io::Result<Identity> {
        let mut found = RealFs.stat(p)?;
        found.id = found.id.map(|id| FileId { dev: id.dev + self.added.load(Ordering::SeqCst), ..id });
        Ok(found)
    }
    fn read_dir(&self, p: &Path) -> io::Result<Vec<OsString>> {
        RealFs.read_dir(p)
    }
    fn rename_noreplace(&self, a: &Path, b: &Path) -> io::Result<()> {
        RealFs.rename_noreplace(a, b)
    }
    fn create_dir(&self, p: &Path) -> io::Result<()> {
        RealFs.create_dir(p)
    }
    fn remove_dir(&self, p: &Path) -> io::Result<()> {
        RealFs.remove_dir(p)
    }
    fn copy_file(&self, a: &Path, b: &Path, cancel: &AtomicBool) -> io::Result<()> {
        RealFs.copy_file(a, b, cancel)
    }
    fn remove_file(&self, p: &Path) -> io::Result<()> {
        RealFs.remove_file(p)
    }
    fn sync_dir(&self, p: &Path) -> io::Result<()> {
        assert!(p.is_dir(), "{p:?}");
        self.synced.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

/// The undo of copies to a stick deletes them. One that is not there because
/// the stick isn't has not been deleted.
#[test]
fn a_copy_on_a_drive_that_is_not_connected_is_not_taken_for_deleted() {
    for (folder, crash) in [("/stick", 0), ("/stick", 1), ("/stick/new", 1), ("/stick/new", 3), ("/stick/new", 4)] {
        let fs = FakeFs::new(false);
        fs.add_dir("/stick");
        fs.mount("/stick", 7);
        let rows: Vec<Candidate> = (0..3)
            .map(|i| {
                fs.add_file_mtime(format!("/r/{i}"), 1, i);
                let copy = common::file(format!("/r/{i}"), format!("{folder}/{i}"));
                Candidate { action: Action::Copy, ..copy }
            })
            .collect();
        let (_t, store) = common::store();
        let run = common::execute(&fs, &store, &common::plan(&fs, &rows)).run_id;
        let ops = store.undo_ops(&run).unwrap();
        if crash > ops.len() {
            continue;
        }
        let header = exec::header(&store, RunKind::Undo, Some(run), None, &ops);
        let undo = header.run_id.clone();
        let mut ex = Executor::begin(&fs, &store, header, ops.clone()).unwrap();
        if crash < ops.len() {
            fs.fail_after(crash);
        }
        go(&mut ex);
        drop(ex);
        let journal = common::journal(&store, &undo);

        // Without the drive there is an empty folder.
        fs.mount("/elsewhere", 7);
        fs.rename_noreplace(Path::new("/stick"), Path::new("/elsewhere")).unwrap();
        fs.add_dir("/stick");
        fs.mount("/stick", 1);
        let found = recover::analyse(&fs, &journal).unwrap();
        assert!(
            matches!(&found.obstacle, Some(Obstacle::NotFound { folder: f, .. }) if f == Path::new(folder)),
            "{folder} {crash} {found:?}"
        );

        fs.remove_dir(Path::new("/stick")).unwrap();
        fs.mount("/stick", 7);
        fs.rename_noreplace(Path::new("/elsewhere"), Path::new("/stick")).unwrap();
        fs.mount("/stick", 8);
        let found = recover::analyse(&fs, &journal).unwrap();
        assert_eq!((&found.status, &found.obstacle), (&status_after(ops.len(), crash), &None), "{folder} {crash}");
        assert_eq!(recover_with(&fs, &journal, found, true).status, EndStatus::Complete);
    }
}

/// Writes `path` again with other content of the same length, and gives it its
/// old time.
fn change_unnoticed(path: &Path, content: &str) {
    let time = std::fs::metadata(path).unwrap().modified().unwrap();
    std::fs::write(path, content).unwrap();
    std::fs::File::options().write(true).open(path).unwrap().set_modified(time).unwrap();
}

/// After the drive got another number, a copy is deleted only when it has the
/// content of its original.
#[test]
fn a_copy_on_a_remounted_drive_is_deleted_only_if_it_is_one() {
    for changed in [false, true] {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a"), d.path().join("b"));
        std::fs::write(&a, "same").unwrap();
        let fs = Remountable::default();
        let (_t, store) = common::store();
        let copy = Candidate { action: Action::Copy, ..common::file(&a, &b) };
        let run = common::execute(&fs, &store, &common::plan(&fs, &[copy])).run_id;
        fs.added.store(5, Ordering::SeqCst);
        if changed {
            change_unnoticed(&b, "else");
        }
        let (_, errors) = undo_what_works(&fs, &store, &run);
        assert_eq!(errors.is_empty(), !changed, "{errors:?}");
        assert_eq!(b.exists(), changed);
        assert!(a.exists());
    }
}

/// A link is no original: deleting the copy it leads to would leave nothing.
#[cfg(unix)]
#[test]
fn a_copy_whose_original_became_a_link_or_a_folder_is_kept() {
    for link in [true, false] {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a"), d.path().join("b"));
        std::fs::write(&a, "only").unwrap();
        let (_t, store) = common::store();
        let copy = Candidate { action: Action::Copy, ..common::file(&a, &b) };
        let run = common::execute(&RealFs, &store, &common::plan(&RealFs, &[copy])).run_id;
        std::fs::remove_file(&a).unwrap();
        if link {
            std::os::unix::fs::symlink(&b, &a).unwrap()
        } else {
            std::fs::create_dir(&a).unwrap()
        }
        let (_, errors) = undo_what_works(&RealFs, &store, &run);
        assert_eq!(errors, ["the original is gone; the copy was kept"]);
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "only");
    }
}

/// A move died before it wrote down that its copy is in place. Another file is
/// there, or a link, that only looks like it.
#[test]
fn a_look_alike_is_not_taken_for_the_copy_of_a_move() {
    for other in ["else", "same"] {
        let d = tempfile::tempdir().unwrap();
        let (a, b, temp) = (d.path().join("a"), d.path().join("b"), d.path().join("temp"));
        std::fs::write(&a, "same").unwrap();
        let ops = vec![Op::Transfer {
            from: a.clone(),
            to: b.clone(),
            temp,
            id: RealFs.stat(&a).unwrap(),
            verify: false,
            group: None,
        }];
        let (_t, store) = common::store();
        let header = exec::header(&store, RunKind::Run, None, None, &ops);
        let path = store.journal_path(&header.run_id);
        drop(Executor::begin(&RealFs, &store, header, ops).unwrap());
        let started = std::fs::read_to_string(&path).unwrap() + "{\"t\":\"started\",\"i\":0}\n";
        std::fs::write(&path, started).unwrap();
        RealFs.copy_file(&a, &b, &AtomicBool::new(false)).unwrap();
        change_unnoticed(&b, other);

        let journal = Journal::read(&path).unwrap();
        let found = recover::analyse(&RealFs, &journal).unwrap();
        let mut ex = Executor::resume(&RealFs, &journal, found).unwrap();
        assert_eq!(matches!(go(&mut ex), Stop::Finished), other == "same");
        assert_eq!(a.exists(), other != "same");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), other);
    }
}

/// The same for a move that died before it deleted the original, whether it is
/// finished or taken back, and for the undo of a finished one.
#[test]
fn a_move_from_a_remounted_drive_never_deletes_the_only_file() {
    for (changed, resume) in [(false, true), (true, true), (false, false), (true, false)] {
        let d = tempfile::tempdir().unwrap();
        let (a, b, temp) = (d.path().join("a"), d.path().join("b"), d.path().join("temp"));
        std::fs::write(&a, "same").unwrap();
        let fs = Remountable::default();
        let id = fs.stat(&a).unwrap();
        let ops =
            vec![Op::Transfer { from: a.clone(), to: b.clone(), temp, id: id.clone(), verify: false, group: None }];
        let (_t, store) = common::store();
        let header = exec::header(&store, RunKind::Run, None, None, &ops);
        let path = store.journal_path(&header.run_id);
        drop(Executor::begin(&fs, &store, header, ops).unwrap());
        fs.copy_file(&a, &b, &AtomicBool::new(false)).unwrap();
        let made = serde_json::json!({"t": "applied", "i": 0, "created": fs.stat(&b).unwrap(), "source": id});
        let text = format!("{}{{\"t\":\"started\",\"i\":0}}\n{made}\n", std::fs::read_to_string(&path).unwrap());
        std::fs::write(&path, text).unwrap();
        fs.added.store(5, Ordering::SeqCst);
        if changed {
            change_unnoticed(&b, "else");
        }

        let journal = Journal::read(&path).unwrap();
        let found = recover::analyse(&fs, &journal).unwrap();
        let mut ex = Executor::resume(&fs, &journal, found).unwrap();
        if resume {
            let _ = go(&mut ex);
        } else {
            ex.rollback();
        }
        assert_eq!(std::fs::read_to_string(&a).ok().as_deref(), (changed || !resume).then_some("same"));
        assert_eq!(
            std::fs::read_to_string(&b).ok().as_deref(),
            if changed { Some("else") } else { resume.then_some("same") }
        );
        if resume && !changed {
            let run = ex.finish().unwrap().run_id;
            fs.added.store(6, Ordering::SeqCst);
            assert_eq!(undo_what_works(&fs, &store, &run).1, [""; 0]);
            assert_eq!(std::fs::read_to_string(&a).unwrap(), "same");
            assert!(!b.exists());
        }
    }
}

/// The end marker can reach its disk before the renames reach theirs, so each
/// folder is synced before, once and under the name it has by then.
#[test]
fn renamed_folders_are_synced_before_the_end() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir(d.path().join("old")).unwrap();
    let mut rows = Vec::new();
    for i in 0..20 {
        let from = d.path().join(format!("old/a{i}"));
        std::fs::write(&from, "x").unwrap();
        rows.push(common::file(from, d.path().join(format!("old/b{i}"))));
    }
    rows.push(common::cand(d.path().join("old"), d.path().join("new"), ItemKind::Dir));
    let fs = Remountable::default();
    let (_t, store) = common::store();
    common::execute(&fs, &store, &common::plan(&fs, &rows));
    assert_eq!(fs.synced.load(Ordering::SeqCst), 2);
}
