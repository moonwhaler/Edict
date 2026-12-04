//! Journaled execution of a plan's ops.
//!
//! The executor is a small state machine driven by the caller: [`Executor::run`]
//! returns when all ops ran, an op failed, or the run was cancelled. After a
//! failure the caller chooses: run again (retry), [`Executor::skip`], or
//! [`Executor::rollback`]. [`Executor::finish`] writes the end marker.

use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::fs::Fs;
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
        Ok(Self { fs, run_id: header.run_id, ops, group, status, pos: 0, journal, since_mark: 0 })
    }

    /// Continues an interrupted run with statuses established by recovery.
    pub fn resume(fs: &'a dyn Fs, journal: &Journal, status: Vec<OpStatus>) -> io::Result<Self> {
        let pos = status.iter().position(|s| *s == OpStatus::Pending).unwrap_or(status.len());
        let writer = Writer::append(&journal.path)?;
        Ok(Self {
            fs,
            run_id: journal.header.run_id.clone(),
            ops: journal.ops.clone(),
            group: groups(&journal.ops),
            status,
            pos,
            journal: writer,
            since_mark: 0,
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
            if let Err(error) = apply(self.fs, &self.ops[self.pos]) {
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

    fn mark_skipped(&mut self, i: usize, error: &str) {
        self.status[i] = OpStatus::Skipped;
        let _ = self.journal.skip(i, error);
    }

    fn revert(&mut self, k: usize, issues: &mut Vec<Issue>) {
        match apply(self.fs, &self.ops[k].inverse()) {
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
    for (i, op) in ops.iter().enumerate() {
        let paths: Vec<&Path> = match op {
            Op::Rename { from, to, .. } => vec![from, to],
            Op::Mkdir { path } | Op::Rmdir { path } => vec![path],
        };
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

/// Applies one op after verifying its precondition.
pub fn apply(fs: &dyn Fs, op: &Op) -> io::Result<()> {
    match op {
        Op::Rename { from, to, id } => {
            let current = fs.stat(from)?;
            if !current.same_file(id) {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "the file changed since the preview"));
            }
            fs.rename_noreplace(from, to)
        }
        Op::Mkdir { path } => fs.create_dir(path),
        Op::Rmdir { path } => fs.remove_dir(path),
    }
}
