//! Turns evaluated targets into a safe, ordered list of filesystem operations.
//!
//! - collisions are detected on case-folded, NFC-normalised keys wherever the
//!   target directory is (or may be) case-insensitive
//! - a target occupied by a file that itself moves away in the same plan is
//!   fine for renames on one drive; chains are ordered so the occupant moves
//!   first, cycles and case-only renames go through a temporary name in the
//!   same directory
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
use crate::fs::{CaseMode, DirCache, Fs, Identity, probe_case, stat_opt};
use crate::model::{ItemKind, split_name};
use crate::pathenc;
use crate::problem::Problem;

/// Input row for the planner.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub source: PathBuf,
    pub kind: ItemKind,
    pub target: Result<PathBuf, Vec<Problem>>,
    /// The stem the steps gave the target. [`Candidate::target_stem`] uses it
    /// while it fits `target`.
    pub stem: Option<String>,
    /// Companion group: rows of one group succeed or fail together.
    pub group: Option<Grouping>,
    pub action: Action,
    /// Copies and cross-drive moves compare content before finishing.
    pub verify: bool,
}

/// What happens to a row's file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Action {
    /// Rename in place (or move within its root).
    #[default]
    Rename,
    /// Move into another destination folder: across drives this becomes a
    /// transfer (copy, then delete the original).
    MoveTo,
    /// Copy into the target; the original stays.
    Copy,
}

impl Candidate {
    pub fn new(source: PathBuf, kind: ItemKind, target: Result<PathBuf, Vec<Problem>>) -> Self {
        Self { source, kind, target, stem: None, group: None, action: Action::Rename, verify: false }
    }

    /// The target's name without its extension.
    pub fn target_stem(&self) -> Option<String> {
        let name = self.target.as_ref().ok()?.file_name()?.to_str()?;
        let fits = |s: &&String| name.strip_prefix(s.as_str()).is_some_and(|r| r.is_empty() || r.starts_with('.'));
        Some(self.stem.as_ref().filter(fits).cloned().unwrap_or_else(|| split_name(name, self.kind).0))
    }
}

/// A candidate's companion group. `id` is the index of the group's primary
/// in the candidate list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grouping {
    pub id: u32,
    pub role: crate::companions::Role,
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
        /// Companion group: skipping one op skips the whole group.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<u32>,
    },
    Mkdir {
        #[serde(with = "pathenc")]
        path: PathBuf,
    },
    Rmdir {
        #[serde(with = "pathenc")]
        path: PathBuf,
    },
    /// Copies `from` (still the file `id`) into the unique `temp` in the
    /// target folder, then renames `temp` to `to` without replacing.
    Copy {
        #[serde(with = "pathenc")]
        from: PathBuf,
        #[serde(with = "pathenc")]
        to: PathBuf,
        #[serde(with = "pathenc")]
        temp: PathBuf,
        id: Identity,
        /// Compare the content of both files before the rename.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        verify: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<u32>,
    },
    /// A move to another volume: the steps of `Copy`, then the source is
    /// deleted after checking it is still the file `id`.
    Transfer {
        #[serde(with = "pathenc")]
        from: PathBuf,
        #[serde(with = "pathenc")]
        to: PathBuf,
        #[serde(with = "pathenc")]
        temp: PathBuf,
        id: Identity,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        verify: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<u32>,
    },
    /// Undo of a copy: deletes `to` only while it is still exactly the
    /// file the copy created (`created`). `id` is the copy's source, for redo.
    Uncopy {
        #[serde(with = "pathenc")]
        from: PathBuf,
        #[serde(with = "pathenc")]
        to: PathBuf,
        created: Identity,
        id: Identity,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<u32>,
    },
}

fn temp_next_to(path: &Path, name: &str) -> PathBuf {
    path.with_file_name(format!("{TEMP_PREFIX}{name}"))
}

impl Op {
    /// The op that reverts this one. Copy and transfer need the identity of
    /// the file they created (`result`); without it they were not applied
    /// and there is nothing to revert. `temp_name` is for the op's temp file
    /// and must be unique.
    pub fn undo(&self, result: Option<&Identity>, temp_name: &str) -> Option<Op> {
        Some(match self {
            Op::Rename { from, to, id, group } => {
                Op::Rename { from: to.clone(), to: from.clone(), id: id.clone(), group: *group }
            }
            Op::Mkdir { path } => Op::Rmdir { path: path.clone() },
            Op::Rmdir { path } => Op::Mkdir { path: path.clone() },
            Op::Copy { from, to, id, group, .. } => Op::Uncopy {
                from: from.clone(),
                to: to.clone(),
                created: result?.clone(),
                id: id.clone(),
                group: *group,
            },
            Op::Transfer { from, to, verify, group, .. } => Op::Transfer {
                from: to.clone(),
                to: from.clone(),
                temp: temp_next_to(from, temp_name),
                id: result?.clone(),
                verify: *verify,
                group: *group,
            },
            Op::Uncopy { from, to, id, group, .. } => Op::Copy {
                from: from.clone(),
                to: to.clone(),
                temp: temp_next_to(to, temp_name),
                id: id.clone(),
                verify: false,
                group: *group,
            },
        })
    }

    /// Whether the op creates a file whose identity is recorded in the journal.
    pub fn creates(&self) -> bool {
        matches!(self, Op::Copy { .. } | Op::Transfer { .. })
    }

    pub fn group(&self) -> Option<u32> {
        match self {
            Op::Rename { group, .. }
            | Op::Copy { group, .. }
            | Op::Transfer { group, .. }
            | Op::Uncopy { group, .. } => *group,
            Op::Mkdir { .. } | Op::Rmdir { .. } => None,
        }
    }

    /// Every path the op touches.
    pub fn paths(&self) -> Vec<&Path> {
        match self {
            Op::Rename { from, to, .. } | Op::Uncopy { from, to, .. } => vec![from, to],
            Op::Copy { from, to, temp, .. } | Op::Transfer { from, to, temp, .. } => vec![from, to, temp],
            Op::Mkdir { path } | Op::Rmdir { path } => vec![path],
        }
    }

    /// Where the op starts and where it leads.
    pub fn ends(&self) -> (&Path, Option<&Path>) {
        match self {
            Op::Rename { from, to, .. }
            | Op::Copy { from, to, .. }
            | Op::Transfer { from, to, .. }
            | Op::Uncopy { from, to, .. } => (from, Some(to)),
            Op::Mkdir { path } | Op::Rmdir { path } => (path, None),
        }
    }

    pub fn identity(&self) -> Option<&Identity> {
        match self {
            Op::Rename { id, .. } | Op::Copy { id, .. } | Op::Transfer { id, .. } => Some(id),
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

/// The directory itself, or its nearest ancestor that exists.
fn existing_dir<'p>(fs: &dyn Fs, dir: &'p Path) -> Option<&'p Path> {
    for dir in dir.ancestors() {
        match stat_opt(fs, dir) {
            Ok(None) => {}
            Ok(Some(id)) if id.kind == ItemKind::Dir => return Some(dir),
            _ => return None,
        }
    }
    None
}

/// Case-folding keys for paths in the probed directories, and in those that
/// are missing on the way to them.
struct Keys {
    /// Keyed by the raw bytes of the directory path (cheaper to hash than `Path`).
    modes: HashMap<std::ffi::OsString, CaseMode>,
}

impl Keys {
    /// Reads each existing directory once, in parallel. A missing one has the
    /// mode of its nearest ancestor that exists.
    fn probe<'p>(fs: &dyn Fs, dirs: impl Iterator<Item = &'p Path>) -> Self {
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
        let found: Vec<(&Path, Option<&Path>)> = distinct
            .into_par_iter()
            .map(|d| {
                let dir = Path::new(d);
                (dir, existing_dir(fs, dir))
            })
            .collect();
        let existing: HashSet<&Path> = found.iter().filter_map(|(_, e)| *e).collect();
        let probed: HashMap<&Path, CaseMode> = existing.into_par_iter().map(|d| (d, probe_case(fs, d))).collect();
        let mode = |e: Option<&Path>| e.and_then(|e| probed.get(e)).copied().unwrap_or(CaseMode::Insensitive);
        let mut modes: HashMap<_, _> = found.iter().map(|(d, e)| (d.as_os_str().to_owned(), mode(*e))).collect();
        modes.extend(probed.iter().map(|(d, m)| (d.as_os_str().to_owned(), *m)));
        Self { modes }
    }

    fn key(&self, path: &Path) -> String {
        let mode = path.ancestors().skip(1).find_map(|d| self.modes.get(d.as_os_str()));
        let mode = mode.copied().unwrap_or(CaseMode::Insensitive);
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
        loop {
            self.n += 1;
            let p = temp_next_to(near, &format!("{}-{}", self.seed, self.n));
            if !self.used.contains(&p) && matches!(stat_opt(self.fs, &p), Ok(None)) {
                self.used.insert(p.clone());
                return p;
            }
        }
    }
}

/// A prefix that keeps the temporary names of one plan or undo apart from
/// those of others.
pub(crate) fn seed() -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
    format!("{:x}{:x}", std::process::id() & 0xffff, nanos)
}

/// Whether a target is on the source's volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Device {
    Same,
    Other,
    Unknown,
}

/// What is at a target path.
enum Probe {
    Exists(Identity),
    /// Free; `dirs` are the missing parent folders (outermost first);
    /// `existing` is the nearest folder that exists.
    Free {
        dirs: Vec<PathBuf>,
        problem: Option<Problem>,
        device: Device,
        existing: Option<(PathBuf, Option<u64>)>,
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
            let mut device = Device::Unknown;
            let mut existing = None;
            let mut p = target.parent();
            while let Some(dir) = p {
                match stat_opt(fs, dir) {
                    Ok(Some(did)) => {
                        if did.kind != ItemKind::Dir {
                            problem = Some(Problem::ParentIsFile);
                        } else if let (Some(a), Some(b)) = (did.dev(), source.dev()) {
                            device = if a == b { Device::Same } else { Device::Other };
                        }
                        existing = Some((dir.to_path_buf(), did.dev()));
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
            Probe::Free { dirs, problem, device, existing }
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
                Ok(t) if c.action == Action::Copy => {
                    if *t == c.source {
                        problems[i].push(Problem::SameAsSource);
                    }
                    if c.kind == ItemKind::Dir {
                        problems[i].push(Problem::CopyFolder);
                    }
                }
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
        let Some(&first) = run.iter().min() else { continue };
        for &i in run {
            problems[i].push(Problem::DuplicateTarget { first, others: run.len() - 1 });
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
        // Copies leave their source in place: it never frees a target.
        active
            .par_iter()
            .filter(|&&i| cands[i].action != Action::Copy)
            .map(|&i| (keys.key(&cands[i].source), i))
            .collect()
    } else {
        HashMap::new()
    };
    let mut needs_temp = vec![false; n];
    let mut transfer = vec![false; n];
    let mut dest_dir: Vec<Option<(PathBuf, Option<u64>)>> = vec![None; n];
    let mut blocker: Vec<Option<usize>> = vec![None; n];
    let mut mkdirs: Vec<Vec<PathBuf>> = vec![Vec::new(); n];
    let mut listings = DirCache::new(fs);
    for (&i, probe) in to_probe.iter().zip(probes) {
        let (Some(probe), Some(sid), Some(t)) = (probe, src_id[i].as_ref(), target(i)) else { continue };
        let copy = cands[i].action == Action::Copy;
        match probe {
            Probe::Exists(_) if copy => problems[i].push(Problem::TargetExists),
            Probe::Exists(tid) => {
                let same = sid.same_file(&tid);
                if same && keys.key(&cands[i].source) == tkey[i] {
                    // Another spelling of the same name (case or normalisation only).
                    needs_temp[i] = true;
                } else if let Some(&j) = by_source.get(&tkey[i])
                    && j != i
                    && cands[j].kind == cands[i].kind
                    && tid.dev() == sid.dev()
                    && src_id[j].as_ref().is_some_and(|s| s.same_file(&tid))
                {
                    blocker[i] = Some(j);
                } else if same && !(listings.exact_exists(&cands[i].source) && listings.exact_exists(t)) {
                    // One name that the filesystem folds in its own way.
                    needs_temp[i] = true;
                } else {
                    // Taken, if only by a hard link to the same file.
                    problems[i].push(Problem::TargetExists);
                }
            }
            Probe::Free { dirs, problem, device, existing } => {
                if let Some(p) = problem {
                    problems[i].push(p);
                }
                let file = cands[i].kind == ItemKind::File;
                match (copy, device, cands[i].action) {
                    (true, _, _) => {}
                    (false, Device::Other, _) if file => transfer[i] = true,
                    (false, Device::Other, _) => problems[i].push(Problem::OtherDevice),
                    // No device numbers (FAT, exFAT): moving to another folder
                    // tree is treated as possibly crossing drives.
                    (false, Device::Unknown, Action::MoveTo) if file => transfer[i] = true,
                    _ => {}
                }
                dest_dir[i] = existing;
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

    // A row whose occupant can no longer move is blocked too, and so on along
    // the chain. Targets are distinct here, so one row at most waits for another.
    let mut waiting: HashMap<usize, usize> =
        active.iter().filter(|&&i| problems[i].is_empty()).filter_map(|&i| Some((blocker[i]?, i))).collect();
    let mut stuck: Vec<usize> = waiting.keys().copied().filter(|&j| !problems[j].is_empty()).collect();
    while let Some(j) = stuck.pop() {
        if let Some(i) = waiting.remove(&j) {
            problems[i].push(Problem::TargetExists);
            stuck.push(i);
        }
    }

    // Enough free space for copies and transfers, per target volume.
    {
        let mut need: HashMap<String, (PathBuf, u64, Vec<usize>)> = HashMap::new();
        for &i in &active {
            if !problems[i].is_empty() || !(cands[i].action == Action::Copy || transfer[i]) {
                continue;
            }
            let Some((dir, dev)) = &dest_dir[i] else { continue };
            let key = dev.map_or_else(|| dir.to_string_lossy().into_owned(), |d| format!("dev:{d}"));
            let e = need.entry(key).or_insert_with(|| (dir.clone(), 0, Vec::new()));
            e.1 = e.1.saturating_add(src_id[i].as_ref().map_or(0, |s| s.len));
            e.2.push(i);
        }
        for (dir, needed, rows) in need.into_values() {
            let Ok(available) = fs.available_space(&dir) else { continue };
            // Keep a 1% margin for metadata and other writers.
            if needed > available - available / 100 {
                for i in rows {
                    problems[i].push(Problem::NotEnoughSpace { needed, available });
                }
            }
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
        transfer: &transfer,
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
            Op::Rename { from, to, id, .. } if id.kind == ItemKind::Dir => Some((from.clone(), to.clone())),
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
    let mut plan = Plan { rows, ops };
    propagate_group_problems(&mut plan, cands);
    Some(plan)
}

/// A group fails as a whole: when any of its rows has a problem, every
/// other row of the group gets [`Problem::GroupProblem`].
fn propagate_group_problems(plan: &mut Plan, cands: &[Candidate]) {
    let bad: HashSet<u32> = cands
        .iter()
        .zip(&plan.rows)
        .filter(|(_, r)| matches!(r.status, RowStatus::Problems { .. }))
        .filter_map(|(c, _)| c.group.map(|g| g.id))
        .collect();
    if bad.is_empty() {
        return;
    }
    for (c, r) in cands.iter().zip(plan.rows.iter_mut()) {
        if c.group.is_some_and(|g| bad.contains(&g.id)) && !matches!(r.status, RowStatus::Problems { .. }) {
            r.status = RowStatus::Problems { problems: vec![Problem::GroupProblem] };
            r.final_path = None;
        }
    }
}

struct Order<'a> {
    cands: &'a [Candidate],
    src_id: &'a [Option<Identity>],
    blocker: &'a [Option<usize>],
    needs_temp: &'a [bool],
    transfer: &'a [bool],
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
                ops.push(Op::Rename { from: from.clone(), to: tmp.clone(), id: self.id(m), group: self.group(m) });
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

    fn group(&self, i: usize) -> Option<u32> {
        self.cands[i].group.map(|g| g.id)
    }

    fn id(&self, i: usize) -> Identity {
        self.src_id[i].clone().unwrap_or(Identity { id: None, kind: self.cands[i].kind, len: 0, mtime_ns: None })
    }

    fn emit(&mut self, k: usize, temps: &mut Temps<'_>, ops: &mut Vec<Op>) {
        let source = &self.cands[k].source;
        let Ok(target) = &self.cands[k].target else { return };
        let from = self.temp_of.remove(&k).unwrap_or_else(|| source.clone());
        let c = &self.cands[k];
        if c.action == Action::Copy {
            let temp = temps.next(target);
            ops.push(Op::Copy {
                from,
                to: target.clone(),
                temp,
                id: self.id(k),
                verify: c.verify,
                group: self.group(k),
            });
            return;
        }
        if self.transfer[k] {
            let temp = temps.next(target);
            ops.push(Op::Transfer {
                from,
                to: target.clone(),
                temp,
                id: self.id(k),
                verify: c.verify,
                group: self.group(k),
            });
            return;
        }
        if self.needs_temp[k] {
            let tmp = temps.next(source);
            ops.push(Op::Rename { from, to: tmp.clone(), id: self.id(k), group: self.group(k) });
            ops.push(Op::Rename { from: tmp, to: target.clone(), id: self.id(k), group: self.group(k) });
        } else {
            ops.push(Op::Rename { from, to: target.clone(), id: self.id(k), group: self.group(k) });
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
    let mut members: HashMap<u32, Vec<usize>> = HashMap::new();
    for (j, c) in cands.iter().enumerate() {
        if let Some(g) = c.group {
            members.entry(g.id).or_default().push(j);
        }
    }
    let vacated: HashSet<&Path> =
        cands.iter().filter(|c| c.action != Action::Copy).map(|c| c.source.as_path()).collect();
    let occupied = |p: &Path| !vacated.contains(p) && matches!(stat_opt(fs, p), Ok(Some(_)));
    // The last number given out, per wanted target.
    let mut suffix: HashMap<PathBuf, usize> = HashMap::new();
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
        let mut taken: HashSet<PathBuf> = work.iter().filter_map(|c| c.target.as_ref().ok().cloned()).collect();
        let mut suffixed: HashSet<usize> = HashSet::new();
        for &i in &problem_rows {
            let RowStatus::Problems { problems } = &plan.rows[i].status else { continue };
            match policy {
                ConflictPolicy::Skip => {
                    let alone = [i];
                    let rows = cands[i].group.and_then(|g| members.get(&g.id)).map_or(&alone[..], Vec::as_slice);
                    for &j in rows {
                        if work[j].target.as_ref().ok() != Some(&work[j].source) {
                            work[j].target = Ok(work[j].source.clone());
                            changed.insert(j);
                            progressed = true;
                        }
                    }
                }
                ConflictPolicy::Suffix if problems.iter().all(Problem::is_conflict) => {
                    // Of several rows with one target the first keeps its name.
                    let first = problems.iter().all(|p| match p {
                        Problem::DuplicateTarget { first, .. } => *first == i,
                        _ => false,
                    });
                    if first && work[i].target.as_ref().is_ok_and(|t| !occupied(t)) {
                        continue;
                    }
                    // In a companion group the primary takes the suffix and
                    // the companions follow, so their names keep matching.
                    let p = cands[i].group.map_or(i, |g| g.id as usize);
                    if !suffixed.insert(p) {
                        continue;
                    }
                    let (Ok(base), Some(stem)) = (&cands[p].target, cands[p].target_stem()) else { continue };
                    let k = suffix.entry(base.clone()).or_insert(1);
                    let (new_stem, new_target) = loop {
                        *k += 1;
                        let s = format!("{stem} ({k})");
                        let t = with_stem(base, &stem, &s);
                        if !taken.contains(&t) && !occupied(&t) {
                            break (s, t);
                        }
                    };
                    taken.insert(new_target.clone());
                    work[p].target = Ok(new_target.clone());
                    changed.insert(p);
                    if let Some(g) = cands[i].group {
                        for &j in members.get(&g.id).into_iter().flatten() {
                            if j != p
                                && let Some(gj) = cands[j].group
                            {
                                work[j].target = Ok(crate::companions::companion_target(
                                    &cands[p].source,
                                    &new_target,
                                    &new_stem,
                                    gj.role,
                                    &cands[j].source,
                                ));
                                changed.insert(j);
                            }
                        }
                    }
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

/// `path` with `stem` at the start of its name replaced.
fn with_stem(path: &Path, stem: &str, new_stem: &str) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!("{new_stem}{}", &name[stem.len()..]))
}
