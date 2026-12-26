//! Where the files of a run are after each of its operations.
//!
//! An op names the paths that hold when its turn comes. Later renames move the
//! file on, or a folder it is in; earlier ones brought it there. After `k` ops
//! (a *cut* at `k`) each file has exactly one place.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use crate::plan::Op;

/// The renames of an op list, by the paths they start and end at.
pub(crate) struct Renames<'a> {
    ops: &'a [Op],
    leaving: HashMap<&'a OsStr, Vec<usize>>,
    arriving: HashMap<&'a OsStr, Vec<usize>>,
}

/// One file or folder through all the ops.
pub(crate) struct Track {
    /// The renames of the file itself, in order.
    pub ops: Vec<usize>,
    /// Its places, in order. Their cuts cover `0..=ops.len()`.
    pub stays: Vec<Stay>,
}

pub(crate) struct Stay {
    pub cuts: RangeInclusive<usize>,
    pub path: PathBuf,
}

fn ends(op: &Op) -> Option<(&Path, &Path)> {
    match op {
        Op::Rename { from, to, .. } => Some((from, to)),
        _ => None,
    }
}

/// `path` after a rename of it, or of a folder it is in.
fn moved(path: &Path, from: &Path, to: &Path) -> PathBuf {
    match path.strip_prefix(from) {
        Ok(rest) if !rest.as_os_str().is_empty() => to.join(rest),
        _ => to.to_path_buf(),
    }
}

impl<'a> Renames<'a> {
    /// The renames for which `counts` holds; the others are taken as never run.
    pub fn new(ops: &'a [Op], counts: impl Fn(usize) -> bool) -> Self {
        let mut leaving: HashMap<&OsStr, Vec<usize>> = HashMap::new();
        let mut arriving: HashMap<&OsStr, Vec<usize>> = HashMap::new();
        for (i, op) in ops.iter().enumerate().filter(|(i, _)| counts(*i)) {
            if let Some((from, to)) = ends(op) {
                leaving.entry(from.as_os_str()).or_default().push(i);
                arriving.entry(to.as_os_str()).or_default().push(i);
            }
        }
        Self { ops, leaving, arriving }
    }

    /// The first op from `start` on that moves what is at one of `paths`.
    fn next<'p>(&self, paths: impl Iterator<Item = &'p Path>, start: usize) -> Option<usize> {
        paths
            .filter_map(|p| self.leaving.get(p.as_os_str()))
            .filter_map(|ops| ops.get(ops.partition_point(|&i| i < start)))
            .min()
            .copied()
    }

    /// The last op before `end` that brought something to `path` or a folder
    /// it is in.
    fn previous(&self, path: &Path, end: usize) -> Option<usize> {
        path.ancestors()
            .filter_map(|p| self.arriving.get(p.as_os_str()))
            .filter_map(|ops| ops.partition_point(|&i| i < end).checked_sub(1).map(|k| ops[k]))
            .max()
    }

    /// Whether op `i` starts at a place that one of the ops `given_up` was to
    /// lead to, for its file or a folder above.
    pub fn builds_on(&self, i: usize, given_up: impl Fn(usize) -> bool) -> bool {
        let Some((from, _)) = ends(&self.ops[i]) else { return false };
        let (mut path, mut end) = (from.to_path_buf(), i);
        while let Some(k) = self.previous(&path, end)
            && let Some((from, to)) = ends(&self.ops[k])
        {
            if given_up(k) {
                return true;
            }
            path = moved(&path, to, from);
            end = k;
        }
        false
    }

    /// Where what is at `path` after `cut` ops ends up.
    pub fn at_the_end(&self, path: &Path, cut: usize) -> PathBuf {
        let mut path = path.to_path_buf();
        let mut cut = cut;
        while let Some(i) = self.next(path.ancestors(), cut)
            && let Some((from, to)) = ends(&self.ops[i])
        {
            path = moved(&path, from, to);
            cut = i + 1;
        }
        path
    }

    /// The name `path` of after `cut` ops once the folders above it moved on,
    /// up to the cut `end`.
    pub fn with_its_folders(&self, path: &Path, cut: usize, end: usize) -> PathBuf {
        let mut path = path.to_path_buf();
        let mut cut = cut;
        while let Some(i) = self.next(path.ancestors().skip(1), cut).filter(|&i| i < end)
            && let Some((from, to)) = ends(&self.ops[i])
        {
            path = moved(&path, from, to);
            cut = i + 1;
        }
        path
    }

    /// Every renamed file, in the order of their first ops.
    pub fn tracks(&self) -> Vec<Track> {
        let mut firsts: Vec<usize> = self.leaving.values().flatten().copied().collect();
        firsts.sort_unstable();
        let mut seen = vec![false; self.ops.len()];
        let mut tracks = Vec::new();
        for i in firsts {
            if !std::mem::replace(&mut seen[i], true)
                && let Some((from, _)) = ends(&self.ops[i])
            {
                let track = self.track(from, i);
                track.ops.iter().for_each(|&j| seen[j] = true);
                tracks.push(track);
            }
        }
        tracks
    }

    /// The file whose first own rename is op `first`, from `source`.
    fn track(&self, source: &Path, first: usize) -> Track {
        let mut stays = Vec::new();
        let (mut path, mut last) = (source.to_path_buf(), first);
        while let Some(i) = self.previous(&path, last)
            && let Some((from, to)) = ends(&self.ops[i])
        {
            let before = moved(&path, to, from);
            stays.push(Stay { cuts: i + 1..=last, path: std::mem::replace(&mut path, before) });
            last = i;
        }
        stays.push(Stay { cuts: 0..=last, path });
        stays.reverse();

        let mut ops = Vec::new();
        let mut path = source.to_path_buf();
        let mut cut = first;
        while let Some(i) = self.next(path.ancestors(), cut)
            && let Some((from, to)) = ends(&self.ops[i])
        {
            // The place before the first op is already the last of `stays`.
            if let Some(stay) = stays.last_mut() {
                stay.cuts = *stay.cuts.start()..=i;
            }
            if path == from {
                ops.push(i);
            }
            path = moved(&path, from, to);
            cut = i + 1;
            stays.push(Stay { cuts: cut..=self.ops.len(), path: path.clone() });
        }
        Track { ops, stays }
    }
}
