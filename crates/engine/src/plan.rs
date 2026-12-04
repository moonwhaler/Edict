//! Turns evaluated targets into a safe, ordered list of filesystem operations.
//!
//! - collisions are detected on case-folded, NFC-normalised keys wherever the
//!   target directory is (or may be) case-insensitive
//! - a target occupied by a file that itself moves away in the same plan is
//!   fine; chains are ordered so the occupant moves first, cycles and
//!   case-only renames go through a temporary name in the same directory
//! - missing target directories become explicit `Mkdir` ops (undoable)
//! - files are renamed first (under their old paths), then directories,
//!   deepest first

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::branding::TEMP_PREFIX;
use crate::fs::{CaseMode, Fs, Identity, probe_case, stat_opt};
use crate::model::ItemKind;
use crate::pathenc;
use crate::problem::Problem;

/// Input row for the planner.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub source: PathBuf,
    pub kind: ItemKind,
    pub target: Result<PathBuf, Vec<Problem>>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum RowStatus {
    Unchanged,
    Ok,
    Problems { problems: Vec<Problem> },
}

#[derive(Debug, Clone, Serialize)]
pub struct Row {
    #[serde(with = "pathenc")]
    pub source: PathBuf,
    #[serde(with = "pathenc::opt")]
    pub target: Option<PathBuf>,
    /// Where the item ends up after all ops, including renames of parent folders.
    #[serde(with = "pathenc::opt")]
    pub final_path: Option<PathBuf>,
    #[serde(flatten)]
    pub status: RowStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    Rename {
        #[serde(with = "pathenc")]
        from: PathBuf,
        #[serde(with = "pathenc")]
        to: PathBuf,
        id: Identity,
    },
    Mkdir {
        #[serde(with = "pathenc")]
        path: PathBuf,
    },
    Rmdir {
        #[serde(with = "pathenc")]
        path: PathBuf,
    },
}

impl Op {
    pub fn inverse(&self) -> Op {
        match self {
            Op::Rename { from, to, id } => Op::Rename { from: to.clone(), to: from.clone(), id: id.clone() },
            Op::Mkdir { path } => Op::Rmdir { path: path.clone() },
            Op::Rmdir { path } => Op::Mkdir { path: path.clone() },
        }
    }

    pub fn identity(&self) -> Option<&Identity> {
        match self {
            Op::Rename { id, .. } => Some(id),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Plan {
    pub rows: Vec<Row>,
    pub ops: Vec<Op>,
}

impl Plan {
    pub fn problem_count(&self) -> usize {
        self.rows.iter().filter(|r| matches!(r.status, RowStatus::Problems { .. })).count()
    }

    pub fn change_count(&self) -> usize {
        self.rows.iter().filter(|r| r.status == RowStatus::Ok).count()
    }

    pub fn is_clean(&self) -> bool {
        self.problem_count() == 0
    }
}

/// Case mode of a directory, probing its nearest existing ancestor.
fn dir_mode(fs: &dyn Fs, dir: &Path) -> CaseMode {
    let mut probe = dir;
    loop {
        match stat_opt(fs, probe) {
            Ok(Some(id)) if id.kind == ItemKind::Dir => return probe_case(fs, probe),
            Ok(None) => match probe.parent() {
                Some(p) => probe = p,
                None => return CaseMode::Insensitive,
            },
            _ => return CaseMode::Insensitive,
        }
    }
}

/// Case-folding keys. Each distinct directory is probed once, in parallel.
struct Keys<'a> {
    fs: &'a dyn Fs,
    /// Keyed by the raw bytes of the directory path (cheaper to hash than `Path`).
    modes: HashMap<std::ffi::OsString, CaseMode>,
}

impl<'a> Keys<'a> {
    fn probe<'p>(fs: &'a dyn Fs, dirs: impl Iterator<Item = &'p Path>) -> Self {
        // Items usually share parents: skip runs of the same directory cheaply.
        let mut distinct: HashSet<&std::ffi::OsStr> = HashSet::new();
        let mut last: Option<&std::ffi::OsStr> = None;
        for d in dirs {
            let d = d.as_os_str();
            if last != Some(d) {
                distinct.insert(d);
                last = Some(d);
            }
        }
        let list: Vec<&std::ffi::OsStr> = distinct.into_iter().collect();
        let modes: HashMap<std::ffi::OsString, CaseMode> =
            list.par_iter().map(|d| (d.to_os_string(), dir_mode(fs, Path::new(d)))).collect();
        Self { fs, modes }
    }

    fn key(&self, path: &Path) -> String {
        let mode = match path.parent() {
            Some(p) => self.modes.get(p.as_os_str()).copied().unwrap_or_else(|| dir_mode(self.fs, p)),
            None => CaseMode::Insensitive,
        };
        let Some(text) = path.to_str() else {
            // Not Unicode: exact bytes, never merged with anything else.
            return format!("\0{path:?}");
        };
        // Always NFC: conservatively assume a normalising filesystem.
        let nfc: String = text.nfc().collect();
        match mode {
            CaseMode::Sensitive => nfc,
            CaseMode::Insensitive => nfc.to_lowercase(),
        }
    }
}

struct Temps<'a> {
    fs: &'a dyn Fs,
    seed: String,
    n: usize,
    used: HashSet<PathBuf>,
}

impl Temps<'_> {
    fn next(&mut self, near: &Path) -> PathBuf {
        let dir = near.parent().unwrap_or(Path::new(""));
        loop {
            self.n += 1;
            let p = dir.join(format!("{TEMP_PREFIX}{}-{}", self.seed, self.n));
            if !self.used.contains(&p) && matches!(stat_opt(self.fs, &p), Ok(None)) {
                self.used.insert(p.clone());
                return p;
            }
        }
    }
}

fn seed() -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
    format!("{:x}{:x}", std::process::id() & 0xffff, nanos)
}

/// What is at a target path.
enum Probe {
    Exists(Identity),
    /// Free; `dirs` are the missing parent folders (outermost first).
    Free {
        dirs: Vec<PathBuf>,
        problem: Option<Problem>,
    },
    Failed(Problem),
}

fn probe_target(fs: &dyn Fs, target: &Path, source: &Identity) -> Probe {
    match stat_opt(fs, target) {
        Ok(Some(id)) => Probe::Exists(id),
        Err(e) => Probe::Failed(Problem::io(&e)),
        Ok(None) => {
            let mut dirs = Vec::new();
            let mut problem = None;
            let mut p = target.parent();
            while let Some(dir) = p {
                match stat_opt(fs, dir) {
                    Ok(Some(did)) => {
                        if did.kind != ItemKind::Dir {
                            problem = Some(Problem::ParentIsFile);
                        } else if let (Some(a), Some(b)) = (did.dev(), source.dev())
                            && a != b
                        {
                            problem = Some(Problem::OtherDevice);
                        }
                        break;
                    }
                    Ok(None) => {
                        dirs.push(dir.to_path_buf());
                        p = dir.parent();
                    }
                    Err(e) => {
                        problem = Some(Problem::io(&e));
                        break;
                    }
                }
            }
            dirs.reverse();
            Probe::Free { dirs, problem }
        }
    }
}

/// Builds the plan. Rows keep the order of `cands`. All filesystem reads run
/// in parallel; conflict resolution and ordering are sequential.
pub fn build(fs: &dyn Fs, cands: &[Candidate]) -> Plan {
    match build_cancellable(fs, cands, &AtomicBool::new(false)) {
        Some(p) => p,
        None => unreachable!("not cancelled"),
    }
}

/// [`build`] that stops early, returning `None`, once `cancel` is set.
pub fn build_cancellable(fs: &dyn Fs, cands: &[Candidate], cancel: &AtomicBool) -> Option<Plan> {
    let cancelled = || cancel.load(AtomicOrdering::Relaxed);
    let n = cands.len();
    let src_id: Vec<Option<Identity>>;
    let mut problems: Vec<Vec<Problem>> = vec![Vec::new(); n];
    let mut unchanged = vec![false; n];
    {
        let stats: Vec<std::io::Result<Option<Identity>>> =
            cands.par_iter().map(|c| if cancelled() { Ok(None) } else { stat_opt(fs, &c.source) }).collect();
        let mut ids = Vec::with_capacity(n);
        for (i, (c, st)) in cands.iter().zip(stats).enumerate() {
            match &c.target {
                Err(p) => problems[i].extend(p.iter().cloned()),
                Ok(t) => unchanged[i] = *t == c.source,
            }
            match st {
                Ok(Some(id)) => ids.push(Some(id)),
                Ok(None) => {
                    problems[i].push(Problem::SourceMissing);
                    ids.push(None);
                }
                Err(e) => {
                    problems[i].push(Problem::io(&e));
                    ids.push(None);
                }
            }
        }
        src_id = ids;
    }
    if cancelled() {
        return None;
    }
    let target = |i: usize| cands[i].target.as_ref().ok();
    let active: Vec<usize> = (0..n).filter(|&i| !unchanged[i] && problems[i].is_empty()).collect();

    let keys = Keys::probe(
        fs,
        active
            .iter()
            .filter_map(|&i| target(i).and_then(|t| t.parent()))
            .chain(active.iter().filter_map(|&i| cands[i].source.parent())),
    );
    let target_keys: Vec<String> =
        active.par_iter().map(|&i| target(i).map(|t| keys.key(t)).unwrap_or_default()).collect();
    if cancelled() {
        return None;
    }
    let mut tkey: Vec<String> = vec![String::new(); n];
    for (&i, k) in active.iter().zip(target_keys) {
        tkey[i] = k;
    }

    // Duplicate targets: sort by key, then look at runs of equal keys.
    let mut sorted = active.clone();
    sorted.par_sort_unstable_by(|&a, &b| tkey[a].cmp(&tkey[b]));
    for run in sorted.chunk_by(|&a, &b| tkey[a] == tkey[b]).filter(|r| r.len() > 1) {
        for &i in run {
            let mut with: Vec<usize> = run.iter().copied().filter(|&j| j != i).collect();
            with.sort_unstable();
            problems[i].push(Problem::DuplicateTarget { with });
        }
    }

    // Occupied targets, parents, devices (filesystem reads in parallel).
    let to_probe: Vec<usize> = active.iter().copied().filter(|&i| problems[i].is_empty()).collect();
    let probes: Vec<Option<Probe>> = to_probe
        .par_iter()
        .map(|&i| match (target(i), src_id[i].as_ref()) {
            (Some(t), Some(sid)) if !cancelled() => Some(probe_target(fs, t, sid)),
            _ => None,
        })
        .collect();
    if cancelled() {
        return None;
    }
    // Sources by key, only needed when some target is occupied.
    let by_source: HashMap<String, usize> = if probes.iter().any(|p| matches!(p, Some(Probe::Exists(_)))) {
        active.par_iter().map(|&i| (keys.key(&cands[i].source), i)).collect()
    } else {
        HashMap::new()
    };
    let mut needs_temp = vec![false; n];
    let mut blocker: Vec<Option<usize>> = vec![None; n];
    let mut mkdirs: Vec<Vec<PathBuf>> = vec![Vec::new(); n];
    for (&i, probe) in to_probe.iter().zip(probes) {
        let (Some(probe), Some(sid)) = (probe, src_id[i].as_ref()) else { continue };
        match probe {
            Probe::Exists(tid) => {
                if sid.same_file(&tid) {
                    // Same file under another spelling (case or normalisation only).
                    needs_temp[i] = true;
                } else if let Some(&j) = by_source.get(&tkey[i])
                    && j != i
                    && cands[j].kind == cands[i].kind
                    && src_id[j].as_ref().is_some_and(|s| s.same_file(&tid))
                {
                    blocker[i] = Some(j);
                } else {
                    problems[i].push(Problem::TargetExists);
                }
            }
            Probe::Free { dirs, problem } => {
                if let Some(p) = problem {
                    problems[i].push(p);
                }
                mkdirs[i] = dirs;
            }
            Probe::Failed(p) => problems[i].push(p),
        }
    }

    // A target may not be a directory that the plan itself creates.
    let mkdir_keys: HashSet<String> = active
        .iter()
        .filter(|&&i| problems[i].is_empty())
        .flat_map(|&i| mkdirs[i].iter())
        .map(|d| keys.key(d))
        .collect();
    if !mkdir_keys.is_empty() {
        for &i in &active {
            if problems[i].is_empty() && mkdir_keys.contains(&tkey[i]) {
                problems[i].push(Problem::TargetExists);
            }
        }
    }

    // A row whose occupant can no longer move is blocked too (fixpoint).
    loop {
        let mut changed = false;
        for &i in &active {
            if problems[i].is_empty()
                && let Some(j) = blocker[i]
                && !problems[j].is_empty()
            {
                problems[i].push(Problem::TargetExists);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    let ok: Vec<bool> = (0..n).map(|i| !unchanged[i] && problems[i].is_empty()).collect();
    let mut temps = Temps { fs, seed: seed(), n: 0, used: HashSet::new() };
    let mut ops = Vec::new();

    // Directories to create, parents first, deduplicated by key.
    let mut seen = HashSet::new();
    let mut dirs: Vec<PathBuf> = (0..n).filter(|&i| ok[i]).flat_map(|i| mkdirs[i].clone()).collect();
    dirs.sort_by_key(|d| d.components().count());
    for d in dirs {
        if seen.insert(keys.key(&d)) {
            ops.push(Op::Mkdir { path: d });
        }
    }

    let files: Vec<usize> = (0..n).filter(|&i| ok[i] && cands[i].kind == ItemKind::File).collect();
    let mut dir_rows: Vec<usize> = (0..n).filter(|&i| ok[i] && cands[i].kind == ItemKind::Dir).collect();
    dir_rows.sort_by_key(|&i| std::cmp::Reverse(cands[i].source.components().count()));

    // Temporary names only arise for cycles and case-only renames; they must
    // not collide with any planned target.
    if needs_temp.iter().any(|t| *t) || blocker.iter().any(Option::is_some) {
        temps.used = (0..n).filter_map(|i| target(i).cloned()).collect();
    }
    let mut order = Order {
        cands,
        src_id: &src_id,
        blocker: &blocker,
        needs_temp: &needs_temp,
        done: vec![false; n],
        on_path: vec![false; n],
        temp_of: HashMap::new(),
    };
    for group in [files, dir_rows] {
        for start in group {
            order.emit_chain(start, &mut temps, &mut ops);
        }
    }

    // Final locations, following later renames of parent folders.
    let dir_moves: Vec<(PathBuf, PathBuf)> = ops
        .iter()
        .filter_map(|op| match op {
            Op::Rename { from, to, id } if id.kind == ItemKind::Dir => Some((from.clone(), to.clone())),
            _ => None,
        })
        .collect();
    let rows = (0..n)
        .map(|i| {
            let c = &cands[i];
            let status = if !problems[i].is_empty() {
                let mut p = problems[i].clone();
                p.dedup();
                RowStatus::Problems { problems: p }
            } else if unchanged[i] {
                RowStatus::Unchanged
            } else {
                RowStatus::Ok
            };
            let final_path = (status == RowStatus::Ok).then(|| {
                let mut p = target(i).cloned().unwrap_or_default();
                for (from, to) in &dir_moves {
                    if p != *to
                        && let Ok(rest) = p.strip_prefix(from)
                    {
                        p = to.join(rest);
                    }
                }
                p
            });
            Row { source: c.source.clone(), target: target(i).cloned(), final_path, status }
        })
        .collect();
    Some(Plan { rows, ops })
}

struct Order<'a> {
    cands: &'a [Candidate],
    src_id: &'a [Option<Identity>],
    blocker: &'a [Option<usize>],
    needs_temp: &'a [bool],
    done: Vec<bool>,
    on_path: Vec<bool>,
    temp_of: HashMap<usize, PathBuf>,
}

impl Order<'_> {
    /// Emits `start` after everything occupying its target, iteratively
    /// (chains can be 100k long), breaking cycles with a temporary name.
    fn emit_chain(&mut self, start: usize, temps: &mut Temps<'_>, ops: &mut Vec<Op>) {
        if self.done[start] {
            return;
        }
        let mut path = vec![start];
        self.on_path[start] = true;
        let mut cur = start;
        while let Some(m) = self.blocker[cur] {
            if self.done[m] {
                break;
            }
            if self.on_path[m] {
                let from = self.cands[m].source.clone();
                let tmp = temps.next(&from);
                ops.push(Op::Rename { from: from.clone(), to: tmp.clone(), id: self.id(m) });
                self.temp_of.insert(m, tmp);
                break;
            }
            path.push(m);
            self.on_path[m] = true;
            cur = m;
        }
        for &k in path.iter().rev() {
            self.emit(k, temps, ops);
            self.done[k] = true;
            self.on_path[k] = false;
        }
    }

    fn id(&self, i: usize) -> Identity {
        self.src_id[i].clone().unwrap_or(Identity { id: None, kind: self.cands[i].kind, len: 0, mtime_ns: None })
    }

    fn emit(&mut self, k: usize, temps: &mut Temps<'_>, ops: &mut Vec<Op>) {
        let source = &self.cands[k].source;
        let Ok(target) = &self.cands[k].target else { return };
        let from = self.temp_of.remove(&k).unwrap_or_else(|| source.clone());
        if self.needs_temp[k] {
            let tmp = temps.next(source);
            ops.push(Op::Rename { from, to: tmp.clone(), id: self.id(k) });
            ops.push(Op::Rename { from: tmp, to: target.clone(), id: self.id(k) });
        } else {
            ops.push(Op::Rename { from, to: target.clone(), id: self.id(k) });
        }
    }
}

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

/// Plans with a conflict policy applied. Returns the plan and the indices of
/// rows the policy changed (skipped or suffixed), sorted.
pub fn build_with_policy(fs: &dyn Fs, cands: &[Candidate], policy: ConflictPolicy) -> (Plan, Vec<usize>) {
    match build_with_policy_cancellable(fs, cands, policy, &AtomicBool::new(false)) {
        Some(r) => r,
        None => unreachable!("not cancelled"),
    }
}

/// [`build_with_policy`] that stops early, returning `None`, once `cancel` is set.
pub fn build_with_policy_cancellable(
    fs: &dyn Fs,
    cands: &[Candidate],
    policy: ConflictPolicy,
    cancel: &AtomicBool,
) -> Option<(Plan, Vec<usize>)> {
    let mut work: Vec<Candidate> = cands.to_vec();
    let mut changed: HashSet<usize> = HashSet::new();
    let mut suffix = vec![1usize; cands.len()];
    for _round in 0..64 {
        let plan = build_cancellable(fs, &work, cancel)?;
        let problem_rows: Vec<usize> = plan
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| matches!(r.status, RowStatus::Problems { .. }))
            .map(|(i, _)| i)
            .collect();
        if problem_rows.is_empty() || policy == ConflictPolicy::Fail {
            return Some((plan, sorted(changed)));
        }
        let mut progressed = false;
        for &i in &problem_rows {
            let RowStatus::Problems { problems } = &plan.rows[i].status else { continue };
            match policy {
                ConflictPolicy::Skip => {
                    work[i].target = Ok(work[i].source.clone());
                    changed.insert(i);
                    progressed = true;
                }
                ConflictPolicy::Suffix if problems.iter().all(Problem::is_conflict) => {
                    // In a duplicate group the first row keeps its name.
                    let first_of_group = problems.iter().all(|p| match p {
                        Problem::DuplicateTarget { with } => with.iter().all(|&j| j > i),
                        _ => false,
                    });
                    if first_of_group {
                        continue;
                    }
                    let Ok(base) = &cands[i].target else { continue };
                    suffix[i] += 1;
                    work[i].target = Ok(with_suffix(base, suffix[i], cands[i].kind));
                    changed.insert(i);
                    progressed = true;
                }
                _ => {}
            }
        }
        if !progressed {
            return Some((plan, sorted(changed)));
        }
    }
    Some((build_cancellable(fs, &work, cancel)?, sorted(changed)))
}

fn sorted(set: HashSet<usize>) -> Vec<usize> {
    let mut v: Vec<usize> = set.into_iter().collect();
    v.sort_unstable();
    v
}

fn with_suffix(path: &Path, k: usize, kind: ItemKind) -> PathBuf {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return path.to_path_buf() };
    let (stem, ext) = crate::model::split_name(name, kind);
    let name = match ext {
        Some(e) => format!("{stem} ({k}).{e}"),
        None => format!("{stem} ({k})"),
    };
    path.with_file_name(name)
}
