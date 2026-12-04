//! Undo of finished runs and recovery of interrupted ones.

use std::io;

use crate::exec::OpStatus;
use crate::fs::{DirCache, Fs, stat_opt};
use crate::journal::Journal;
use crate::plan::Op;

#[derive(Debug, thiserror::Error)]
pub enum UndoError {
    #[error("run {0} did not finish; recover it first")]
    Incomplete(String),
    #[error("run {0} changed nothing that is still in effect")]
    NothingToUndo(String),
}

/// Ops that revert a finished run: the inverse of every applied op, newest
/// first. Each one is verified again when it executes, so files changed since
/// the run are skipped and reported, never overwritten.
pub fn undo_ops(journal: &Journal) -> Result<Vec<Op>, UndoError> {
    if journal.end.is_none() {
        return Err(UndoError::Incomplete(journal.header.run_id.clone()));
    }
    let applied = journal.applied();
    if applied.is_empty() {
        return Err(UndoError::NothingToUndo(journal.header.run_id.clone()));
    }
    Ok(applied.into_iter().rev().map(|i| journal.ops[i].inverse()).collect())
}

/// Works out which ops of an interrupted run actually happened, by looking at
/// the filesystem rather than trusting progress markers.
///
/// Ops run strictly in order, so the applied ones form a prefix (apart from
/// skipped and reverted ops, which the journal records). The prefix ends at
/// the first rename whose source still holds the recorded file under its
/// exact name.
pub fn analyse(fs: &dyn Fs, journal: &Journal) -> io::Result<Vec<OpStatus>> {
    let n = journal.ops.len();
    let mut status = vec![OpStatus::Pending; n];
    if !journal.ready {
        return Ok(status);
    }
    for &i in &journal.skipped {
        if i < n {
            status[i] = OpStatus::Skipped;
        }
    }
    for &i in &journal.reverted {
        if i < n {
            status[i] = OpStatus::Reverted;
        }
    }
    let mut dirs = DirCache::new(fs);
    let mut prefix = n;
    for (i, op) in journal.ops.iter().enumerate() {
        if status[i] != OpStatus::Pending {
            continue;
        }
        if let Op::Rename { from, id, .. } = op
            && dirs.exact_exists(from)
            && stat_opt(fs, from)?.is_some_and(|cur| cur.same_file(id))
        {
            prefix = i;
            break;
        }
    }
    let first_rename = journal.ops.iter().position(|o| matches!(o, Op::Rename { .. }));
    let no_rename_done = first_rename.is_none_or(|f| prefix <= f);
    for (i, op) in journal.ops.iter().enumerate() {
        if status[i] != OpStatus::Pending {
            continue;
        }
        let done = match op {
            Op::Rename { .. } => i < prefix,
            // Directory ops are judged by existence while the world still
            // looks like it did before any rename ran.
            Op::Mkdir { path } if no_rename_done => stat_opt(fs, path)?.is_some(),
            Op::Mkdir { .. } => i < prefix,
            Op::Rmdir { path } if prefix == n => stat_opt(fs, path)?.is_none(),
            Op::Rmdir { .. } => false,
        };
        if done {
            status[i] = OpStatus::Done;
        }
    }
    Ok(status)
}
