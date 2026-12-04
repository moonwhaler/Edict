//! Per-user data: the journal directory and the run lock.

use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use crate::branding::{APP_NAME, DATA_DIR_ENV};
use crate::journal::{Journal, RunKind};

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

    /// All readable journals, oldest first. Unreadable files are returned as errors.
    pub fn journals(&self) -> io::Result<Vec<Result<Journal, (PathBuf, io::Error)>>> {
        let mut paths: Vec<PathBuf> = std::fs::read_dir(self.journal_dir())?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
            .collect();
        paths.sort();
        Ok(paths.into_iter().map(|p| Journal::read(&p).map_err(|e| (p, e))).collect())
    }

    /// Journals without an end marker. Only meaningful while holding the lock.
    pub fn incomplete(&self) -> io::Result<Vec<Journal>> {
        Ok(self.journals()?.into_iter().filter_map(Result::ok).filter(|j| j.end.is_none()).collect())
    }

    pub fn find(&self, run_id: &str) -> io::Result<Journal> {
        Journal::read(&self.journal_path(run_id))
    }

    /// Deletes old journals. A run is kept when it is among the newest
    /// `keep_runs` runs **or** younger than `keep_days`. A run is always
    /// deleted together with its whole undo chain (undo runs, redo runs, ...),
    /// so an undone run can never look undoable again. Incomplete journals,
    /// unreadable files and the newest chain are never deleted. Returns the
    /// number of journal files removed.
    pub fn prune(&self, keep_runs: usize, keep_days: u32) -> io::Result<usize> {
        let journals: Vec<Journal> = self.journals()?.into_iter().filter_map(Result::ok).collect();
        let by_id: HashMap<&str, &Journal> = journals.iter().map(|j| (j.header.run_id.as_str(), j)).collect();
        let root_of = |j: &Journal| -> String {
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
        let mut chains: HashMap<String, Vec<&Journal>> = HashMap::new();
        for j in &journals {
            chains.entry(root_of(j)).or_default().push(j);
        }
        let mut chains: Vec<(jiff::Timestamp, bool, Vec<&Journal>)> = chains
            .into_values()
            .map(|js| {
                let newest = js.iter().map(|j| j.header.created).max().unwrap_or(jiff::Timestamp::UNIX_EPOCH);
                let incomplete = js.iter().any(|j| j.end.is_none());
                (newest, incomplete, js)
            })
            .collect();
        chains.sort_by_key(|c| std::cmp::Reverse(c.0));
        let cutoff = jiff::Timestamp::now() - jiff::SignedDuration::from_hours(24 * i64::from(keep_days));
        let mut removed = 0;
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

    /// Run ids whose changes are currently undone. An undo that was itself
    /// undone (a redo) no longer counts.
    pub fn undone(&self) -> io::Result<HashSet<String>> {
        let mut undos: HashMap<String, Vec<String>> = HashMap::new();
        for j in self.journals()?.into_iter().filter_map(Result::ok) {
            if j.header.kind == RunKind::Undo
                && !j.applied().is_empty()
                && let Some(of) = j.header.undo_of
            {
                undos.entry(of).or_default().push(j.header.run_id);
            }
        }
        fn is_undone(id: &str, undos: &HashMap<String, Vec<String>>, depth: usize) -> bool {
            depth < 64 && undos.get(id).is_some_and(|us| us.iter().any(|u| !is_undone(u, undos, depth + 1)))
        }
        let ids: Vec<String> = undos.keys().cloned().collect();
        Ok(ids.into_iter().filter(|id| is_undone(id, &undos, 0)).collect())
    }
}
