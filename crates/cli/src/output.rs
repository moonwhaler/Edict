//! Human and JSON output.

use std::borrow::Cow;
use std::collections::HashSet;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};

use anyhow::Result;
use edict_engine::exec::Summary;
use edict_engine::journal::{EndStatus, Info, RunKind};
use edict_engine::plan::{Action, Op, Plan, RowStatus};
use edict_engine::store::Undone;
use serde::Serialize;

use crate::Outcome;

fn cwd() -> Option<PathBuf> {
    std::env::current_dir().ok()
}

/// `text` on one line and without anything a terminal acts on: line breaks,
/// escape codes and the marks that reverse the direction of writing are
/// spelled out. File names can hold them all.
pub fn plain(text: &str) -> Cow<'_, str> {
    let acts = |c: char| {
        c.is_control()
            || matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    if !text.contains(acts) {
        return text.into();
    }
    text.chars()
        .fold(String::new(), |mut out, c| {
            if acts(c) {
                out.extend(c.escape_default());
            } else {
                out.push(c);
            }
            out
        })
        .into()
}

/// A path relative to the working directory when it lies below it.
pub fn show(path: &Path) -> String {
    let below = cwd().and_then(|c| path.strip_prefix(&c).ok().map(Path::to_path_buf));
    let shown = below.filter(|rel| !rel.as_os_str().is_empty()).unwrap_or_else(|| path.to_path_buf());
    plain(&shown.to_string_lossy()).into_owned()
}

/// The target as seen from the source: just the new name when it stays in
/// the same folder, otherwise its path.
fn show_target(source: &Path, target: &Path) -> String {
    if source.parent() == target.parent() {
        target.file_name().map_or_else(|| show(target), |n| plain(&n.to_string_lossy()).into_owned())
    } else {
        show(target)
    }
}

/// "1 operation", "2 operations".
pub fn operations(n: usize) -> String {
    format!("{n} operation{}", if n == 1 { "" } else { "s" })
}

pub fn describe(op: &Op) -> String {
    match op {
        Op::Rename { from, to, .. } => format!("{} → {}", show(from), show_target(from, to)),
        Op::Mkdir { path } => format!("create folder {}", show(path)),
        Op::Rmdir { path } => format!("remove folder {}", show(path)),
        Op::Copy { from, to, .. } => format!("copy {} → {}", show(from), show(to)),
        Op::Transfer { from, to, .. } => format!("move {} → {} (other drive)", show(from), show(to)),
        Op::Uncopy { to, .. } => format!("delete copy {}", show(to)),
    }
}

/// What a run does to the files, and what it has done to them.
pub fn verb(action: Action) -> (&'static str, &'static str) {
    match action {
        Action::Rename => ("rename", "renamed"),
        Action::MoveTo => ("move", "moved"),
        Action::Copy => ("copy", "copied"),
    }
}

pub fn plan_table(plan: &Plan, adjusted: &[usize], all: bool, action: Action) {
    let adjusted: HashSet<usize> = adjusted.iter().copied().collect();
    let shown: Vec<usize> = (0..plan.rows.len())
        .filter(|&i| all || plan.rows[i].status != RowStatus::Unchanged || adjusted.contains(&i))
        .collect();
    let width = shown.iter().map(|&i| show(&plan.rows[i].source).chars().count()).max().unwrap_or(0).min(60);
    let mut out = std::io::stdout().lock();
    for &i in &shown {
        let row = &plan.rows[i];
        let src = show(&row.source);
        let line = match &row.status {
            RowStatus::Ok => {
                let target = row.final_path.as_ref().or(row.target.as_ref());
                let t = target.map(|t| show_target(&row.source, t)).unwrap_or_default();
                let mark = if adjusted.contains(&i) { "~" } else { " " };
                format!("{mark} {src:<width$}  → {t}")
            }
            RowStatus::Unchanged if adjusted.contains(&i) => format!("- {src:<width$}    skipped (conflict)"),
            RowStatus::Unchanged => format!("= {src:<width$}    unchanged"),
            RowStatus::Problems { problems } => {
                let msg: Vec<String> = problems.iter().map(ToString::to_string).collect();
                format!("✗ {src:<width$}    {}", plain(&msg.join("; ")))
            }
        };
        let _ = writeln!(out, "{line}");
    }
    let unchanged = plan.rows.iter().filter(|r| r.status == RowStatus::Unchanged).count();
    let (what, _) = verb(action);
    err!(
        "{} to {what}, {} with problems, {} unchanged{}",
        plan.change_count(),
        plan.problem_count(),
        unchanged,
        if adjusted.is_empty() { String::new() } else { format!(", {} adjusted by --on-conflict", adjusted.len()) }
    );
}

#[derive(Serialize)]
struct RunJson<'a> {
    version: u32,
    plan: PlanJson<'a>,
    unreadable: Vec<UnreadableJson<'a>>,
    result: Option<ResultJson<'a>>,
}

#[derive(Serialize)]
struct PlanJson<'a> {
    rows: &'a [edict_engine::plan::Row],
    adjusted_rows: &'a [usize],
    changes: usize,
    problems: usize,
    operations: usize,
}

#[derive(Serialize)]
struct UnreadableJson<'a> {
    #[serde(with = "edict_engine::pathenc")]
    path: PathBuf,
    error: &'a str,
}

#[derive(Serialize)]
struct ResultJson<'a> {
    run_id: &'a str,
    status: EndStatus,
    applied: usize,
    skipped: usize,
    reverted: usize,
    errors: &'a [String],
}

/// The one object `run --format json` prints, documented in the user guide.
/// A change that breaks readers raises `version`.
pub fn run_json(
    plan: &Plan,
    adjusted: &[usize],
    unreadable: &[(PathBuf, String)],
    outcome: Option<&Outcome>,
) -> Result<()> {
    let j = RunJson {
        version: 1,
        plan: PlanJson {
            rows: &plan.rows,
            adjusted_rows: adjusted,
            changes: plan.change_count(),
            problems: plan.problem_count(),
            operations: plan.ops.len(),
        },
        unreadable: unreadable.iter().map(|(path, error)| UnreadableJson { path: path.clone(), error }).collect(),
        result: outcome.map(|Outcome { summary, errors, .. }| ResultJson {
            run_id: &summary.run_id,
            status: summary.status,
            applied: summary.done,
            skipped: summary.skipped,
            reverted: summary.reverted,
            errors,
        }),
    };
    out!("{}", serde_json::to_string_pretty(&j)?);
    Ok(())
}

pub struct Progress {
    total: usize,
    enabled: bool,
    last: usize,
}

impl Progress {
    pub fn new(total: usize) -> Self {
        Self { total, enabled: total >= 500 && std::io::stderr().is_terminal(), last: 0 }
    }

    pub fn tick(&mut self, done: usize, total: usize) {
        if !self.enabled {
            return;
        }
        let pct = done * 100 / total.max(1);
        if pct != self.last {
            self.last = pct;
            let _ = write!(std::io::stderr(), "\r{done}/{total} ({pct}%)");
        }
    }

    pub fn finish(&self) {
        if self.enabled && self.total > 0 {
            err!();
        }
    }
}

pub fn summary(s: &Summary, kind: RunKind) {
    let run_id = &s.run_id;
    let what = match s.status {
        EndStatus::Complete => "done",
        EndStatus::Partial if s.done == 0 && kind == RunKind::Undo => "nothing undone",
        EndStatus::Partial if s.done == 0 => "nothing applied",
        EndStatus::Partial => "partially applied",
        EndStatus::RolledBack => "rolled back",
        EndStatus::Abandoned => "abandoned",
    };
    let mut extra = Vec::new();
    if s.skipped > 0 {
        extra.push(format!("{} skipped", s.skipped));
    }
    if s.reverted > 0 {
        extra.push(format!("{} reverted", s.reverted));
    }
    let extra = if extra.is_empty() { String::new() } else { format!(", {}", extra.join(", ")) };
    err!("run {run_id}: {what} ({} applied{extra})", operations(s.done));
    if s.done > 0 && s.status != EndStatus::RolledBack {
        let verb = if kind == RunKind::Undo { "redo" } else { "undo" };
        err!("{verb} with: edict undo {run_id}");
    }
}

fn local_time(ts: jiff::Timestamp) -> String {
    ts.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%Y-%m-%d %H:%M:%S").to_string()
}

fn status_text(j: &Info, undone: &Undone) -> String {
    let base = match j.end {
        None => "INTERRUPTED",
        Some(EndStatus::Complete) => "complete",
        Some(EndStatus::Partial) if !j.in_effect() => "nothing applied",
        Some(EndStatus::Partial) => "partial",
        Some(EndStatus::RolledBack) => "rolled back",
        Some(EndStatus::Abandoned) => "abandoned",
    };
    if undone.fully.contains(&j.header.run_id) {
        format!("{base}, undone")
    } else if undone.partly.contains_key(&j.header.run_id) {
        format!("{base}, partly undone")
    } else {
        base.to_owned()
    }
}

pub fn history_table(journals: &[Info], undone: &Undone) {
    if journals.is_empty() {
        err!("no runs yet");
        return;
    }
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{:<25}  {:<19}  {:<4}  {:>7}  STATUS", "RUN", "TIME", "KIND", "RENAMES");
    for j in journals {
        let kind = match (j.header.kind, &j.header.undo_of) {
            (RunKind::Undo, Some(of)) => format!("undo of {of}"),
            _ => "run".to_owned(),
        };
        let status = status_text(j, undone);
        let _ = writeln!(
            out,
            "{:<25}  {:<19}  {:<4}  {:>7}  {}{}",
            j.header.run_id,
            local_time(j.header.created),
            if j.header.kind == RunKind::Undo { "undo" } else { "run" },
            j.rename_count(),
            status,
            if j.header.kind == RunKind::Undo { format!(" ({kind})") } else { String::new() }
        );
    }
}

#[derive(Serialize)]
struct HistoryJson<'a> {
    run_id: &'a str,
    kind: RunKind,
    created: jiff::Timestamp,
    undo_of: Option<&'a str>,
    operations: usize,
    renames: usize,
    status: Option<EndStatus>,
    undone: bool,
    partly_undone: bool,
}

pub fn history_json(journals: &[Info], undone: &Undone) -> Result<()> {
    let rows: Vec<HistoryJson<'_>> = journals
        .iter()
        .map(|j| HistoryJson {
            run_id: &j.header.run_id,
            kind: j.header.kind,
            created: j.header.created,
            undo_of: j.header.undo_of.as_deref(),
            operations: j.header.op_count,
            renames: j.rename_count(),
            status: j.end,
            undone: undone.fully.contains(&j.header.run_id),
            partly_undone: undone.partly.contains_key(&j.header.run_id),
        })
        .collect();
    out!("{}", serde_json::to_string_pretty(&rows)?);
    Ok(())
}
