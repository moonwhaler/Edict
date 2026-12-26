//! Symlinks that a plan would cut off from their target.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use rayon::prelude::*;

use crate::fs::Fs;
use crate::plan::{Op, Plan, Row, RowStatus};
use crate::tracks::Renames;

/// The rows that take a working relative link to a folder from where it leads
/// elsewhere or nowhere, sorted. A link whose target goes along is fine.
pub fn broken_links(fs: &dyn Fs, plan: &Plan) -> Vec<usize> {
    let mut leaving: Vec<(usize, PathBuf, PathBuf)> = plan
        .rows
        .par_iter()
        .enumerate()
        .filter_map(|(i, row)| {
            let (before, after) = targets(fs, row)?;
            Some((i, before, after))
        })
        .collect();
    if leaving.is_empty() {
        return Vec::new();
    }
    let renames = Renames::new(&plan.ops, |_| true);
    let copies: HashMap<&Path, &Path> = plan
        .ops
        .iter()
        .filter_map(|op| match op {
            Op::Copy { from, to, .. } | Op::Transfer { from, to, .. } => Some((from.as_path(), to.as_path())),
            _ => None,
        })
        .collect();
    leaving.retain(|(_, before, after)| {
        renames.at_the_end(before, 0) != *after && copies.get(before.as_path()) != Some(&after.as_path())
    });
    leaving.into_iter().map(|(i, ..)| i).collect()
}

/// Where the relative link of `row` leads now, and where from its new folder.
fn targets(fs: &dyn Fs, row: &Row) -> Option<(PathBuf, PathBuf)> {
    let to = row.final_path.as_ref().filter(|_| row.status == RowStatus::Ok)?.parent()?;
    let from = row.source.parent().filter(|from| *from != to)?;
    let target = fs.link_target(&row.source).filter(|t| t.is_relative())?;
    let before = resolved(&from.join(&target));
    fs.stat(&before).ok()?;
    Some((before, resolved(&to.join(&target))))
}

/// `path` without `.` and `..`.
fn resolved(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}
