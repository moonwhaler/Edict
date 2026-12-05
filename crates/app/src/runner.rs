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
use edict_engine::journal::{EndStatus, RunKind, Writer};
use edict_engine::plan::Op;
use edict_engine::recover;
use edict_engine::store::Store;

pub enum Work {
    Run { ops: Vec<Op>, recipe: Option<serde_json::Value> },
    Undo { run_id: String },
    Recover { resume: bool },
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
    pub error: Option<String>,
    /// Renames that took effect, in order (to update paths the app holds).
    pub moves: Vec<(PathBuf, PathBuf)>,
}

#[derive(Debug, Clone)]
pub enum Event {
    Progress { done: usize, total: usize },
    Failed { what: String, error: String, changed: bool },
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

pub fn start(store_dir: PathBuf, work: Work, on_event: impl Fn(Event) + Send + 'static) -> Handle {
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, rx) = channel();
    let c = cancel.clone();
    std::thread::Builder::new()
        .name("rename".into())
        .spawn(move || {
            let kind = match &work {
                Work::Undo { .. } => RunKind::Undo,
                _ => RunKind::Run,
            };
            if let Err(e) = body(&store_dir, work, &c, &rx, &on_event) {
                on_event(Event::Done(Outcome {
                    kind,
                    run_id: String::new(),
                    status: EndStatus::Abandoned,
                    done: 0,
                    skipped: 0,
                    error: Some(e),
                    moves: Vec::new(),
                }));
            }
        })
        .expect("spawn rename thread");
    Handle { cancel, choices: tx }
}

/// Runs the work, and reports "done" only after the store's lock is released,
/// so a follow-up (an undo right after a run) never finds it still held.
fn body(
    dir: &Path,
    work: Work,
    cancel: &AtomicBool,
    choices: &Receiver<Choice>,
    on_event: &dyn Fn(Event),
) -> Result<(), String> {
    let done = std::cell::RefCell::new(Vec::new());
    let hold = |e: Event| match e {
        Event::Done(_) => done.borrow_mut().push(e),
        other => on_event(other),
    };
    let result = locked(dir, work, cancel, choices, &hold);
    for e in done.into_inner() {
        on_event(e);
    }
    result
}

fn locked(
    dir: &Path,
    work: Work,
    cancel: &AtomicBool,
    choices: &Receiver<Choice>,
    on_event: &dyn Fn(Event),
) -> Result<(), String> {
    let store = Store::open(dir).map_err(|e| e.to_string())?;
    let _lock = store.lock().map_err(|e| e.to_string())?;
    match work {
        Work::Run { ops, recipe } => {
            if !store.incomplete().map_err(|e| e.to_string())?.is_empty() {
                return Err("an interrupted rename must be finished or rolled back first".into());
            }
            let header = exec::header(&store, RunKind::Run, None, recipe, &ops);
            let mut ex = Executor::begin(&RealFs, &store, header, ops).map_err(|e| e.to_string())?;
            drive(&mut ex, RunKind::Run, cancel, Some(choices), on_event)
        }
        Work::Undo { run_id } => {
            if !store.incomplete().map_err(|e| e.to_string())?.is_empty() {
                return Err("an interrupted rename must be finished or rolled back first".into());
            }
            if store.undone().map_err(|e| e.to_string())?.contains(&run_id) {
                return Err("this run is already undone".into());
            }
            let journal = store.find(&run_id).map_err(|e| e.to_string())?;
            let ops = recover::undo_ops(&journal).map_err(|e| e.to_string())?;
            let header = exec::header(&store, RunKind::Undo, Some(run_id), None, &ops);
            let mut ex = Executor::begin(&RealFs, &store, header, ops).map_err(|e| e.to_string())?;
            // Files changed since the run are skipped and reported, never forced.
            drive(&mut ex, RunKind::Undo, cancel, None, on_event)
        }
        Work::Recover { resume } => {
            for journal in store.incomplete().map_err(|e| e.to_string())? {
                if !journal.ready {
                    Writer::append(&journal.path)
                        .and_then(|mut w| w.end(EndStatus::Abandoned))
                        .map_err(|e| e.to_string())?;
                    continue;
                }
                let status = recover::analyse(&RealFs, &journal).map_err(|e| e.to_string())?;
                let mut ex = Executor::resume(&RealFs, &journal, status).map_err(|e| e.to_string())?;
                if resume {
                    drive(&mut ex, journal.header.kind, cancel, Some(choices), on_event)?;
                } else {
                    let st = rollback(&mut ex);
                    finish(&mut ex, st, journal.header.kind, on_event)?;
                }
            }
            Ok(())
        }
    }
}

fn rollback(ex: &mut Executor<'_>) -> EndStatus {
    if ex.rollback().is_empty() { EndStatus::RolledBack } else { EndStatus::Partial }
}

fn finish(ex: &mut Executor<'_>, status: EndStatus, kind: RunKind, on_event: &dyn Fn(Event)) -> Result<(), String> {
    let s = ex.finish(status).map_err(|e| e.to_string())?;
    let moves = ex
        .ops()
        .iter()
        .zip(ex.status())
        .filter_map(|(op, st)| match (op, st) {
            (Op::Rename { from, to, .. }, exec::OpStatus::Done) => Some((from.clone(), to.clone())),
            _ => None,
        })
        .collect();
    on_event(Event::Done(Outcome {
        kind,
        run_id: s.run_id,
        status: s.status,
        done: s.done,
        skipped: s.skipped,
        error: None,
        moves,
    }));
    Ok(())
}

/// Runs to the end. `choices` = None skips failures automatically (undo).
fn drive(
    ex: &mut Executor<'_>,
    kind: RunKind,
    cancel: &AtomicBool,
    choices: Option<&Receiver<Choice>>,
    on_event: &dyn Fn(Event),
) -> Result<(), String> {
    let mut last = Instant::now();
    let status = loop {
        let stop = ex.run(cancel, &mut |done, total| {
            if last.elapsed() >= Duration::from_millis(50) || done == total {
                last = Instant::now();
                on_event(Event::Progress { done, total });
            }
        });
        match stop {
            Stop::Finished => break ex.natural_status(),
            Stop::Cancelled => break rollback(ex),
            Stop::Failed { index, error } => {
                let Some(choices) = choices else {
                    ex.skip(&error.to_string());
                    continue;
                };
                let changed = error.kind() == std::io::ErrorKind::InvalidData;
                on_event(Event::Failed { what: describe(&ex.ops()[index]), error: error.to_string(), changed });
                match choices.recv() {
                    Ok(Choice::Retry) => continue,
                    Ok(Choice::Skip) => {
                        ex.skip(&error.to_string());
                    }
                    Ok(Choice::Rollback) => break rollback(ex),
                    // The app went away: leave the journal incomplete for recovery.
                    Err(_) => return Ok(()),
                }
            }
        }
    };
    finish(ex, status, kind, on_event)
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
    fn run_then_undo() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        std::fs::write(&a, "x").unwrap();
        let plan =
            plan::build(&RealFs, &[Candidate::new(a.clone(), edict_engine::ItemKind::File, Ok(dir.path().join("b")))]);
        let data = dir.path().join("data");
        let (tx, rx) = channel();
        let tx2 = tx.clone();
        start(data.clone(), Work::Run { ops: plan.ops, recipe: None }, move |e| {
            let _ = tx2.send(e);
        });
        let o = wait_done(&rx);
        assert_eq!(o.status, EndStatus::Complete, "{o:?}");
        assert!(dir.path().join("b").exists());
        start(data, Work::Undo { run_id: o.run_id }, move |e| {
            let _ = tx.send(e);
        });
        let u = wait_done(&rx);
        assert_eq!(u.status, EndStatus::Complete, "{u:?}");
        assert!(a.exists());
    }
}
