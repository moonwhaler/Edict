//! Undo of finished runs and recovery of interrupted ones.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use crate::exec::OpStatus;
use crate::fs::{DirCache, Fs, Identity, ItemKindExt, recognised, stat_opt};
use crate::journal::{Copied, Journal, changes_a_file};
use crate::model::ItemKind;
use crate::plan::{Op, seed};
use crate::tracks::{Renames, Track};

#[derive(Debug, thiserror::Error)]
pub enum UndoError {
    #[error("run {0} did not finish; recover it first")]
    Incomplete(String),
    #[error("run {0} changed nothing that is still in effect")]
    NothingToUndo(String),
    #[error("run {0} is already undone (undo the undo run to redo it)")]
    AlreadyUndone(String),
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Ops that revert the ops `applied` of a finished run, newest first. Each one
/// is verified again when it executes, so files changed since the run are
/// skipped and reported, never overwritten.
pub(crate) fn undo_ops(journal: &Journal, applied: &[usize]) -> Vec<Op> {
    let seed = seed();
    applied
        .iter()
        .rev()
        .filter_map(|&i| journal.ops[i].undo(journal.results.get(&i).map(|c| &c.created), &format!("{seed}-u{i}")))
        .collect()
}

/// Lets the undo `ops` rename files that were replaced since the run, as many
/// editors do when they save: whatever file has the exact name goes back.
/// Copies and moves to another drive stay strict, since they delete files.
pub fn accept_replaced(fs: &dyn Fs, ops: &mut [Op]) -> io::Result<()> {
    let mut dirs = DirCache::new(fs);
    let mut replaced = Vec::new();
    for Track { ops: own, stays } in Renames::new(ops, |_| true).tracks() {
        let path = &stays[0].path;
        if let Op::Rename { id, .. } = &ops[own[0]]
            && id.kind == ItemKind::File
            && dirs.exact_exists(path)
            && let Some(found) = stat_opt(fs, path)?.filter(|f| f.kind.is_file() && !f.same_file(id))
        {
            replaced.push((own, found));
        }
    }
    for (own, found) in replaced {
        for i in own {
            if let Op::Rename { id, .. } = &mut ops[i] {
                *id = found.clone();
            }
        }
    }
    Ok(())
}

/// Copies and transfers that created their target just before a crash,
/// before the journal recorded it. A file at the target is adopted only
/// when the op had started (so its temp name was ours) **and** the file has
/// the source's size and modification time (copies keep both), and its content
/// while there is a source: the source of a move is deleted next. Anything else
/// at the target is foreign and left alone.
pub(crate) fn adoptions(fs: &dyn Fs, journal: &Journal) -> io::Result<Vec<(usize, Copied)>> {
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
            Some(s) => source_like(s) && (s.same_file(id) || s.same_across_mounts(id)) && fs.same_content(from, to)?,
            None => source_like(id),
        };
        let is_the_source = t.id.is_some() && t.id == id.id || src.is_none() && t.same_across_mounts(id);
        if t.kind.is_file() && matches_source && !is_the_source {
            out.push((i, Copied { created: t, source: src }));
        }
    }
    Ok(out)
}

/// Whether `found` at `path` is the file `known` of a copy or a move to another
/// drive. When only the device number differs, its content has to agree with
/// `twin`, the other file of the two, unless that one is gone.
fn is_still(fs: &dyn Fs, path: &Path, found: &Identity, known: &Identity, twin: &Path) -> io::Result<bool> {
    Ok(found.same_file(known)
        || found.same_across_mounts(known) && (stat_opt(fs, twin)?.is_none() || fs.same_content(path, twin)?))
}

/// What the disk says about an interrupted run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recovery {
    pub status: Vec<OpStatus>,
    /// Files that are at none of their places, each as its ops. The other files
    /// show whether these ops ran.
    pub missing: Vec<Vec<usize>>,
    /// Files that were moved back by hand after the interruption.
    pub moved_back: Vec<Vec<usize>>,
    /// Ops that may or may not have run. While there are any, the run can't be
    /// continued.
    pub undecided: Vec<usize>,
    pub obstacle: Option<Obstacle>,
}

/// Why it can't be told which ops of a run took place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Obstacle {
    /// Files are at none of their places, `all` of them or some. Often their
    /// drive is not connected.
    NotFound { files: usize, all: bool, folder: PathBuf },
    /// Files that look the same are at the places of each other.
    Alike { files: usize },
}

impl fmt::Display for Obstacle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Obstacle::NotFound { all: true, folder, .. } => {
                write!(f, "none of the files were found under {}", folder.display())
            }
            Obstacle::NotFound { files, folder, .. } => {
                write!(f, "{files} of the files were not found under {}", folder.display())
            }
            Obstacle::Alike { files } => {
                write!(f, "{files} of the files look the same, so it is not clear which of them were renamed")
            }
        }
    }
}

impl Recovery {
    /// Goes on without the files that stand in the way or are missing: what
    /// was still to be done with them is skipped.
    pub fn leave_out(mut self) -> Self {
        for i in self.undecided.drain(..).chain(self.missing.iter().flatten().copied()) {
            if self.status[i] == OpStatus::Pending {
                self.status[i] = OpStatus::Skipped;
            }
        }
        self.obstacle = None;
        self
    }

    pub fn done(&self) -> usize {
        self.status.iter().filter(|s| **s == OpStatus::Done).count()
    }
}

/// The numbers of applied ops that fit what was found: from the first to the
/// last of them.
#[derive(Debug, Clone, Copy)]
struct Cuts {
    first: usize,
    last: usize,
}

impl Cuts {
    /// Whether op `i` ran; `None` when the cuts disagree.
    fn ran(self, i: usize) -> Option<bool> {
        if i < self.first {
            Some(true)
        } else if i >= self.last {
            Some(false)
        } else {
            None
        }
    }
}

/// The cuts at which each of `tracks` would be where its file is now; none for
/// a file that is at none of its places.
fn find(fs: &dyn Fs, ops: &[Op], tracks: &[Track], dirs: &mut DirCache<'_>) -> io::Result<Vec<Vec<Cuts>>> {
    let mut all = Vec::with_capacity(tracks.len());
    for Track { ops: own, stays } in tracks {
        let Op::Rename { id, .. } = &ops[own[0]] else { continue };
        let mut found = Vec::new();
        for exists in [DirCache::exact_exists, DirCache::normalised_exists] {
            for stay in stays {
                if exists(dirs, &stay.path)
                    && stat_opt(fs, &stay.path)?.is_some_and(|f| recognised(fs, &stay.path, &f, id))
                {
                    found.push(Cuts { first: *stay.cuts.start(), last: *stay.cuts.end() });
                }
            }
            if !found.is_empty() {
                break;
            }
        }
        all.push(found);
    }
    Ok(all)
}

/// The cuts that `total` ops can have ended at, given the places of the files.
///
/// Ops run strictly in order, so a file that is only where op `i` or a later one
/// put it proves that everything before ran too. A file that would need an
/// earlier cut than that was moved by hand and has no say.
fn common_cuts(found: &[Vec<Cuts>], total: usize) -> (usize, Option<Cuts>) {
    let reached = found.iter().filter_map(|f| f.first()).map(|c| c.first).max().unwrap_or(0);
    let witnesses = found.iter().filter(|f| f.last().is_some_and(|c| c.last >= reached));
    // How many witnesses each cut has, as the changes from cut to cut.
    let mut changes = vec![0i64; total + 2];
    let mut count = 0;
    for cuts in witnesses {
        count += 1;
        for c in cuts {
            changes[c.first] += 1;
            changes[c.last + 1] -= 1;
        }
    }
    let mut sum = 0;
    let mut fitting = (0..=total).filter(|&k| {
        sum += changes[k];
        sum == count
    });
    let first = fitting.next();
    let last = fitting.last().or(first);
    (reached, first.zip(last).map(|(first, last)| Cuts { first, last }))
}

/// Works out which ops of an interrupted run actually happened, by looking at
/// the filesystem rather than trusting progress markers.
///
/// Every renamed file is looked for at all the places it has during the run.
/// Together they tell how many ops ran (apart from skipped and reverted ones,
/// which the journal records). Nothing is guessed: ops that the files leave
/// open are reported as undecided.
pub fn analyse(fs: &dyn Fs, journal: &Journal) -> io::Result<Recovery> {
    let n = journal.ops.len();
    let mut out = Recovery {
        status: vec![OpStatus::Pending; n],
        missing: Vec::new(),
        moved_back: Vec::new(),
        undecided: Vec::new(),
        obstacle: None,
    };
    if !journal.ready {
        return Ok(out);
    }
    for &i in journal.skipped.iter().filter(|&&i| i < n) {
        out.status[i] = OpStatus::Skipped;
    }
    for &i in journal.reverted.iter().filter(|&&i| i < n) {
        out.status[i] = OpStatus::Reverted;
    }
    let given_up = |i: usize| out.status[i] != OpStatus::Pending;
    // What was to start where an op that was given up leads did not run.
    let planned = Renames::new(&journal.ops, |_| true);
    let open: Vec<usize> = (0..n).filter(|&i| !given_up(i) && !planned.builds_on(i, given_up)).collect();
    let renames = Renames::new(&journal.ops, |i| open.binary_search(&i).is_ok());
    let tracks = renames.tracks();
    let mut dirs = DirCache::new(fs);
    let found = find(fs, &journal.ops, &tracks, &mut dirs)?;
    if found.iter().all(Vec::is_empty) && nothing_is_there(fs, &journal.ops, &open)? {
        let (files, folder) = whereabouts(&journal.ops, &tracks, &open);
        out.obstacle = Some(Obstacle::NotFound { files, all: true, folder });
        out.undecided = open;
        return Ok(out);
    }

    let (reached, common) = common_cuts(&found, n);
    let any = common.unwrap_or(Cuts { first: 0, last: n });
    let mut lost: Vec<&Path> = Vec::new();
    let mut alike = 0;
    for (track, found) in tracks.into_iter().zip(&found) {
        let own = found.first().zip(found.last()).map(|(a, b)| Cuts { first: a.first, last: b.last });
        let by_hand = own.is_some_and(|c| c.last < reached);
        let cuts = own.filter(|_| by_hand || common.is_none()).unwrap_or(any);
        if own.is_none() && put_back(fs, &journal.ops, &renames, &track, cuts.first, &mut dirs)? {
            track.ops.iter().for_each(|&i| out.status[i] = OpStatus::Reverted);
            out.moved_back.push(track.ops);
            continue;
        }
        let undecided = out.undecided.len();
        for &i in &track.ops {
            match cuts.ran(i) {
                Some(true) => out.status[i] = OpStatus::Done,
                Some(false) => {}
                None => out.undecided.push(i),
            }
        }
        match (own, out.undecided.len() > undecided) {
            (None, true) => lost.extend(journal.ops[track.ops[0]].ends().0.parent()),
            (None, false) => out.missing.push(track.ops),
            (Some(_), true) => alike += 1,
            (Some(_), false) if by_hand => out.moved_back.push(track.ops),
            (Some(_), false) => {}
        }
    }

    let adopted: BTreeMap<usize, Copied> = adoptions(fs, journal)?.into_iter().collect();
    let removed = journal.ops.iter().filter_map(|op| match op {
        Op::Rmdir { path } => Some(path.as_path()),
        _ => None,
    });
    let drives = Drives { fs, ops: &journal.ops, renames: &renames, cut: any.first, removed: removed.collect() };
    for i in open.into_iter().filter(|&i| !matches!(journal.ops[i], Op::Rename { .. })) {
        let created = journal.results.get(&i).or_else(|| adopted.get(&i)).map(|c| &c.created);
        match other_op_ran(&drives, i, any.ran(i), created, journal)? {
            Some(true) => out.status[i] = OpStatus::Done,
            Some(false) => {}
            None => {
                out.undecided.push(i);
                let (from, to) = journal.ops[i].ends();
                let gone = if matches!(journal.ops[i], Op::Transfer { .. }) { from } else { to.unwrap_or(from) };
                lost.extend(gone.parent());
            }
        }
    }
    if !lost.is_empty() {
        let files = lost.len();
        out.obstacle = Some(Obstacle::NotFound { files, all: false, folder: common_folder(lost.into_iter()) });
    } else if alike > 0 {
        out.obstacle = Some(Obstacle::Alike { files: alike });
    }
    Ok(out)
}

/// Whether an op that is no rename ran. Folders are made and removed in turn
/// with the renames, so `by_cut` decides, and what is on disk where the
/// renames leave it open. Copies and transfers have no say in the cut; each is
/// decided by its journal lines (`created` is the file it made) and what is on
/// disk. A rollback brings files back as new ones, so once it has begun a file
/// in its old place is a reverted op. `None` when the file is not there because
/// its drive isn't.
fn other_op_ran(
    drives: &Drives<'_>,
    i: usize,
    by_cut: Option<bool>,
    created: Option<&Identity>,
    journal: &Journal,
) -> io::Result<Option<bool>> {
    let fs = drives.fs;
    let rolled_back = journal.rolled_back;
    // Everything before a copy that began ran, whatever is on disk.
    let copies_began = !rolled_back && journal.started.last().is_some_and(|&last| last > i);
    Ok(match &drives.ops[i] {
        Op::Rename { .. } => Some(false),
        Op::Mkdir { path } => match by_cut {
            None => Some(copies_began || stat_opt(fs, path)?.is_some()),
            ran => ran,
        },
        Op::Rmdir { path } => match by_cut {
            None => Some(stat_opt(fs, path)?.is_none()),
            ran => ran,
        },
        // Its place may not even have its name yet.
        _ if by_cut == Some(false) && created.is_none() => Some(false),
        Op::Copy { from, to, id, .. } => match created {
            Some(copy) if stat_opt(fs, to)?.is_none() => drives.has_lost(i, (to, copy), (from, id))?.then_some(false),
            made => Some(made.is_some()),
        },
        Op::Transfer { from, to, id, .. } => match stat_opt(fs, from)? {
            Some(s) => Some(
                created.is_some() && !is_still(fs, from, &s, id, to)? && !(rolled_back && stat_opt(fs, to)?.is_none()),
            ),
            // A folder that the move emptied looks like that of a drive that is
            // not connected. If it is one, the file may be left there as well.
            None if drives.folder_of(i, from)?.is_none() => None,
            None => match created {
                Some(copy) if stat_opt(fs, to)?.is_none() => {
                    drives.has_lost(i, (to, copy), (from, id))?.then_some(true)
                }
                made => Some(made.is_some()),
            },
        },
        Op::Uncopy { from, to, created, id, .. } => match stat_opt(fs, to)? {
            Some(copy) => Some(!is_still(fs, to, &copy, created, from)? && !rolled_back),
            None => drives.has_lost(i, (to, created), (from, id))?.then_some(true),
        },
    })
}

/// Tells a file that is gone from one whose drive is not connected.
struct Drives<'a> {
    fs: &'a dyn Fs,
    ops: &'a [Op],
    renames: &'a Renames<'a>,
    /// At least this many ops ran.
    cut: usize,
    /// The folders that the ops take away. An earlier run made them, so they are
    /// on the drive and not where it is mounted.
    removed: HashSet<&'a Path>,
}

impl Drives<'_> {
    /// The nearest folder above `path` of after op `i` that the run left in
    /// place; `None` when that one is not there.
    fn folder_of(&self, i: usize, path: &Path) -> io::Result<Option<(PathBuf, Identity)>> {
        let path = self.renames.with_its_folders(path, i + 1, self.cut);
        for folder in path.ancestors().skip(1) {
            if let Some(found) = stat_opt(self.fs, folder)? {
                return Ok(Some((folder.to_path_buf(), found)));
            }
            if !self.removed.contains(folder) {
                break;
            }
        }
        Ok(None)
    }

    /// Whether the drive of `file` is there, although nothing is at `path`,
    /// where op `i` had it. A drive that isn't often leaves an empty folder.
    /// The original of a copy on the same drive tells the drive's number now.
    fn has_lost(
        &self,
        i: usize,
        (path, file): (&Path, &Identity),
        (original, id): (&Path, &Identity),
    ) -> io::Result<bool> {
        let Some((folder, found)) = self.folder_of(i, path)? else { return Ok(false) };
        let above = folder.parent().map(|p| stat_opt(self.fs, p)).transpose()?.flatten();
        let same_drive = |other: Identity| id.dev() == file.dev() && other.dev() == found.dev();
        Ok(found.dev() == file.dev()
            || stat_opt(self.fs, original)?.is_some_and(same_drive)
            || above.is_none_or(|above| above.dev() != found.dev())
            || self.removed.contains(folder.as_path())
            || !self.fs.read_dir(&folder)?.is_empty())
    }
}

/// Whether the ops `open` work on files, and none of those they copy, move to
/// another drive or delete is at either of its ends.
fn nothing_is_there(fs: &dyn Fs, ops: &[Op], open: &[usize]) -> io::Result<bool> {
    let mut files = false;
    for op in open.iter().map(|&i| &ops[i]).filter(|op| changes_a_file(op)) {
        files = true;
        if let Op::Copy { from, to, .. } | Op::Transfer { from, to, .. } | Op::Uncopy { from, to, .. } = op
            && (stat_opt(fs, from)?.is_some() || stat_opt(fs, to)?.is_some())
        {
            return Ok(false);
        }
    }
    Ok(files)
}

/// How many files the ops `open` work on, and the folder that holds them all.
fn whereabouts(ops: &[Op], tracks: &[Track], open: &[usize]) -> (usize, PathBuf) {
    let renamed = tracks.iter().map(|t| t.ops[0]);
    let others = open.iter().copied().filter(|&i| changes_a_file(&ops[i]) && !matches!(ops[i], Op::Rename { .. }));
    let first: Vec<usize> = renamed.chain(others).collect();
    (first.len(), common_folder(first.iter().filter_map(|&i| ops[i].ends().0.parent())))
}

/// Whether the file of `track` was given its first name back after a folder
/// above it had moved on: the ops still to run would not find it.
fn put_back(
    fs: &dyn Fs,
    ops: &[Op],
    renames: &Renames<'_>,
    track: &Track,
    cut: usize,
    dirs: &mut DirCache<'_>,
) -> io::Result<bool> {
    let first = track.ops[0];
    let Op::Rename { from, id, .. } = &ops[first] else { return Ok(false) };
    let path = renames.with_its_folders(from, first, cut);
    Ok(path != *from && dirs.exact_exists(&path) && stat_opt(fs, &path)?.is_some_and(|f| recognised(fs, &path, &f, id)))
}

/// The deepest folder that holds all of `folders`.
fn common_folder<'a>(folders: impl Iterator<Item = &'a Path>) -> PathBuf {
    let shared = |a: &'a Path, b: &'a Path| a.ancestors().find(|a| b.starts_with(a)).unwrap_or(a);
    folders.reduce(shared).unwrap_or(Path::new("")).to_path_buf()
}
