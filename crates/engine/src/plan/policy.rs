//! What happens to the rows that can't be renamed: they stop the run, stay
//! behind or get another name.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use super::{Action, Candidate, Plan, RowStatus, build_cancellable};
use crate::companions::companion_target;
use crate::fs::{Fs, stat_opt};
use crate::problem::Problem;

/// How rows with conflicts are handled before a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConflictPolicy {
    /// Keep every problem row; the plan is only runnable when clean.
    #[default]
    Fail,
    /// Leave problem rows untouched and re-plan the rest.
    Skip,
    /// Append " (2)", " (3)", ... to conflicting targets; other problems fail.
    Suffix,
}

/// A row that stays or gets another name can be in the way of the next one:
/// the plan is made again until nothing changes, at most this many times.
const ROUNDS: usize = 64;

/// Plans with a conflict policy applied. Returns the plan and the indices of
/// rows the policy changed (skipped or suffixed), sorted.
pub fn build_with_policy(fs: &dyn Fs, cands: &[Candidate], policy: ConflictPolicy) -> (Plan, Vec<usize>) {
    match Draft::build(fs, cands.to_vec(), policy, &AtomicBool::new(false)) {
        Some(draft) => (Arc::unwrap_or_clone(draft.plan), draft.adjusted),
        None => unreachable!("not cancelled"),
    }
}

/// What to show of a batch, and what may run of it.
pub struct Proposal {
    /// Every row, with its problems.
    pub plan: Arc<Plan>,
    /// Rows the policy changed (sorted).
    pub adjusted: Vec<usize>,
    /// `plan` when nothing is wrong with it, else one that leaves out the rows
    /// with a problem and gives all others the names they have in `plan`.
    /// None when there is nothing to do.
    pub runnable: Option<Arc<Plan>>,
}

/// [`build_with_policy`] for a preview. Returns `None` once `cancel` is set.
pub fn propose(fs: &dyn Fs, cands: Vec<Candidate>, policy: ConflictPolicy, cancel: &AtomicBool) -> Option<Proposal> {
    let mut draft = Draft::build(fs, cands, policy, cancel)?;
    let (plan, adjusted) = (draft.plan.clone(), std::mem::take(&mut draft.adjusted));
    draft.leave_out_problems(fs, cancel)?;
    let runs = draft.plan.is_clean() && !draft.plan.ops.is_empty();
    Some(Proposal { plan, adjusted, runnable: runs.then_some(draft.plan) })
}

/// A plan, and the candidates it was made of.
struct Draft {
    cands: Vec<Candidate>,
    plan: Arc<Plan>,
    /// Rows changed since the start (sorted once built).
    adjusted: Vec<usize>,
}

impl Draft {
    fn build(fs: &dyn Fs, cands: Vec<Candidate>, policy: ConflictPolicy, cancel: &AtomicBool) -> Option<Self> {
        let plan = Arc::new(build_cancellable(fs, &cands, cancel)?);
        let mut draft = Self { cands, plan, adjusted: Vec::new() };
        match policy {
            ConflictPolicy::Fail => {}
            ConflictPolicy::Skip => draft.leave_out_problems(fs, cancel)?,
            ConflictPolicy::Suffix => draft.add_numbers(fs, cancel)?,
        }
        draft.adjusted.sort_unstable();
        draft.adjusted.dedup();
        Some(draft)
    }

    /// Leaves the rows with a problem where they are. A companion group goes
    /// as a whole: a problem of one row is one of all its rows.
    fn leave_out_problems(&mut self, fs: &dyn Fs, cancel: &AtomicBool) -> Option<()> {
        for _round in 0..ROUNDS {
            let before = self.adjusted.len();
            for (i, row) in self.plan.rows.iter().enumerate() {
                if matches!(row.status, RowStatus::Problems { .. }) && self.cands[i].leave_out() {
                    self.adjusted.push(i);
                }
            }
            if self.adjusted.len() == before {
                break;
            }
            self.plan = Arc::new(build_cancellable(fs, &self.cands, cancel)?);
        }
        Some(())
    }

    /// Gives rows that clash a number behind their name.
    fn add_numbers(&mut self, fs: &dyn Fs, cancel: &AtomicBool) -> Option<()> {
        if self.plan.is_clean() {
            return Some(());
        }
        let wanted = self.cands.clone();
        let mut members: HashMap<u32, Vec<usize>> = HashMap::new();
        for (j, c) in wanted.iter().enumerate() {
            if let Some(g) = c.group {
                members.entry(g.id).or_default().push(j);
            }
        }
        let vacated: HashSet<&Path> =
            wanted.iter().filter(|c| c.action != Action::Copy).map(|c| c.source.as_path()).collect();
        let occupied = |p: &Path| !vacated.contains(p) && matches!(stat_opt(fs, p), Ok(Some(_)));
        // The last number given out, per wanted target.
        let mut numbers: HashMap<PathBuf, usize> = HashMap::new();
        for _round in 0..ROUNDS {
            let mut taken: HashSet<PathBuf> =
                self.cands.iter().filter_map(|c| c.target.as_ref().ok().cloned()).collect();
            let mut numbered: HashSet<usize> = HashSet::new();
            for (i, row) in self.plan.rows.iter().enumerate() {
                let RowStatus::Problems { problems } = &row.status else { continue };
                if !problems.iter().all(Problem::is_conflict) {
                    continue;
                }
                // Of several rows with one target the first keeps its name.
                let first = problems.iter().all(|p| match p {
                    Problem::DuplicateTarget { first, .. } => *first == i,
                    _ => false,
                });
                if first && self.cands[i].target.as_ref().is_ok_and(|t| !occupied(t)) {
                    continue;
                }
                // In a companion group the primary takes the number and
                // the companions follow, so their names keep matching.
                let p = wanted[i].group.map_or(i, |g| g.id as usize);
                if numbered.contains(&p) {
                    continue;
                }
                let (Ok(base), Some(stem)) = (&wanted[p].target, wanted[p].target_stem()) else { continue };
                let k = numbers.entry(base.clone()).or_insert(1);
                let (new_stem, new_target) = loop {
                    *k += 1;
                    let s = format!("{stem} ({k})");
                    let t = with_stem(base, &stem, &s);
                    if !taken.contains(&t) && !occupied(&t) {
                        break (s, t);
                    }
                };
                numbered.insert(p);
                taken.insert(new_target.clone());
                for &j in wanted[i].group.and_then(|g| members.get(&g.id)).into_iter().flatten().filter(|&&j| j != p) {
                    let Some(group) = wanted[j].group else { continue };
                    let (primary, own) = (&wanted[p].source, &wanted[j].source);
                    self.cands[j].target = Ok(companion_target(primary, &new_target, &new_stem, group.role, own));
                    self.adjusted.push(j);
                }
                self.cands[p].target = Ok(new_target);
                self.adjusted.push(p);
            }
            if numbered.is_empty() {
                break;
            }
            self.plan = Arc::new(build_cancellable(fs, &self.cands, cancel)?);
        }
        Some(())
    }
}

/// `path` with `stem` at the start of its name replaced.
fn with_stem(path: &Path, stem: &str, new_stem: &str) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!("{new_stem}{}", &name[stem.len()..]))
}
