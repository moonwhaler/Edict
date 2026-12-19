//! Per-user data: the journal directory and the run lock.

use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use crate::branding::{APP_NAME, DATA_DIR_ENV};
use crate::journal::{Info, Journal, RunKind};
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
            Err(std::fs::TryLockError::WouldBlock) => {
                Err(io::Error::new(io::ErrorKind::WouldBlock, "another rename run is in progress"))
            }
            Err(std::fs::TryLockError::Error(e)) => Err(e),
        }
    }

    /// A new run id that sorts chronologically (UTC, nanoseconds).
    pub fn new_run_id(&self) -> String {
        loop {
            let now = jiff::Timestamp::now();
            let id = format!("{}-{:09}", now.strftime("%Y%m%dT%H%M%S"), now.subsec_nanosecond().unsigned_abs());
            if !self.journal_path(&id).exists() {
                return id;
            }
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

    /// Runs whose changes are currently undone. An undo that was itself
    /// undone (a redo) does not count.
    pub fn undone(&self) -> io::Result<Undone> {
        let mut undos: HashMap<String, Vec<Info>> = HashMap::new();
        for r in self.readable_runs()? {
            if r.header.kind == RunKind::Undo
                && r.in_effect()
                && let Some(of) = r.header.undo_of.clone()
            {
                undos.entry(of).or_default().push(r);
            }
        }
        fn is_undone(id: &str, undos: &HashMap<String, Vec<Info>>, depth: usize) -> bool {
            depth < 64 && standing(id, undos, depth).any(|u| u.reached_the_end())
        }
        /// The undo runs of `id` that are still in effect.
        fn standing<'a>(
            id: &str,
            undos: &'a HashMap<String, Vec<Info>>,
            depth: usize,
        ) -> impl Iterator<Item = &'a Info> {
            let runs = undos.get(id).map_or(&[][..], Vec::as_slice);
            runs.iter().filter(move |u| !is_undone(&u.header.run_id, undos, depth + 1))
        }
        let mut out = Undone::default();
        for id in undos.keys() {
            let partial: Vec<String> = standing(id, &undos, 0).map(|u| u.header.run_id.clone()).collect();
            if is_undone(id, &undos, 0) {
                out.fully.insert(id.clone());
            } else if !partial.is_empty() {
                out.partly.insert(id.clone(), partial);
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

    /// The ops that undo a run. After an undo that was stopped, the ones it
    /// left over.
    pub fn undo_ops(&self, run_id: &str) -> Result<Vec<Op>, UndoError> {
        let undone = self.undone()?;
        if undone.fully.contains(run_id) {
            return Err(UndoError::AlreadyUndone(run_id.to_owned()));
        }
        let mut journal = self.find(run_id)?;
        self.follow_redone(&mut journal)?;
        let mut ops = undo_ops(&journal)?;
        for id in undone.partly.get(run_id).into_iter().flatten() {
            let undo = self.find(id)?;
            let applied: HashSet<(&Path, Option<&Path>)> =
                undo.applied().into_iter().map(|i| undo.ops[i].ends()).collect();
            ops.retain(|op| !applied.contains(&op.ends()));
        }
        Ok(ops)
    }

    /// A redo makes copies and moves to another drive again, as new files:
    /// puts those into the results of the run that made them first.
    fn follow_redone(&self, journal: &mut Journal) -> io::Result<()> {
        let copies: HashMap<_, usize> = journal.results.keys().map(|&i| (journal.ops[i].ends(), i)).collect();
        let mut family = HashSet::from([journal.header.run_id.clone()]);
        // Oldest first, so an undo run comes after the run it undoes.
        for r in self.readable_runs()? {
            if !r.header.undo_of.as_ref().is_some_and(|of| family.contains(of)) {
                continue;
            }
            let later = Journal::read(&r.path)?;
            for i in later.applied() {
                if let Some(made) = later.results.get(&i)
                    && let Some(&first) = copies.get(&later.ops[i].ends())
                {
                    journal.results.insert(first, made.clone());
                }
            }
            family.insert(r.header.run_id);
        }
        Ok(())
    }
}

/// Which runs are undone (see [`Store::undone`]).
#[derive(Debug, Default)]
pub struct Undone {
    pub fully: HashSet<String>,
    /// Runs whose undo was stopped, with the undo runs that count.
    pub partly: HashMap<String, Vec<String>>,
}
