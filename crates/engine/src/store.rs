//! Per-user data: the journal directory and the run lock.

use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use crate::branding::{APP_NAME, DATA_DIR_ENV};
use crate::fault::Refusal;
use crate::fs::Identity;
use crate::journal::{Copied, EndStatus, Info, Journal, RunKind, changes_a_file, has_copies};
use crate::plan::Op;
use crate::recover::{UndoError, undo_ops};

pub struct Store {
    root: PathBuf,
}

/// Held while a run, undo or recovery is in progress. Released on drop.
#[derive(Debug)]
pub struct StoreLock {
    _file: File,
}

impl Store {
    /// The data directory: `$EDICT_DATA_DIR` or the platform default.
    pub fn default_location() -> Option<PathBuf> {
        if let Some(dir) = std::env::var_os(DATA_DIR_ENV) {
            return Some(PathBuf::from(dir));
        }
        directories::ProjectDirs::from("", "", APP_NAME).map(|d| d.data_dir().to_path_buf())
    }

    pub fn open(root: impl Into<PathBuf>) -> io::Result<Self> {
        let root = root.into();
        std::fs::create_dir_all(root.join("journal"))?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn journal_dir(&self) -> PathBuf {
        self.root.join("journal")
    }

    /// Serialises runs, undo and recovery across processes.
    pub fn lock(&self) -> io::Result<StoreLock> {
        let file = OpenOptions::new().create(true).truncate(false).write(true).open(self.root.join("lock"))?;
        match file.try_lock() {
            Ok(()) => Ok(StoreLock { _file: file }),
            Err(std::fs::TryLockError::WouldBlock) => Err(Refusal::RunInProgress.into()),
            Err(std::fs::TryLockError::Error(e)) => Err(e),
        }
    }

    /// A new run id that sorts chronologically (UTC, nanoseconds).
    pub fn new_run_id(&self) -> String {
        let id =
            |t: jiff::Timestamp| format!("{}-{:09}", t.strftime("%Y%m%dT%H%M%S"), t.subsec_nanosecond().unsigned_abs());
        let newest = self.readable_runs().ok().and_then(|runs| runs.into_iter().next_back());
        let new = id(jiff::Timestamp::now());
        match newest {
            // The clock was set back: an undo must still come after its run.
            Some(run) if run.header.run_id >= new => {
                let after =
                    run.header.run_id.rsplit_once('-').and_then(|(time, n)| Some((time, n.parse::<u64>().ok()? + 1)));
                after.map_or(new, |(time, n)| format!("{time}-{n:09}"))
            }
            _ => new,
        }
    }

    pub fn journal_path(&self, run_id: &str) -> PathBuf {
        self.journal_dir().join(format!("{run_id}.jsonl"))
    }

    /// Every run, oldest first. Unreadable files are returned as errors.
    pub fn runs(&self) -> io::Result<Vec<Result<Info, (PathBuf, io::Error)>>> {
        let mut paths: Vec<PathBuf> = std::fs::read_dir(self.journal_dir())?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
            .collect();
        paths.sort();
        Ok(paths.into_iter().map(|p| Info::read(&p).map_err(|e| (p, e))).collect())
    }

    fn readable_runs(&self) -> io::Result<Vec<Info>> {
        Ok(self.runs()?.into_iter().filter_map(Result::ok).collect())
    }

    /// Runs that started and have no end marker. Only meaningful while holding
    /// the lock. A journal whose op list was never completed is not one of
    /// them: nothing ran, and [`Store::prune`] removes it.
    pub fn incomplete(&self) -> io::Result<Vec<Journal>> {
        let open = self.readable_runs()?.into_iter().filter(|r| r.end.is_none());
        Ok(open.filter_map(|r| Journal::read(&r.path).ok()).filter(|j| j.ready && j.end.is_none()).collect())
    }

    pub fn find(&self, run_id: &str) -> io::Result<Journal> {
        Journal::read(&self.journal_path(run_id))
    }

    /// Deletes old journals. A run is kept when it is among the newest
    /// `keep_runs` runs **or** younger than `keep_days`. A run is always
    /// deleted together with its whole undo chain (undo runs, redo runs, ...),
    /// so an undone run can never look undoable again. Interrupted runs,
    /// unreadable files and the newest chain are never deleted; journals of
    /// runs that never started always are. Does nothing while a run is in
    /// progress. Returns the number of journal files removed.
    pub fn prune(&self, keep_runs: usize, keep_days: u32) -> io::Result<usize> {
        let _lock = match self.lock() {
            Ok(lock) => lock,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(0),
            Err(e) => return Err(e),
        };
        let mut removed = 0;
        let mut runs: Vec<Info> = Vec::new();
        for r in self.readable_runs()? {
            if r.end.is_none() && Journal::read(&r.path).is_ok_and(|j| !j.ready) {
                std::fs::remove_file(&r.path)?;
                removed += 1;
            } else {
                runs.push(r);
            }
        }
        let by_id: HashMap<&str, &Info> = runs.iter().map(|j| (j.header.run_id.as_str(), j)).collect();
        let root_of = |j: &Info| -> String {
            let mut cur = j;
            for _ in 0..1024 {
                match cur.header.undo_of.as_deref().and_then(|id| by_id.get(id)) {
                    Some(parent) => cur = parent,
                    None => break,
                }
            }
            // An undo whose original is already gone is its own chain root.
            cur.header
                .undo_of
                .clone()
                .filter(|id| !by_id.contains_key(id.as_str()))
                .unwrap_or_else(|| cur.header.run_id.clone())
        };
        let mut chains: HashMap<String, Vec<&Info>> = HashMap::new();
        for j in &runs {
            chains.entry(root_of(j)).or_default().push(j);
        }
        let mut chains: Vec<(jiff::Timestamp, bool, Vec<&Info>)> = chains
            .into_values()
            .map(|js| {
                let newest = js.iter().map(|j| j.header.created).max().unwrap_or(jiff::Timestamp::UNIX_EPOCH);
                let incomplete = js.iter().any(|j| j.end.is_none());
                (newest, incomplete, js)
            })
            .collect();
        chains.sort_by_key(|c| std::cmp::Reverse(c.0));
        let cutoff = jiff::Timestamp::now() - jiff::SignedDuration::from_hours(24 * i64::from(keep_days));
        for (rank, (newest, incomplete, js)) in chains.iter().enumerate() {
            if rank == 0 || rank < keep_runs || *newest >= cutoff || *incomplete {
                continue;
            }
            for j in js {
                std::fs::remove_file(&j.path)?;
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// Which runs are undone, wholly or in part. A redone run is not.
    pub fn undone(&self) -> io::Result<Undone> {
        let mut out = Undone::default();
        for chain in chains(self.readable_runs()?) {
            let whole = chain[1..].iter().all(|(r, _)| r.end == Some(EndStatus::Complete));
            if let (true, Some((last, depth))) = (whole, chain.last()) {
                // Each undo took back all there was: only the last one counts.
                let gone = |(i, r): &(usize, &(Info, usize))| match i {
                    0 => depth % 2 == 1,
                    _ => r.0.header.run_id != last.header.run_id,
                };
                out.fully.extend(chain.iter().enumerate().filter(gone).map(|(_, (r, _))| r.header.run_id.clone()));
                continue;
            }
            let chain = Chain::read(chain)?;
            for (i, (journal, _)) in chain.journals.iter().enumerate() {
                let (left, id) = (chain.left(i).len(), journal.header.run_id.clone());
                if left == 0 {
                    out.fully.insert(id);
                } else if left < journal.applied().len() {
                    out.partly.insert(id, left);
                }
            }
        }
        Ok(out)
    }

    /// The newest run that left changes behind and is not undone.
    pub fn last_undoable(&self) -> io::Result<Option<String>> {
        let undone = self.undone()?;
        let runs = self.readable_runs()?.into_iter().rev();
        Ok(runs
            .filter(|r| r.header.kind == RunKind::Run && r.in_effect())
            .map(|r| r.header.run_id)
            .find(|id| !undone.fully.contains(id)))
    }

    /// The ops that take back what is still in effect of a run: all of it, or
    /// what earlier undos skipped or did not get to.
    pub fn undo_ops(&self, run_id: &str) -> Result<Vec<Op>, UndoError> {
        let mut journal = self.find(run_id)?;
        if journal.end.is_none() {
            return Err(UndoError::Incomplete(run_id.to_owned()));
        }
        let runs = self.readable_runs()?;
        let is_it = |(r, _): &(Info, usize)| r.header.run_id == run_id;
        let Some(chain) = chains(runs.clone()).into_iter().find(|c| c.iter().any(is_it)) else {
            return Err(UndoError::NothingToUndo(run_id.to_owned()));
        };
        let at = chain.iter().position(is_it).unwrap_or(0);
        let chain = Chain::read(chain)?;
        let left = chain.left(at);
        if left.is_empty() {
            return Err(UndoError::AlreadyUndone(run_id.to_owned()));
        }
        let later = runs.into_iter().filter(|r| r.header.run_id.as_str() > run_id);
        let successors = Successors::read(later)?;
        for (&i, copied) in &mut journal.results {
            if matches!(journal.ops[i], Op::Copy { .. }) {
                successors.follow_unedited(&mut copied.created);
            } else {
                successors.follow(&mut copied.created);
            }
        }
        let mut ops = undo_ops(&journal, &left);
        for op in &mut ops {
            if let Op::Rename { id, .. } | Op::Copy { id, .. } | Op::Uncopy { id, .. } = op {
                successors.follow(id);
            }
        }
        Ok(ops)
    }
}

/// The runs in effect, each with its undo runs, their undos (redos) and so on,
/// oldest first. The number is how many steps an undo is away from the run:
/// an odd one takes changes back, an even one makes them again.
fn chains(runs: Vec<Info>) -> Vec<Vec<(Info, usize)>> {
    let mut chains: Vec<Vec<(Info, usize)>> = Vec::new();
    let mut place: HashMap<String, (usize, usize)> = HashMap::new();
    for run in runs.into_iter().filter(Info::in_effect) {
        // An undo is younger than what it undoes. One whose run is no longer
        // known starts a chain of its own.
        let (chain, depth) = match run.header.undo_of.as_ref().and_then(|of| place.get(of)) {
            Some(&(chain, depth)) => (chain, depth + 1),
            None => {
                chains.push(Vec::new());
                (chains.len() - 1, 0)
            }
        };
        place.insert(run.header.run_id.clone(), (chain, depth));
        chains[chain].push((run, depth));
    }
    chains
}

/// A run and all its undos and redos, with what they did.
struct Chain {
    journals: Vec<(Journal, usize)>,
    /// The journal that made or took back each change last.
    latest: HashMap<Change, usize>,
}

/// What an op does, whether it is done or undone: the two paths, in a fixed
/// order. It is unique within a run.
type Change = (PathBuf, Option<PathBuf>);

fn change(op: &Op) -> Change {
    match op.ends() {
        (a, Some(b)) => (a.min(b).to_path_buf(), Some(a.max(b).to_path_buf())),
        (a, None) => (a.to_path_buf(), None),
    }
}

impl Chain {
    fn read(chain: Vec<(Info, usize)>) -> io::Result<Self> {
        let journals: Vec<(Journal, usize)> =
            chain.into_iter().map(|(r, depth)| Ok((Journal::read(&r.path)?, depth))).collect::<io::Result<_>>()?;
        let mut latest = HashMap::new();
        for (at, (journal, _)) in journals.iter().enumerate() {
            latest.extend(journal.applied().into_iter().map(|i| (change(&journal.ops[i]), at)));
        }
        Ok(Self { journals, latest })
    }

    /// The ops of a journal whose effect stands. Redos bring back the effect of
    /// the run itself; an undo or redo stands until another one replaces it.
    fn left(&self, at: usize) -> Vec<usize> {
        let journal = &self.journals[at].0;
        let stands = |by: usize| if at == 0 { self.journals[by].1.is_multiple_of(2) } else { by == at };
        let mut left = journal.applied();
        left.retain(|&i| self.latest.get(&change(&journal.ops[i])).is_some_and(|&by| stands(by)));
        // A folder that can't be removed, because it holds something else now,
        // doesn't keep a run from being undone.
        if left.len() < journal.applied().len() && !left.iter().any(|&i| changes_a_file(&journal.ops[i])) {
            left.clear();
        }
        left
    }
}

/// What became of files that later runs replaced with a copy of themselves: a
/// move to another drive, its undo and the redo of a copy all make a new file.
#[derive(Default)]
struct Successors {
    /// Each file as it was replaced and the new one, oldest first.
    steps: Vec<(Identity, Identity)>,
    /// The steps by the inode number of the replaced file.
    by_number: HashMap<u64, Vec<usize>>,
}

impl Successors {
    fn read(runs: impl Iterator<Item = Info>) -> io::Result<Self> {
        let mut out = Self::default();
        // Copies that an undo deleted.
        let mut deleted: HashMap<PathBuf, Identity> = HashMap::new();
        for run in runs {
            if !has_copies(&run.path)? {
                continue;
            }
            let journal = Journal::read(&run.path)?;
            for i in journal.applied() {
                let made = journal.results.get(&i);
                match (&journal.ops[i], made) {
                    (Op::Transfer { id, .. }, Some(made)) => out.add_move(id, made),
                    (Op::Copy { to, .. }, Some(made)) => {
                        if let Some(copy) = deleted.remove(to) {
                            out.add(copy, made.created.clone());
                        }
                    }
                    (Op::Uncopy { to, created, .. }, _) => {
                        deleted.insert(to.clone(), created.clone());
                    }
                    _ => {}
                }
            }
            for (i, back) in &journal.restored {
                match (&journal.ops[*i], journal.results.get(i)) {
                    (Op::Transfer { id, .. }, Some(made)) => {
                        out.add_move(id, made);
                        // Size and time of what was there when it was taken back.
                        out.add(Identity { id: made.created.id, ..back.clone() }, back.clone());
                    }
                    (Op::Uncopy { created, .. }, _) => out.add(created.clone(), back.clone()),
                    _ => {}
                }
            }
        }
        Ok(out)
    }

    fn add_move(&mut self, id: &Identity, made: &Copied) {
        self.add(made.source.as_ref().unwrap_or(id).clone(), made.created.clone());
    }

    fn add(&mut self, before: Identity, after: Identity) {
        if let Some(id) = before.id {
            self.by_number.entry(id.ino).or_default().push(self.steps.len());
            self.steps.push((before, after));
        }
    }

    /// Goes from `file` to its latest successor.
    fn follow(&self, file: &mut Identity) {
        self.follow_while(file, |_, _| true);
    }

    /// [`Self::follow`] for a copy that is to be deleted. It ends where the copy
    /// had been edited: its successor is no longer the copy that a run made.
    fn follow_unedited(&self, file: &mut Identity) {
        self.follow_while(file, Identity::alike);
    }

    fn follow_while(&self, file: &mut Identity, goes_on: impl Fn(&Identity, &Identity) -> bool) {
        let mut from = 0;
        while let Some(at) = self.next(file, from).filter(|&at| goes_on(&self.steps[at].0, file)) {
            *file = self.steps[at].1.clone();
            from = at + 1;
        }
    }

    /// The first step from `from` on that replaced `file`, whose drive may have
    /// got another device number since.
    fn next(&self, file: &Identity, from: usize) -> Option<usize> {
        let steps = self.by_number.get(&file.id?.ino)?;
        let is_it = |before: &Identity| before.same_file(file) || before.same_across_mounts(file);
        steps[steps.partition_point(|&at| at < from)..].iter().copied().find(|&at| is_it(&self.steps[at].0))
    }
}

/// Which runs are undone (see [`Store::undone`]).
#[derive(Debug, Default)]
pub struct Undone {
    pub fully: HashSet<String>,
    /// Runs undone in part, with the number of ops still in effect.
    pub partly: HashMap<String, usize>,
}
