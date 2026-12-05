//! Journaled execution of a plan's ops.
//!
//! The executor is a small state machine driven by the caller: [`Executor::run`]
//! returns when all ops ran, an op failed, or the run was cancelled. After a
//! failure the caller chooses: run again (retry), [`Executor::skip`], or
//! [`Executor::rollback`]. [`Executor::finish`] writes the end marker.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::fs::{Fs, Identity, stat_opt};
use crate::journal::{EndStatus, Header, Journal, RunKind, Writer};
use crate::plan::Op;
use crate::store::Store;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpStatus {
    Pending,
    Done,
    Skipped,
    Reverted,
}

#[derive(Debug)]
pub enum Stop {
    Finished,
    Failed { index: usize, error: io::Error },
    Cancelled,
}

/// Something that could not be reverted during skip or rollback.
#[derive(Debug)]
pub struct Issue {
    pub index: usize,
    pub op: Op,
    pub error: io::Error,
}

#[derive(Debug, Clone)]
pub struct Summary {
    pub run_id: String,
    pub status: EndStatus,
    pub done: usize,
    pub skipped: usize,
    pub reverted: usize,
}

const MARK_EVERY: usize = 256;

pub struct Executor<'a> {
    fs: &'a dyn Fs,
    run_id: String,
    ops: Vec<Op>,
    /// Ops that touch a common path belong to one group (a chain, a cycle,
    /// the hops of one file). Skipping acts on whole groups.
    group: Vec<usize>,
    status: Vec<OpStatus>,
    pos: usize,
    journal: Writer,
    since_mark: usize,
    /// What copies and transfers created (from the journal on resume).
    results: BTreeMap<usize, Identity>,
    /// Copies and transfers that began; their temp files are ours.
    started: BTreeSet<usize>,
}

/// Header for a new run.
pub fn header(
    store: &Store,
    kind: RunKind,
    undo_of: Option<String>,
    recipe: Option<serde_json::Value>,
    ops: &[Op],
) -> Header {
    Header {
        format: crate::journal::FORMAT,
        run_id: store.new_run_id(),
        kind,
        created: jiff::Timestamp::now(),
        undo_of,
        recipe,
        params: Default::default(),
        op_count: ops.len(),
    }
}

impl<'a> Executor<'a> {
    /// Writes the journal (header + every op, synced) before touching anything.
    pub fn begin(fs: &'a dyn Fs, store: &Store, header: Header, ops: Vec<Op>) -> io::Result<Self> {
        let journal = Writer::create(&store.journal_path(&header.run_id), &header, &ops)?;
        let status = vec![OpStatus::Pending; ops.len()];
        let group = groups(&ops);
        Ok(Self {
            fs,
            run_id: header.run_id,
            ops,
            group,
            status,
            pos: 0,
            journal,
            since_mark: 0,
            results: BTreeMap::new(),
            started: BTreeSet::new(),
        })
    }

    /// Continues an interrupted run with statuses established by recovery.
    pub fn resume(fs: &'a dyn Fs, journal: &Journal, status: Vec<OpStatus>) -> io::Result<Self> {
        let pos = status.iter().position(|s| *s == OpStatus::Pending).unwrap_or(status.len());
        let mut writer = Writer::append(&journal.path)?;
        let mut results = journal.results.clone();
        // Files a copy created right before a crash, proven ours by recovery.
        for (i, created) in crate::recover::adoptions(fs, journal)? {
            writer.applied(i, &created)?;
            results.insert(i, created);
        }
        Ok(Self {
            fs,
            run_id: journal.header.run_id.clone(),
            ops: journal.ops.clone(),
            group: groups(&journal.ops),
            status,
            pos,
            journal: writer,
            since_mark: 0,
            results,
            started: journal.started.clone(),
        })
    }

    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    pub fn journal_path(&self) -> &Path {
        self.journal.path()
    }

    pub fn ops(&self) -> &[Op] {
        &self.ops
    }

    pub fn status(&self) -> &[OpStatus] {
        &self.status
    }

    pub fn run(&mut self, cancel: &AtomicBool, progress: &mut dyn FnMut(usize, usize)) -> Stop {
        let total = self.ops.len();
        while self.pos < total {
            if cancel.load(Ordering::Relaxed) {
                let _ = self.journal.done(self.pos);
                return Stop::Cancelled;
            }
            if self.status[self.pos] != OpStatus::Pending {
                self.pos += 1;
                continue;
            }
            if let Err(error) = self.apply_at(self.pos, cancel) {
                let _ = self.journal.done(self.pos);
                return Stop::Failed { index: self.pos, error };
            }
            self.status[self.pos] = OpStatus::Done;
            self.pos += 1;
            self.since_mark += 1;
            if self.since_mark >= MARK_EVERY {
                self.since_mark = 0;
                let _ = self.journal.done(self.pos);
            }
            progress(self.pos, total);
        }
        let _ = self.journal.done(self.pos);
        Stop::Finished
    }

    /// Skips the failed op together with its whole group: applied ops of the
    /// group are reverted (newest first) and its pending ops are skipped. So a
    /// swap or chain is either applied completely or not at all, and nothing
    /// is left under a temporary name.
    pub fn skip(&mut self, error: &str) -> Vec<Issue> {
        let i = self.pos;
        let mut issues = Vec::new();
        if i >= self.ops.len() {
            return issues;
        }
        self.mark_skipped(i, error);
        self.remove_leftover_temps();
        let g = self.group[i];
        for k in (0..self.ops.len()).rev() {
            if self.group[k] == g && self.status[k] == OpStatus::Done {
                self.revert(k, &mut issues);
            }
        }
        for k in i + 1..self.ops.len() {
            if self.group[k] == g && self.status[k] == OpStatus::Pending {
                self.mark_skipped(k, "skipped together with a related rename");
            }
        }
        self.pos += 1;
        issues
    }

    /// Applies op `i`, journaling the steps of copies and transfers.
    fn apply_at(&mut self, i: usize, cancel: &AtomicBool) -> io::Result<()> {
        let op = self.ops[i].clone();
        match &op {
            Op::Copy { from, to, temp, id, verify, .. } | Op::Transfer { from, to, temp, id, verify, .. } => {
                let transfer = matches!(op, Op::Transfer { .. });
                if !self.results.contains_key(&i) {
                    // A temp file left by an interrupted attempt of this op is ours.
                    if self.started.contains(&i) && stat_opt(self.fs, temp)?.is_some() {
                        self.fs.remove_file(temp)?;
                    }
                    self.journal.started(i)?;
                    self.started.insert(i);
                    let created = copy_steps(self.fs, from, to, temp, id, *verify, cancel)?;
                    self.journal.applied(i, &created)?;
                    self.results.insert(i, created);
                }
                if transfer { finish_transfer(self.fs, from, id) } else { Ok(()) }
            }
            other => apply(self.fs, other),
        }
    }

    /// Undoes what unfinished copies and transfers left behind: their temp
    /// files (ours: unique names recorded before the copy began) and copies
    /// that are in place but whose op did not complete (a transfer that did
    /// not get to delete its source). A copy is only removed while it is
    /// still exactly the file that was created.
    fn remove_leftover_temps(&mut self) {
        let unfinished: Vec<usize> = self
            .started
            .iter()
            .copied()
            .filter(|&i| matches!(self.status.get(i), Some(OpStatus::Pending | OpStatus::Skipped)))
            .collect();
        for i in unfinished {
            let Some(Op::Copy { to, temp, .. } | Op::Transfer { to, temp, .. }) = self.ops.get(i).cloned() else {
                continue;
            };
            if let Some(created) = self.results.remove(&i) {
                let undo =
                    Op::Uncopy { from: to.clone(), to: to.clone(), created: created.clone(), id: created, group: None };
                let _ = apply(self.fs, &undo);
            }
            if matches!(stat_opt(self.fs, &temp), Ok(Some(_))) {
                let _ = self.fs.remove_file(&temp);
            }
        }
    }

    fn mark_skipped(&mut self, i: usize, error: &str) {
        self.status[i] = OpStatus::Skipped;
        let _ = self.journal.skip(i, error);
    }

    fn revert(&mut self, k: usize, issues: &mut Vec<Issue>) {
        let result = match self.ops[k].undo(self.results.get(&k), k) {
            None => Ok(()),
            Some(inv) => apply(self.fs, &inv),
        };
        match result {
            Ok(()) => {
                self.status[k] = OpStatus::Reverted;
                let _ = self.journal.revert(k);
            }
            Err(error) => issues.push(Issue { index: k, op: self.ops[k].clone(), error }),
        }
    }

    /// Reverts every applied op, newest first. Ops that cannot be reverted are
    /// reported and left alone; nothing is ever forced.
    pub fn rollback(&mut self) -> Vec<Issue> {
        let _ = self.journal.rollback();
        let mut issues = Vec::new();
        self.remove_leftover_temps();
        for k in (0..self.ops.len()).rev() {
            if self.status[k] == OpStatus::Done {
                self.revert(k, &mut issues);
            }
        }
        issues
    }

    pub fn finish(&mut self, status: EndStatus) -> io::Result<Summary> {
        self.journal.done(self.pos)?;
        self.journal.end(status)?;
        let count = |s: OpStatus| self.status.iter().filter(|x| **x == s).count();
        Ok(Summary {
            run_id: self.run_id.clone(),
            status,
            done: count(OpStatus::Done),
            skipped: count(OpStatus::Skipped),
            reverted: count(OpStatus::Reverted),
        })
    }

    /// End status that matches what happened so far.
    pub fn natural_status(&self) -> EndStatus {
        let done = self.status.contains(&OpStatus::Done);
        let incomplete = self.status.iter().any(|s| matches!(s, OpStatus::Pending | OpStatus::Skipped));
        match (done, incomplete) {
            (false, _) => EndStatus::RolledBack,
            (true, false) => EndStatus::Complete,
            (true, true) => EndStatus::Partial,
        }
    }
}

/// Groups ops that share a path (case-folded and NFC-normalised, so links on
/// case-insensitive filesystems are not missed; over-grouping is harmless).
fn groups(ops: &[Op]) -> Vec<usize> {
    use std::collections::HashMap;
    use unicode_normalization::UnicodeNormalization;

    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    let key = |p: &Path| -> String { p.to_string_lossy().nfc().collect::<String>().to_lowercase() };
    let mut parent: Vec<usize> = (0..ops.len()).collect();
    let mut owner: HashMap<String, usize> = HashMap::new();
    let mut by_group: HashMap<u32, usize> = HashMap::new();
    for (i, op) in ops.iter().enumerate() {
        if let Some(g) = op.group() {
            match by_group.get(&g) {
                Some(&j) => {
                    let (a, b) = (find(&mut parent, i), find(&mut parent, j));
                    parent[a] = b;
                }
                None => {
                    by_group.insert(g, i);
                }
            }
        }
        let paths = op.paths();
        for p in paths {
            match owner.get(&key(p)) {
                Some(&j) => {
                    let (a, b) = (find(&mut parent, i), find(&mut parent, j));
                    parent[a] = b;
                }
                None => {
                    owner.insert(key(p), i);
                }
            }
        }
    }
    (0..ops.len()).map(|i| find(&mut parent, i)).collect()
}

fn changed() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "the file changed since the preview")
}

/// Applies one op after verifying its precondition. Copies and transfers
/// run without journal lines here (used for reverts); the executor journals
/// them through its own path.
pub fn apply(fs: &dyn Fs, op: &Op) -> io::Result<()> {
    match op {
        Op::Rename { from, to, id, .. } => {
            let current = fs.stat(from)?;
            if !current.same_file(id) {
                return Err(changed());
            }
            match fs.rename_noreplace(from, to) {
                Err(e) if e.kind() == io::ErrorKind::CrossesDevices => Err(io::Error::new(
                    io::ErrorKind::CrossesDevices,
                    "can't move across drives here (the target is on another drive or mount)",
                )),
                other => other,
            }
        }
        Op::Mkdir { path } => fs.create_dir(path),
        Op::Rmdir { path } => fs.remove_dir(path),
        Op::Copy { from, to, temp, id, verify, .. } => {
            copy_steps(fs, from, to, temp, id, *verify, &AtomicBool::new(false)).map(|_| ())
        }
        Op::Transfer { from, to, temp, id, verify, .. } => {
            copy_steps(fs, from, to, temp, id, *verify, &AtomicBool::new(false))?;
            finish_transfer(fs, from, id)
        }
        Op::Uncopy { to, created, .. } => {
            // Only ever deletes the exact file the copy created, unchanged.
            let current = fs.stat(to)?;
            if !current.same_file(created) || current.len != created.len || current.mtime_ns != created.mtime_ns {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "the copy was changed since it was made; it was kept",
                ));
            }
            fs.remove_file(to)?;
            if let Some(dir) = to.parent() {
                let _ = fs.sync_dir(dir);
            }
            Ok(())
        }
    }
}

/// Copy into `temp`, verify, rename to `to` (never replacing), make it
/// durable. Returns the identity of the new file. On failure nothing is left
/// behind under `temp`.
fn copy_steps(
    fs: &dyn Fs,
    from: &Path,
    to: &Path,
    temp: &Path,
    id: &Identity,
    verify: bool,
    cancel: &AtomicBool,
) -> io::Result<Identity> {
    let current = fs.stat(from)?;
    if !current.same_file(id) {
        return Err(changed());
    }
    fs.copy_file(from, temp, cancel)?;
    let cleanup = |e: io::Error| {
        let _ = fs.remove_file(temp);
        e
    };
    let copied = fs.stat(temp).map_err(cleanup)?;
    if copied.len != current.len {
        return Err(cleanup(io::Error::new(io::ErrorKind::InvalidData, "the copy is incomplete")));
    }
    if verify && !fs.same_content(from, temp).map_err(cleanup)? {
        return Err(cleanup(io::Error::new(io::ErrorKind::InvalidData, "the copy differs from the original")));
    }
    fs.rename_noreplace(temp, to).map_err(cleanup)?;
    if let Some(dir) = to.parent() {
        fs.sync_dir(dir)?;
    }
    fs.stat(to)
}

/// Deletes the source of a transfer whose copy is in place and durable,
/// after checking the source is still the planned file.
fn finish_transfer(fs: &dyn Fs, from: &Path, id: &Identity) -> io::Result<()> {
    match stat_opt(fs, from)? {
        None => Ok(()),
        Some(cur) if cur.same_file(id) => {
            fs.remove_file(from)?;
            if let Some(dir) = from.parent() {
                let _ = fs.sync_dir(dir);
            }
            Ok(())
        }
        Some(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the original changed while it was being moved; both files were kept",
        )),
    }
}
