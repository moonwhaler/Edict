//! Runs, undo and recovery: starting them, following them, their history.

use super::*;
use crate::messages::localize;
use crate::runner::Interrupted;
use crate::session::Moves;

/// Up to this many files are named in a report.
const REPORTED: usize = 10;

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
            Event::Failed { what, error, changed } => {
                let why = if changed { strings.invoke_changed_since_preview().to_string() } else { error };
                ui.set_failure(strings.invoke_op_failed(what.into(), why.into()));
            }
            Event::Done(o) => self.on_run_done(&ui, o),
        }
    }

    fn on_run_done(&self, ui: &AppWindow, o: Outcome) {
        ui.set_running(false);
        ui.set_failure(SharedString::new());
        let close = {
            let mut st = self.st.borrow_mut();
            st.run = None;
            let moves = Moves::new(&o.moves);
            st.follow(&moves, o.kind == RunKind::Run);
            let moved = |p: &Path| moves.follow(p);
            st.wb.follow(&moved);
            self.model.follow(&moved);
            // A window that has something to report stays open.
            std::mem::take(&mut st.close_after_run) && o.not_reverted.is_empty()
        };
        if close {
            self.save_all();
            let _ = slint::quit_event_loop();
            return;
        }
        let strings = ui.global::<Strings>();
        let applied = o.error.is_none() && o.done > 0 && o.status != EndStatus::RolledBack;
        let msg = match &o.error {
            Some(e) => localize(e).into(),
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
            // Older edit states name files that have just moved.
            self.reset_history();
            self.st.borrow_mut().last_run = undoable.then_some(o.run_id);
        }
        if !o.not_reverted.is_empty() {
            ui.set_report(report(&strings, &msg, &o.not_reverted));
        }
        self.toast(msg.clone(), undoable);
        if o.error.is_none() {
            self.drop_missing();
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
        let last = self.st.borrow().last_run.clone();
        match last {
            Some(run_id) => self.start_work(Work::Undo { run_id }),
            None => self.toast(localize("there is nothing to undo").into(), false),
        }
    }

    /// Takes files off the restored list that are gone. Waits for an
    /// interrupted run to end: its files may only have other names.
    fn drop_missing(&self) {
        if !std::mem::take(&mut self.st.borrow_mut().restored) {
            return;
        }
        let missing = self.st.borrow_mut().drop_missing();
        if missing == 0 {
            return;
        }
        self.reset_history();
        self.changed(true);
        // A message on screen matters more.
        if let Some(ui) = self.ui().filter(|ui| ui.get_toast().is_empty()) {
            self.toast(ui.global::<Strings>().invoke_restored_missing(missing as i32), false);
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
        let Some(run) = found else { return self.drop_missing() };
        let Some(ui) = self.ui() else { return };
        let text = ui.global::<Strings>().invoke_recovery_text(run.applied as i32, run.total as i32);
        ui.set_recovery(match why {
            Some(why) => format!("{why}\n\n{text}").into(),
            None => text,
        });
    }

    pub(super) fn load_history(&self) {
        let Some(dir) = self.st.borrow().dirs.as_ref().map(|d| d.data.clone()) else { return };
        let asked = self.st.borrow_mut().history_request.ask();
        self.latest(
            asked,
            move |_| history_rows(&dir),
            |c, rows| {
                if let Some(ui) = c.ui() {
                    ui.set_history(list(rows));
                }
            },
        );
    }
}

/// How a run ended, with each file that stays although it was to be undone.
fn report(strings: &Strings, result: &str, not_reverted: &[(String, String)]) -> SharedString {
    let mut text = format!("{result}\n");
    for (what, why) in not_reverted.iter().take(REPORTED) {
        text += &format!("\n{what}: {}", localize(why));
    }
    if let Some(more @ 1..) = not_reverted.len().checked_sub(REPORTED) {
        text += &format!("\n{}", strings.invoke_and_more(more as i32));
    }
    text.into()
}

/// The runs in the store, newest first.
fn history_rows(dir: &Path) -> Vec<HistoryRow> {
    let Ok(store) = Store::open(dir) else { return Vec::new() };
    let undone = store.undone().unwrap_or_default();
    let mut rows: Vec<HistoryRow> = store
        .runs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(Result::ok)
        .map(|j| {
            let status = match j.end {
                None => "interrupted",
                Some(EndStatus::Complete) => "complete",
                Some(EndStatus::Partial) => "partial",
                Some(EndStatus::RolledBack) => "rolled back",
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
                is_undo: j.header.kind == RunKind::Undo,
                renames: j.rename_count() as i32,
                status: status.into(),
                undone: is_undone,
                can_undo: j.in_effect() && !is_undone,
            }
        })
        .collect();
    rows.reverse();
    rows
}
