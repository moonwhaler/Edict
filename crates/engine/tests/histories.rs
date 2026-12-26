//! Random histories: runs, copies, moves between drives, undos and redos, with
//! crashes at any step, drives that come back under other numbers, and people
//! who edit, replace and move files in between.

#![allow(clippy::unwrap_used)]

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use edict_engine::ItemKind;
use edict_engine::exec::{self, Executor, Issue, Stop};
use edict_engine::fs::{FakeFs, Fs, Identity};
use edict_engine::journal::{Journal, RunKind};
use edict_engine::plan::{Action, Candidate, ConflictPolicy, Op, build_with_policy};
use edict_engine::recover::{self, Recovery};
use edict_engine::store::Store;
use proptest::prelude::*;

/// A filesystem on which nothing changes any more after some steps, as after a
/// power cut. The program's own cleaning up fails too.
struct Dying<'a> {
    on: &'a dyn Fs,
    left: AtomicUsize,
}

impl Dying<'_> {
    fn step(&self) -> io::Result<()> {
        if self.is_dead() {
            return Err(io::Error::other("no power"));
        }
        self.left.fetch_sub(1, Ordering::SeqCst);
        Ok(())
    }

    fn is_dead(&self) -> bool {
        self.left.load(Ordering::SeqCst) == 0
    }
}

impl Fs for Dying<'_> {
    fn stat(&self, p: &Path) -> io::Result<Identity> {
        self.on.stat(p)
    }
    fn read_dir(&self, p: &Path) -> io::Result<Vec<OsString>> {
        self.on.read_dir(p)
    }
    fn rename_noreplace(&self, a: &Path, b: &Path) -> io::Result<()> {
        self.step()?;
        self.on.rename_noreplace(a, b)
    }
    fn create_dir(&self, p: &Path) -> io::Result<()> {
        self.step()?;
        self.on.create_dir(p)
    }
    fn remove_dir(&self, p: &Path) -> io::Result<()> {
        self.step()?;
        self.on.remove_dir(p)
    }
    fn copy_file(&self, a: &Path, b: &Path, cancel: &AtomicBool) -> io::Result<()> {
        self.step()?;
        self.on.copy_file(a, b, cancel)
    }
    fn remove_file(&self, p: &Path) -> io::Result<()> {
        self.step()?;
        self.on.remove_file(p)
    }
    /// A step of its own: the power can go between a rename and its journal line.
    fn sync_dir(&self, _: &Path) -> io::Result<()> {
        self.step()
    }
    fn renumbers_files(&self, p: &Path) -> bool {
        self.on.renumbers_files(p)
    }
    fn same_content(&self, a: &Path, b: &Path) -> io::Result<bool> {
        self.on.same_content(a, b)
    }
}

/// When the power goes, and what is done about it.
#[derive(Debug, Clone, Copy)]
struct Crash {
    after: usize,
    /// Progress lines that were not synced are lost with it.
    lines_lost: bool,
    resume: bool,
    /// The recovery is cut off as well, after this many steps.
    again: Option<usize>,
    /// The drives have other numbers at the next start.
    remount: bool,
}

#[derive(Debug, Clone)]
enum Act {
    /// The new name of each file (by its rank among all names), if any.
    /// With a folder too, if it is a rename.
    Run {
        action: Action,
        to: Vec<Option<usize>>,
        folder: bool,
        crash: Option<Crash>,
    },
    /// The run or undo to take back.
    Undo {
        which: prop::sample::Index,
        crash: Option<Crash>,
    },
    Remount,
    /// The files get other inode numbers as well.
    Renumber,
    Person(Deed, prop::sample::Index, usize),
}

#[derive(Debug, Clone, Copy)]
enum Deed {
    Edit,
    Replace,
    Move,
    Delete,
    Add,
}

const NAMES: &[&str] =
    &["r/a", "r/b", "r/c", "r/A", "r/sub/a", "r/sub/b", "m/a", "m/b", "m/new/a", "m/new/c", "r/deep/er/a"];

fn crash() -> impl Strategy<Value = Option<Crash>> {
    let some = (0usize..16, any::<bool>(), any::<bool>(), prop::option::weighted(0.3, 0usize..8), any::<bool>())
        .prop_map(|(after, lines_lost, resume, again, remount)| Crash { after, lines_lost, resume, again, remount });
    prop::option::weighted(0.4, some)
}

fn act(people: bool) -> impl Strategy<Value = Act> {
    let action = prop::sample::select(vec![Action::Rename, Action::MoveTo, Action::Copy]);
    let to = prop::collection::vec(prop::option::weighted(0.7, 0..NAMES.len()), 8);
    let deed = prop::sample::select(vec![Deed::Edit, Deed::Edit, Deed::Replace, Deed::Move, Deed::Delete, Deed::Add]);
    prop_oneof![
        4 => (action, to, any::<bool>(), crash())
            .prop_map(|(action, to, folder, crash)| Act::Run { action, to, folder, crash }),
        3 => (any::<prop::sample::Index>(), crash()).prop_map(|(which, crash)| Act::Undo { which, crash }),
        1 => Just(Act::Remount),
        if people { 1 } else { 0 } => Just(Act::Renumber),
        if people { 3 } else { 0 } => (deed, any::<prop::sample::Index>(), 0..NAMES.len())
            .prop_map(|(deed, which, name)| Act::Person(deed, which, name)),
    ]
}

/// Two drives, `/r` and `/m`. Every file's size is its content.
struct World {
    fs: FakeFs,
    store: Store,
    _data: tempfile::TempDir,
    device: u64,
    /// The next size.
    fresh: u64,
    /// Contents that a person gave up.
    expendable: BTreeSet<u64>,
    /// Runs and undos, by id.
    ended: Vec<String>,
    /// Only what was done last is undone.
    in_order: bool,
    /// A folder is empty after the undo of copies and its drive has another
    /// number: it looks like the place of a drive that is not connected.
    is_open: bool,
}

fn at(name: &str) -> PathBuf {
    Path::new("/").join(name)
}

impl World {
    fn new(insensitive: bool, in_order: bool) -> Self {
        let fs = FakeFs::new(insensitive);
        fs.add_dir("/r");
        fs.add_dir("/m");
        let (data, store) = common::store();
        let mut world = Self {
            fs,
            store,
            _data: data,
            device: 50,
            fresh: 100,
            expendable: BTreeSet::new(),
            ended: Vec::new(),
            in_order,
            is_open: false,
        };
        world.remount();
        for name in ["r/a", "r/b", "r/sub/a", "m/b"] {
            world.add(&at(name));
        }
        world
    }

    fn remount(&mut self) {
        self.device += 2;
        self.fs.mount("/r", self.device);
        self.fs.mount("/m", self.device + 1);
    }

    /// Looks at the disks while `drive` is not connected: there is an empty folder.
    fn without(&self, drive: &str, look: impl FnOnce(&FakeFs)) {
        let (path, away) = (Path::new(drive), Path::new("/away"));
        let device = self.fs.stat(path).unwrap().dev().unwrap();
        self.fs.mount(away, device);
        self.fs.rename_noreplace(path, away).unwrap();
        self.fs.add_dir(path);
        self.fs.mount(path, 1);
        look(&self.fs);
        self.fs.remove_dir(path).unwrap();
        self.fs.mount(path, device);
        self.fs.rename_noreplace(away, path).unwrap();
    }

    fn add(&mut self, path: &Path) {
        self.fresh += 1;
        self.fs.add_file_mtime(path, self.fresh, self.fresh as i64);
    }

    fn files(&self) -> BTreeMap<PathBuf, u64> {
        let all = self.fs.snapshot().into_iter().map(|(p, _)| (self.fs.stat(&p).unwrap(), p));
        all.filter(|(id, _)| id.kind == ItemKind::File).map(|(id, p)| (p, id.len)).collect()
    }

    fn contents(&self) -> BTreeSet<u64> {
        self.files().into_values().collect()
    }

    fn person(&mut self, deed: Deed, which: prop::sample::Index, name: usize) {
        let files: Vec<(PathBuf, u64)> = self.files().into_iter().collect();
        let to = at(NAMES[name]);
        if matches!(deed, Deed::Add) {
            if self.fs.stat(&to).is_err() && self.fs.stat(to.parent().unwrap()).is_ok() {
                self.add(&to);
            }
            return;
        }
        if files.is_empty() {
            return;
        }
        let (path, content) = which.get(&files);
        match deed {
            Deed::Move => {
                let _ = self.fs.rename_noreplace(path, &to);
            }
            Deed::Edit => {
                self.fresh += 1;
                self.fs.edit_file(path, self.fresh, self.fresh as i64);
                self.expendable.insert(*content);
            }
            Deed::Replace => {
                self.fs.remove_file(path).unwrap();
                self.add(path);
                self.expendable.insert(*content);
            }
            Deed::Delete => {
                self.fs.remove_file(path).unwrap();
                self.expendable.insert(*content);
            }
            Deed::Add => {}
        }
    }

    /// Runs `ops` to an end. Gives what could not be done or taken back.
    fn carry_out(&mut self, kind: RunKind, of: Option<String>, ops: Vec<Op>, crash: Option<Crash>) -> Vec<String> {
        let header = exec::header(&self.store, kind, of, None, &ops);
        let id = header.run_id.clone();
        self.ended.push(id.clone());
        let Some(crash) = crash else {
            let mut ex = Executor::begin(&self.fs, &self.store, header, ops).unwrap();
            let problems = skipping(&mut ex);
            ex.finish().unwrap();
            return problems;
        };
        let dying = Dying { on: &self.fs, left: AtomicUsize::new(crash.after) };
        let mut ex = Executor::begin(&dying, &self.store, header, ops).unwrap();
        let mut problems = Vec::new();
        while let Stop::Failed { error, .. } = go(&mut ex) {
            if dying.is_dead() {
                break;
            }
            problems.push(error.to_string());
            problems.extend(texts(ex.skip(&error.to_string())));
        }
        if !dying.is_dead() {
            ex.finish().unwrap();
            return problems;
        }
        drop(ex);
        let journal = self.store.journal_path(&id);
        if crash.lines_lost {
            lose_unsynced(&journal);
        }
        if crash.remount {
            self.remount();
        }
        // A file that a rollback made just before the second cut is not known as
        // the run's own, and stays when the run is undone.
        let makes_files =
            Journal::read(&journal).unwrap().ops.iter().any(|op| op.creates() || matches!(op, Op::Uncopy { .. }));
        if let Some(after) = crash.again.filter(|_| crash.resume || !self.in_order || !makes_files) {
            let journal = Journal::read(&journal).unwrap();
            let Some(found) = self.found(&journal) else { return problems };
            let dying = Dying { on: &self.fs, left: AtomicUsize::new(after) };
            let mut ex = Executor::resume(&dying, &journal, found).unwrap();
            if crash.resume && !journal.rolled_back {
                while let Stop::Failed { error, .. } = go(&mut ex) {
                    if dying.is_dead() {
                        break;
                    }
                    ex.skip(&error.to_string());
                }
            } else {
                ex.rollback();
            }
            if !dying.is_dead() {
                ex.finish().unwrap();
                return problems;
            }
        }
        let journal = Journal::read(&journal).unwrap();
        let Some(found) = self.found(&journal) else { return problems };
        let mut ex = Executor::resume(&self.fs, &journal, found).unwrap();
        if crash.resume && !journal.rolled_back {
            problems.extend(skipping(&mut ex));
        } else {
            problems.extend(texts(ex.rollback()));
        }
        ex.finish().unwrap();
        problems
    }

    /// What the disks say about a run that was cut off, checked where nobody
    /// else changed anything. `None` when it has to stay open.
    fn found(&mut self, journal: &Journal) -> Option<Recovery> {
        let found = recover::analyse(&self.fs, journal).unwrap();
        if self.in_order {
            if found.obstacle.is_some() && journal.ops.iter().any(|op| matches!(op, Op::Uncopy { .. })) {
                self.is_open = true;
                return None;
            }
            assert_eq!(found.obstacle, None, "{:?}", self.files());
            for drive in ["/r", "/m"] {
                self.without(drive, |fs| {
                    let blind = recover::analyse(fs, journal).unwrap();
                    for (i, status) in blind.status.iter().enumerate().filter(|(i, _)| !blind.undecided.contains(i)) {
                        // Nothing tells of a folder but the folder, and of a copy
                        // that was not written down but the copy. A file that
                        // was moved may be left behind too.
                        let open = match journal.ops[i] {
                            Op::Mkdir { .. } | Op::Rmdir { .. } | Op::Transfer { .. } => true,
                            Op::Copy { .. } => !journal.results.contains_key(&i),
                            _ => false,
                        };
                        assert!(*status == found.status[i] || open, "op {i} without {drive}: {blind:?}");
                    }
                });
            }
        }
        Some(found.leave_out())
    }

    fn act(&mut self, act: &Act) -> Vec<String> {
        match act {
            Act::Run { action, to, folder, crash } => {
                let mut rows: Vec<Candidate> = self
                    .files()
                    .into_keys()
                    .zip(to)
                    .filter_map(|(from, to)| Some((from, at(NAMES[(*to)?]))))
                    .map(|(from, to)| Candidate { action: *action, ..common::file(from, to) })
                    .collect();
                if *folder && *action == Action::Rename {
                    let (from, to) =
                        if self.fs.stat(&at("r/sub")).is_ok() { ("r/sub", "r/x") } else { ("r/x", "r/sub") };
                    rows.push(common::cand(at(from), at(to), ItemKind::Dir));
                }
                let (plan, _) = build_with_policy(&self.fs, &rows, ConflictPolicy::Skip);
                if plan.ops.is_empty() || !plan.is_clean() {
                    return Vec::new();
                }
                self.carry_out(RunKind::Run, None, plan.ops, *crash)
            }
            Act::Undo { which, crash } => {
                if self.ended.is_empty() {
                    return Vec::new();
                }
                let id = if self.in_order {
                    self.ended[self.ended.len() - 1].clone()
                } else {
                    which.get(&self.ended).clone()
                };
                let Ok(ops) = self.store.undo_ops(&id) else { return Vec::new() };
                self.carry_out(RunKind::Undo, Some(id), ops, *crash)
            }
            Act::Remount => {
                self.remount();
                Vec::new()
            }
            Act::Renumber => {
                self.remount();
                self.fs.renumber();
                Vec::new()
            }
            Act::Person(deed, which, name) => {
                self.person(*deed, *which, *name);
                Vec::new()
            }
        }
    }
}

fn go(ex: &mut Executor<'_>) -> Stop {
    ex.run(&AtomicBool::new(false), &mut |_, _| {})
}

fn texts(issues: Vec<Issue>) -> Vec<String> {
    issues.into_iter().map(|i| format!("{:?}: {}", i.op, i.error)).collect()
}

fn skipping(ex: &mut Executor<'_>) -> Vec<String> {
    let mut problems = Vec::new();
    while let Stop::Failed { error, .. } = go(ex) {
        problems.push(error.to_string());
        problems.extend(texts(ex.skip(&error.to_string())));
    }
    problems
}

/// Cuts off the lines at the end that are written without a sync.
fn lose_unsynced(journal: &Path) {
    let text = std::fs::read_to_string(journal).unwrap();
    let mut lines: Vec<&str> = text.lines().collect();
    while lines.last().is_some_and(|l| l.contains("\"t\":\"done\"") || l.contains("\"t\":\"revert\"")) {
        lines.pop();
    }
    std::fs::write(journal, lines.join("\n") + "\n").unwrap();
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(common::cases(400)))]

    /// Whatever people do in between, no content goes that they did not give up.
    #[test]
    fn no_content_is_ever_lost(
        insensitive in any::<bool>(),
        acts in prop::collection::vec(act(true), 1..12),
    ) {
        let mut world = World::new(insensitive, false);
        for act in &acts {
            let before = world.contents();
            world.act(act);
            let after = world.contents();
            let lost: Vec<_> = before.difference(&after).filter(|c| !world.expendable.contains(c)).collect();
            prop_assert!(lost.is_empty(), "{lost:?} lost by {act:?}: {:?}", world.files());
        }
    }

    /// Without other people, taking back every run, the last one first, gives
    /// the first state again.
    #[test]
    fn every_history_can_be_taken_back(
        insensitive in any::<bool>(),
        acts in prop::collection::vec(act(false), 1..10),
    ) {
        let mut world = World::new(insensitive, true);
        let first = world.files();
        for act in &acts {
            world.act(act);
            if world.is_open {
                return Ok(());
            }
        }
        let mut rounds = 0;
        while let Some(id) = world.store.last_undoable().unwrap() {
            let ops = world.store.undo_ops(&id).unwrap();
            let problems = world.carry_out(RunKind::Undo, Some(id), ops, None);
            prop_assert!(problems.is_empty(), "{problems:?}: {:?}", world.files());
            rounds += 1;
            prop_assert!(rounds <= acts.len());
        }
        prop_assert_eq!(world.files(), first);
    }
}
