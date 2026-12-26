//! Runs, undo and recovery: starting them, following them, their history.

use edict_engine::journal::Header;
use edict_engine::recover::Obstacle;

use super::*;
use crate::messages::{Code, Notice};
use crate::runner::Interrupted;
use crate::session::Moves;

/// Up to this many files are named in a report.
const REPORTED: usize = 10;

/// The run Undo is about.
pub(super) struct LastRun {
    pub(super) id: String,
    /// The names typed by hand it used, by the path each file had before.
    names: HashMap<PathBuf, String>,
}

impl State {
    /// An undo ended. Typed names come back with their files. What it had to
    /// leave can be tried again; a complete one is done with.
    fn undo_ended(&mut self, o: &Outcome) {
        let undone = self.undoing.take();
        let Some(mut run) = self.last_run.take_if(|run| Some(&run.id) == undone.as_ref()) else { return };
        for (_, back) in &o.moves {
            if let Some(name) = run.names.remove(back) {
                self.session.restore_name(back.clone(), name);
            }
        }
        if o.status != EndStatus::Complete || o.error.is_some() {
            self.last_run = Some(run);
        }
    }
}

impl Ctx {
    pub(super) fn start_work(&self, work: Work) {
        let (dir, keep_runs) = {
            let st = self.st.borrow();
            let Some(d) = &st.dirs else { return };
            if st.run.is_some() || st.recovery {
                return;
            }
            (d.data.clone(), st.settings.keep_runs)
        };
        match &work {
            Work::Undo { run_id } | Work::UndoReplaced { run_id } => {
                self.st.borrow_mut().undoing = Some(run_id.clone())
            }
            Work::Run { .. } => self.st.borrow_mut().undoing = None,
            // It goes on with what was interrupted.
            Work::Recover { .. } | Work::FinishWithout => {}
        }
        let handle = runner::start(dir, keep_runs, work, |ev| on_ui(move |c| c.on_run_event(ev)));
        self.st.borrow_mut().run = Some(handle);
        if let Some(ui) = self.ui() {
            ui.set_running(true);
            ui.set_progress(0.0);
            ui.set_progress_text(SharedString::new());
            ui.set_failure(SharedString::new());
        }
        self.show_counts();
    }

    pub(super) fn on_run_event(&self, ev: Event) {
        let Some(ui) = self.ui() else { return };
        let strings = ui.global::<Strings>();
        match ev {
            Event::Progress { done, total } => {
                ui.set_progress(if total == 0 { 1.0 } else { done as f32 / total as f32 });
                ui.set_progress_text(format!("{done} / {total}").into());
            }
            Event::Failed { what, error } => {
                let why = match error.code {
                    Code::FileChanged => strings.invoke_changed_since_preview(),
                    _ => error.text().into(),
                };
                ui.set_failure(strings.invoke_op_failed(what.into(), why));
            }
            Event::Done(o) => self.on_run_done(&ui, o),
        }
    }

    fn on_run_done(&self, ui: &AppWindow, o: Outcome) {
        ui.set_running(false);
        ui.set_failure(SharedString::new());
        let (close, used_names) = {
            let mut st = self.st.borrow_mut();
            st.run = None;
            let moves = Moves::new(&o.moves);
            let used_names = st.follow(&moves, o.kind == RunKind::Run);
            let moved = |p: &Path| moves.follow(p);
            st.wb.follow(&moved);
            self.model.follow(&moved);
            self.worker.meta.follow(moved);
            // A window that has something to report stays open.
            let close = std::mem::take(&mut st.close_after_run) && o.not_reverted.is_empty() && o.error.is_none();
            (close, used_names)
        };
        if close {
            self.save_all();
            let _ = slint::quit_event_loop();
            return;
        }
        let strings = ui.global::<Strings>();
        let applied = o.error.is_none() && o.done > 0 && o.status != EndStatus::RolledBack;
        let msg = match &o.error {
            Some(e) => e.text().into(),
            None => match (o.kind, o.status) {
                (_, EndStatus::RolledBack) => strings.invoke_rolled_back(),
                (_, EndStatus::Partial) => strings.invoke_partial(o.done as i32, o.skipped as i32),
                (RunKind::Undo, _) => strings.invoke_undone(o.done as i32),
                (RunKind::Run, _) => match self.model.latest().map(|p| p.action) {
                    Some(edict_engine::plan::Action::Copy) => strings.invoke_copied(o.done as i32),
                    Some(edict_engine::plan::Action::MoveTo) => strings.invoke_moved(o.done as i32),
                    _ => strings.invoke_renamed(o.done as i32),
                },
            },
        };
        let undoable = applied && o.kind == RunKind::Run;
        if o.done > 0 {
            {
                let mut st = self.st.borrow_mut();
                match o.kind {
                    RunKind::Run => {
                        st.last_run = undoable.then(|| LastRun { id: o.run_id.clone(), names: used_names });
                    }
                    RunKind::Undo => st.undo_ended(&o),
                }
                st.finished = undoable;
            }
            ui.set_finished_count(if undoable { o.done as i32 } else { 0 });
            // Older edit states name files that have just moved.
            self.reset_history();
        }
        if !o.not_reverted.is_empty() {
            ui.set_replaced_undo(o.replaced.unwrap_or_default().into());
            ui.set_report(report(&strings, &msg, &o.not_reverted));
        }
        // The bar at the bottom says that a rename is done, and offers Undo.
        let shown = if undoable && o.status == EndStatus::Complete { SharedString::new() } else { msg.clone() };
        self.toast_with(shown, if undoable { ToastAction::UndoRun } else { ToastAction::None });
        if o.error.is_none() {
            self.check_restored();
        }
        self.save_workspace();
        self.changed(true);
        if ui.get_history_open() {
            self.load_history();
        }
        if o.error.is_some() {
            // It may have left an interrupted run behind, or been refused
            // because of one.
            self.check_store(Some(msg));
        }
    }

    /// Undoes the run made last in this session. Older ones are undone from
    /// the history.
    pub(super) fn undo_last_run(&self) {
        let last = self.st.borrow().last_run.as_ref().map(|run| run.id.clone());
        match last {
            Some(run_id) => self.start_work(Work::Undo { run_id }),
            None => self.toast(Notice::from(Code::NothingToUndo).text().into()),
        }
    }

    /// Ctrl+Z with no edit left to take back: says so, and offers to undo the
    /// last run instead of doing it.
    pub(super) fn no_more_edits(&self) {
        if self.st.borrow().last_run.is_none() {
            return self.toast(Notice::from(Code::NothingToUndo).text().into());
        }
        if let Some(ui) = self.ui() {
            self.toast_with(ui.global::<Strings>().invoke_no_more_edits(), ToastAction::UndoLastRun);
        }
    }

    /// Lets the next rename start.
    pub(super) fn leave_finished(&self) {
        if !std::mem::take(&mut self.st.borrow_mut().finished) {
            return;
        }
        if let Some(ui) = self.ui() {
            ui.set_finished_count(0);
        }
        self.refresh_can_rename();
    }

    /// Takes files off the restored list that are gone, and finds the others
    /// under the names their folders have now. Waits for an interrupted run to
    /// end: its files may only have other names.
    fn check_restored(&self) {
        if !std::mem::take(&mut self.st.borrow_mut().restored) {
            return;
        }
        let listed = self.st.borrow().inputs().paths.clone();
        self.background(
            move || {
                let found = resolve_inputs(&listed).into_iter().map(|p| p.symlink_metadata().is_ok().then_some(p));
                listed.iter().cloned().zip(found).collect()
            },
            |c, on_disk: HashMap<PathBuf, Option<PathBuf>>| c.relist(&on_disk),
        );
    }

    fn relist(&self, on_disk: &HashMap<PathBuf, Option<PathBuf>>) {
        if on_disk.iter().all(|(listed, found)| found.as_ref() == Some(listed)) {
            return;
        }
        {
            let mut st = self.st.borrow_mut();
            let State { session, history, .. } = &mut *st;
            history.states_mut().chain([session]).for_each(|state| state.relist(on_disk));
        }
        self.changed(true);
        self.show_counts();
        let missing = on_disk.values().filter(|found| found.is_none()).count();
        if missing == 0 {
            return;
        }
        // A message on screen matters more.
        if let Some(ui) = self.ui().filter(|ui| ui.get_toast().is_empty()) {
            self.toast(ui.global::<Strings>().invoke_restored_missing(missing as i32));
        }
    }

    /// Offers to finish or roll back an interrupted run, if there is one.
    /// `why` says what went wrong just before.
    pub(super) fn check_store(&self, why: Option<SharedString>) {
        let (dir, keep_runs) = {
            let mut st = self.st.borrow_mut();
            let Some(dir) = st.dirs.as_ref().map(|d| d.data.clone()) else { return };
            st.recovery = true;
            (dir, st.settings.keep_runs)
        };
        self.refresh_can_rename();
        self.background(move || runner::check(&dir, keep_runs), |c, found| c.on_store_checked(found, why));
    }

    fn on_store_checked(&self, found: Option<Interrupted>, why: Option<SharedString>) {
        self.st.borrow_mut().recovery = found.is_some();
        self.refresh_can_rename();
        let Some(run) = found else { return self.check_restored() };
        let Some(ui) = self.ui() else { return };
        let strings = ui.global::<Strings>();
        let folder = |f: &Path| SharedString::from(f.display().to_string());
        ui.set_recovery_stuck(run.obstacle.is_some());
        ui.set_recovery(match (&run.obstacle, why) {
            (Some(Obstacle::NotFound { all: true, folder: f, .. }), _) => {
                strings.invoke_recovery_nothing_found(folder(f))
            }
            (Some(Obstacle::NotFound { files, folder: f, .. }), _) => {
                strings.invoke_recovery_not_found(*files as i32, folder(f))
            }
            (Some(Obstacle::Alike { files }), _) => strings.invoke_recovery_alike(*files as i32),
            (None, why) => {
                let text = strings.invoke_recovery_text(run.applied as i32, run.total as i32);
                why.map_or(text.clone(), |why| format!("{why}\n\n{text}").into())
            }
        });
    }

    pub(super) fn load_history(&self) {
        let Some(dir) = self.st.borrow().dirs.as_ref().map(|d| d.data.clone()) else { return };
        let asked = self.st.borrow_mut().history_request.ask();
        self.latest(
            asked,
            move |_| history_rows(&dir),
            |c, read| {
                let Some(ui) = c.ui() else { return };
                let strings = ui.global::<Strings>();
                let (rows, note) = match read {
                    Ok((rows, 0)) => (rows, SharedString::new()),
                    Ok((rows, unreadable)) => (rows, strings.invoke_history_unreadable(unreadable as i32)),
                    Err(e) => (Vec::new(), strings.invoke_history_failed(Notice::from(e).text().into())),
                };
                ui.set_history(list(rows));
                ui.set_history_note(note);
            },
        );
    }
}

/// How a run ended, with each file that stays although it was to be undone.
fn report(strings: &Strings, result: &str, not_reverted: &[(String, Notice)]) -> SharedString {
    let mut text = format!("{result}\n");
    for (what, why) in not_reverted.iter().take(REPORTED) {
        text += &format!("\n{what}: {}", why.text());
    }
    if let Some(more @ 1..) = not_reverted.len().checked_sub(REPORTED) {
        text += &format!("\n{}", strings.invoke_and_more(more as i32));
    }
    text.into()
}

/// The runs in the store, newest first, and how many can't be read.
fn history_rows(dir: &Path) -> std::io::Result<(Vec<HistoryRow>, usize)> {
    let store = Store::open(dir)?;
    let undone = store.undone()?;
    let runs = store.runs()?;
    let unreadable = runs.iter().filter(|run| run.is_err()).count();
    let mut rows: Vec<HistoryRow> = runs
        .into_iter()
        .filter_map(Result::ok)
        .map(|j| {
            let status = match j.end {
                None => "interrupted",
                Some(EndStatus::Complete) => "complete",
                Some(EndStatus::Partial) => "partial",
                Some(EndStatus::RolledBack) => "rolled-back",
                Some(EndStatus::Abandoned) => "abandoned",
            };
            let is_undone = undone.fully.contains(&j.header.run_id);
            HistoryRow {
                id: j.header.run_id.clone().into(),
                time: j
                    .header
                    .created
                    .to_zoned_datetime(jiff::tz::TimeZone::system())
                    .strftime("%Y-%m-%d %H:%M")
                    .to_string()
                    .into(),
                recipe: recipe_name(&j.header).into(),
                is_undo: j.header.kind == RunKind::Undo,
                renames: j.rename_count() as i32,
                status: status.into(),
                undone: is_undone,
                can_undo: j.in_effect() && !is_undone,
            }
        })
        .collect();
    rows.reverse();
    Ok((rows, unreadable))
}

fn recipe_name(run: &Header) -> &str {
    run.recipe.as_ref().and_then(|recipe| recipe.get("name")?.as_str()).unwrap_or_default()
}
