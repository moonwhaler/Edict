//! Undo of finished runs and recovery of interrupted ones.

use std::io;

use crate::exec::OpStatus;
use crate::fs::{DirCache, Fs, Identity, ItemKindExt, stat_opt};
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
    Ok(applied.into_iter().rev().filter_map(|i| journal.ops[i].undo(journal.results.get(&i), i)).collect())
}

/// Copies and transfers that created their target just before a crash,
/// before the journal recorded it. A file at the target is adopted only
/// when the op had started (so its temp name was ours) **and** the file has
/// the source's size and modification time (copies keep both). Anything
/// else at the target is foreign and left alone.
pub fn adoptions(fs: &dyn Fs, journal: &Journal) -> io::Result<Vec<(usize, Identity)>> {
    let mut out = Vec::new();
    for &i in &journal.started {
        if journal.results.contains_key(&i) {
            continue;
        }
        let Some(Op::Copy { from, to, id, .. } | Op::Transfer { from, to, id, .. }) = journal.ops.get(i) else {
            continue;
        };
        let Some(t) = stat_opt(fs, to)? else { continue };
        let source_like = |s: &Identity| s.len == t.len && s.mtime_ns.is_some() && s.mtime_ns == t.mtime_ns;
        let src = stat_opt(fs, from)?;
        let matches_source = match &src {
            Some(s) => s.same_file(id) && source_like(s),
            None => source_like(id),
        };
        let is_the_source = t.id.is_some() && t.id == id.id;
        if t.kind.is_file() && matches_source && !is_the_source {
            out.push((i, t));
        }
    }
    Ok(out)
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
    let adopted: std::collections::BTreeMap<usize, Identity> = adoptions(fs, journal)?.into_iter().collect();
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
            // Copies and transfers never take part in the prefix search;
            // each is decided by its journal lines and what is on disk.
            Op::Copy { .. } => journal.results.contains_key(&i) || adopted.contains_key(&i),
            Op::Transfer { from, id, .. } => {
                (journal.results.contains_key(&i) || adopted.contains_key(&i))
                    && !stat_opt(fs, from)?.is_some_and(|s| s.same_file(id))
            }
            Op::Uncopy { to, created, .. } => !stat_opt(fs, to)?.is_some_and(|s| s.same_file(created)),
        };
        if done {
            status[i] = OpStatus::Done;
        }
    }
    Ok(status)
}
