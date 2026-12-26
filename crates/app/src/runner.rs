//! Runs, undo and recovery on their own thread, with the journaled executor.
//! When an operation fails during a run, the thread waits for the user's
//! choice. If the app goes away meanwhile, the run is left incomplete on
//! purpose: the journal lets the next start finish or roll it back.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use edict_engine::exec::{self, Executor, Stop};
use edict_engine::fs::RealFs;
use edict_engine::journal::{EndStatus, Journal, RunKind};
use edict_engine::plan::Op;
use edict_engine::recover::{self, Obstacle};
use edict_engine::store::Store;

use crate::messages::{Code, Notice};
use crate::persist::KEEP_DAYS;

pub enum Work {
    Run {
        ops: Vec<Op>,
        recipe: Option<serde_json::Value>,
    },
    Undo {
        run_id: String,
    },
    /// An undo that also renames files that were replaced since the run.
    UndoReplaced {
        run_id: String,
    },
    Recover {
        resume: bool,
    },
    /// Finishes an interrupted run without the files that can't be found.
    FinishWithout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Retry,
    Skip,
    Rollback,
}

#[derive(Debug, Clone)]
pub struct Outcome {
    pub kind: RunKind,
    pub run_id: String,
    pub status: EndStatus,
    pub done: usize,
    pub skipped: usize,
    pub error: Option<Notice>,
    /// Renames and moves that took effect, in order (to update paths the app
    /// holds).
    pub moves: Vec<(PathBuf, PathBuf)>,
    /// What stays as it is although it was to be undone: (what, why).
    pub not_reverted: Vec<(String, Notice)>,
    /// The run whose undo left files alone because they were replaced since.
    pub replaced: Option<String>,
}

impl Outcome {
    /// This outcome followed by `later`, as one.
    fn then(mut self, later: Outcome) -> Outcome {
        self.moves.extend(later.moves);
        self.not_reverted.extend(later.not_reverted);
        Outcome {
            status: if self.status == later.status { self.status } else { EndStatus::Partial },
            done: self.done + later.done,
            skipped: self.skipped + later.skipped,
            moves: self.moves,
            not_reverted: self.not_reverted,
            ..later
        }
    }
}

#[derive(Debug, Clone)]
pub enum Event {
    Progress { done: usize, total: usize },
    Failed { what: String, error: Notice },
    Done(Outcome),
}

pub struct Handle {
    pub cancel: Arc<AtomicBool>,
    pub choices: Sender<Choice>,
}

fn name(p: &Path) -> String {
    p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned())
}

pub fn describe(op: &Op) -> String {
    match op {
        Op::Rename { from, to, .. } | Op::Copy { from, to, .. } | Op::Transfer { from, to, .. } => {
            format!("{} → {}", name(from), name(to))
        }
        Op::Uncopy { to, .. } => name(to),
        Op::Mkdir { path } | Op::Rmdir { path } => name(path),
    }
}

/// Old journals are deleted before "done" is reported.
pub fn start(store_dir: PathBuf, keep_runs: usize, work: Work, on_event: impl Fn(Event) + Send + 'static) -> Handle {
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, rx) = channel();
    let c = cancel.clone();
    std::thread::Builder::new()
        .name("rename".into())
        .spawn(move || {
            let kind = match &work {
                Work::Undo { .. } | Work::UndoReplaced { .. } => RunKind::Undo,
                _ => RunKind::Run,
            };
            // The store's lock is released before "done" is reported, so a
            // follow-up (an undo right after a run) never finds it still held.
            let outcome = locked(&store_dir, work, &c, &rx, &on_event);
            prune(&store_dir, keep_runs);
            match outcome {
                Ok(Some(outcome)) => on_event(Event::Done(outcome)),
                Ok(None) => {}
                Err(e) => on_event(Event::Done(Outcome {
                    kind,
                    run_id: String::new(),
                    status: EndStatus::Abandoned,
                    done: 0,
                    skipped: 0,
                    error: Some(e),
                    moves: Vec::new(),
                    not_reverted: Vec::new(),
                    replaced: None,
                })),
            }
        })
        .expect("spawn rename thread");
    Handle { cancel, choices: tx }
}

fn prune(dir: &Path, keep_runs: usize) {
    if let Ok(store) = Store::open(dir) {
        let _ = store.prune(keep_runs, KEEP_DAYS);
    }
}

/// An interrupted run: how many of its changes were applied, of how many.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interrupted {
    pub applied: usize,
    pub total: usize,
    /// What keeps it from simply being finished or rolled back.
    pub obstacle: Option<Obstacle>,
}

/// Deletes old journals and looks for an interrupted run. A run in progress in
/// another window is none.
pub fn check(dir: &Path, keep_runs: usize) -> Option<Interrupted> {
    prune(dir, keep_runs);
    let store = Store::open(dir).ok()?;
    let _lock = store.lock().ok()?;
    let journal = store.incomplete().ok()?.into_iter().next()?;
    let total = journal.ops.len();
    Some(match recover::analyse(&RealFs, &journal) {
        Ok(found) => Interrupted { applied: found.done(), total, obstacle: found.obstacle },
        Err(_) => Interrupted { applied: 0, total, obstacle: None },
    })
}

/// Runs the work while holding the store's lock. `None` when the app went away
/// while a failed run waited for a choice.
fn locked(
    dir: &Path,
    work: Work,
    cancel: &AtomicBool,
    choices: &Receiver<Choice>,
    on_event: &dyn Fn(Event),
) -> Result<Option<Outcome>, Notice> {
    let store = Store::open(dir)?;
    let _lock = store.lock()?;
    match work {
        Work::Run { ops, recipe } => {
            if !store.incomplete()?.is_empty() {
                return Err(Code::InterruptedFirst.into());
            }
            let header = exec::header(&store, RunKind::Run, None, recipe, &ops);
            let mut ex = Executor::begin(&RealFs, &store, header, ops)?;
            drive(&mut ex, RunKind::Run, cancel, OnFailure::Ask(choices), on_event)
        }
        Work::Undo { ref run_id } | Work::UndoReplaced { ref run_id } => {
            if !store.incomplete()?.is_empty() {
                return Err(Code::InterruptedFirst.into());
            }
            let mut ops = store.undo_ops(run_id)?;
            if matches!(work, Work::UndoReplaced { .. }) {
                recover::accept_replaced(&RealFs, &mut ops)?;
            }
            let header = exec::header(&store, RunKind::Undo, Some(run_id.clone()), None, &ops);
            let mut ex = Executor::begin(&RealFs, &store, header, ops)?;
            // Files changed since the run are skipped and reported, never forced.
            drive(&mut ex, RunKind::Undo, cancel, OnFailure::Skip { undoing: run_id }, on_event)
        }
        Work::Recover { .. } | Work::FinishWithout => {
            let how = match work {
                Work::Recover { resume: false } => How::RollBack,
                Work::FinishWithout => How::FinishWithout,
                _ => How::Finish,
            };
            let mut all: Option<Outcome> = None;
            for journal in store.incomplete()? {
                all = match (recover(&journal, how, cancel, choices, on_event), all) {
                    (Ok(Some(outcome)), Some(earlier)) => Some(earlier.then(outcome)),
                    (Ok(Some(outcome)), None) => Some(outcome),
                    (Ok(None), _) => return Ok(None),
                    // The runs before this one did end.
                    (Err(e), Some(earlier)) => return Ok(Some(Outcome { error: Some(e), ..earlier })),
                    (Err(e), None) => return Err(e),
                };
            }
            all.map(Some).ok_or_else(|| Code::NotInterrupted.into())
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum How {
    Finish,
    FinishWithout,
    RollBack,
}

/// Finishes an interrupted run or rolls it back. One whose rollback had begun
/// can only go back.
fn recover(
    journal: &Journal,
    how: How,
    cancel: &AtomicBool,
    choices: &Receiver<Choice>,
    on_event: &dyn Fn(Event),
) -> Result<Option<Outcome>, Notice> {
    let kind = journal.header.kind;
    let mut found = recover::analyse(&RealFs, journal)?;
    if how == How::FinishWithout {
        found = found.leave_out();
    }
    let mut ex = Executor::resume(&RealFs, journal, found)?;
    if how != How::RollBack && !journal.rolled_back {
        return drive(&mut ex, kind, cancel, OnFailure::Ask(choices), on_event);
    }
    let not_reverted = reasons(ex.rollback());
    finish(&mut ex, kind, not_reverted).map(Some)
}

fn reasons(issues: Vec<exec::Issue>) -> Vec<(String, Notice)> {
    issues.into_iter().map(|i| (describe(&i.op), i.error.into())).collect()
}

fn finish(ex: &mut Executor<'_>, kind: RunKind, not_reverted: Vec<(String, Notice)>) -> Result<Outcome, Notice> {
    let s = ex.finish()?;
    let moves = ex
        .ops()
        .iter()
        .zip(ex.status())
        .filter_map(|(op, st)| match (op, st) {
            (Op::Rename { from, to, .. } | Op::Transfer { from, to, .. }, exec::OpStatus::Done) => {
                Some((from.clone(), to.clone()))
            }
            _ => None,
        })
        .collect();
    Ok(Outcome {
        kind,
        run_id: s.run_id,
        status: s.status,
        done: s.done,
        skipped: s.skipped,
        error: None,
        moves,
        not_reverted,
        replaced: None,
    })
}

/// What happens when a file can't be renamed.
enum OnFailure<'a> {
    Ask(&'a Receiver<Choice>),
    /// Undoing a run leaves the file alone and goes on.
    Skip {
        undoing: &'a str,
    },
}

/// Runs to the end.
fn drive(
    ex: &mut Executor<'_>,
    kind: RunKind,
    cancel: &AtomicBool,
    on_failure: OnFailure<'_>,
    on_event: &dyn Fn(Event),
) -> Result<Option<Outcome>, Notice> {
    let mut last = Instant::now();
    let mut not_reverted = Vec::new();
    let mut replaced = None;
    loop {
        let stop = ex.run(cancel, &mut |done, total| {
            if last.elapsed() >= Duration::from_millis(50) || done == total {
                last = Instant::now();
                on_event(Event::Progress { done, total });
            }
        });
        match stop {
            Stop::Finished => break,
            Stop::Cancelled => {
                not_reverted.extend(reasons(ex.rollback()));
                break;
            }
            Stop::Failed { index, error } => {
                let choices = match on_failure {
                    OnFailure::Ask(choices) => choices,
                    OnFailure::Skip { undoing } => {
                        if exec::is_replaced(&error) {
                            replaced = Some(undoing.to_owned());
                        }
                        not_reverted.push((describe(&ex.ops()[index]), (&error).into()));
                        not_reverted.extend(reasons(ex.skip(&error.to_string())));
                        continue;
                    }
                };
                on_event(Event::Failed { what: describe(&ex.ops()[index]), error: (&error).into() });
                match choices.recv() {
                    Ok(Choice::Retry) => continue,
                    Ok(Choice::Skip) => {
                        not_reverted.extend(reasons(ex.skip(&error.to_string())));
                    }
                    Ok(Choice::Rollback) => {
                        not_reverted.extend(reasons(ex.rollback()));
                        break;
                    }
                    // The app went away: leave the journal incomplete for recovery.
                    Err(_) => return Ok(None),
                }
            }
        }
    }
    Ok(Some(Outcome { replaced, ..finish(ex, kind, not_reverted)? }))
}

#[cfg(test)]
mod tests {
    use edict_engine::plan::{self, Candidate};

    use super::*;

    fn wait_done(rx: &Receiver<Event>) -> Outcome {
        loop {
            match rx.recv_timeout(Duration::from_secs(10)).unwrap() {
                Event::Done(o) => return o,
                _ => continue,
            }
        }
    }

    #[test]
    fn recovery_always_reports_done() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let recover = || {
            let (tx, rx) = channel();
            start(data.clone(), 50, Work::Recover { resume: true }, move |e| {
                let _ = tx.send(e);
            });
            wait_done(&rx)
        };
        assert!(recover().error.is_some(), "nothing to recover");

        // A journal cut off before its op list was complete: nothing ran.
        std::fs::write(dir.path().join("a"), "x").unwrap();
        let plan = plan::build(
            &RealFs,
            &[Candidate::new(dir.path().join("a"), edict_engine::ItemKind::File, Ok(dir.path().join("b")))],
        );
        let store = Store::open(&data).unwrap();
        let header = exec::header(&store, RunKind::Run, None, None, &plan.ops);
        let path = store.journal_path(&header.run_id);
        drop(Executor::begin(&RealFs, &store, header, plan.ops.clone()).unwrap());
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, &text[..text.find("ready").unwrap()]).unwrap();
        assert!(recover().error.is_some());
        let (tx, rx) = channel();
        start(data.clone(), 50, Work::Run { ops: plan.ops, recipe: None }, move |e| {
            let _ = tx.send(e);
        });
        assert_eq!(wait_done(&rx).status, EndStatus::Complete, "the cut journal blocks no run");
    }

    #[test]
    fn old_journals_are_gone_when_a_run_is_done() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let store = Store::open(&data).unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::write(&a, "x").unwrap();
        let plan = |from: &Path, to: &Path| {
            let item = Candidate::new(from.to_path_buf(), edict_engine::ItemKind::File, Ok(to.to_path_buf()));
            plan::build(&RealFs, &[item]).ops
        };
        // A run of long ago.
        let mut old = exec::header(&store, RunKind::Run, None, None, &[]);
        old.created = jiff::Timestamp::UNIX_EPOCH;
        let path = store.journal_path(&old.run_id);
        edict_engine::journal::Writer::create(&path, &old, &[]).unwrap().end(EndStatus::Complete).unwrap();
        let (tx, rx) = channel();
        start(data.clone(), 1, Work::Run { ops: plan(&a, &b), recipe: None }, move |e| {
            let _ = tx.send((path.exists(), e));
        });
        let (old_exists, _) = rx.iter().find(|(_, e)| matches!(e, Event::Done(_))).unwrap();
        assert!(!old_exists);
        assert_eq!(store.runs().unwrap().len(), 1);
    }

    #[test]
    fn check_finds_an_interrupted_run_but_not_one_in_progress() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        assert_eq!(check(&data, 50), None);
        let store = Store::open(&data).unwrap();
        std::fs::write(dir.path().join("a"), "x").unwrap();
        let to = Ok(dir.path().join("b"));
        let item = Candidate::new(dir.path().join("a"), edict_engine::ItemKind::File, to);
        let ops = plan::build(&RealFs, &[item]).ops;
        let header = exec::header(&store, RunKind::Run, None, None, &ops);
        drop(Executor::begin(&RealFs, &store, header, ops).unwrap());
        let lock = store.lock().unwrap();
        assert_eq!(check(&data, 50), None);
        drop(lock);
        assert_eq!(check(&data, 50), Some(Interrupted { applied: 0, total: 1, obstacle: None }));
    }

    #[test]
    fn run_then_undo() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        std::fs::write(&a, "x").unwrap();
        let plan =
            plan::build(&RealFs, &[Candidate::new(a.clone(), edict_engine::ItemKind::File, Ok(dir.path().join("b")))]);
        let data = dir.path().join("data");
        let (tx, rx) = channel();
        let tx2 = tx.clone();
        start(data.clone(), 50, Work::Run { ops: plan.ops, recipe: None }, move |e| {
            let _ = tx2.send(e);
        });
        let o = wait_done(&rx);
        assert_eq!(o.status, EndStatus::Complete, "{o:?}");
        assert!(dir.path().join("b").exists());
        let undo = |work| {
            let tx = tx.clone();
            start(data.clone(), 50, work, move |e| {
                let _ = tx.send(e);
            });
            wait_done(&rx)
        };
        let u = undo(Work::Undo { run_id: o.run_id.clone() });
        assert!(!u.run_id.is_empty());
        assert!(undo(Work::Undo { run_id: o.run_id }).error.is_some(), "already undone");
        assert_eq!(u.status, EndStatus::Complete, "{u:?}");
        assert!(a.exists());
    }
}
