//! From the session to the preview on screen, and what "Rename" may run.

use edict_engine::plan::Plan;

use super::*;

/// How long to wait for the next edit before a preview is made: not at all when
/// the last preview was quick, as this one is then there before the next key.
pub(super) fn pause(last: Option<Duration>) -> Duration {
    const QUICK: Duration = Duration::from_millis(10);
    if last.is_some_and(|took| took < QUICK) { Duration::ZERO } else { Duration::from_millis(40) }
}

/// How long "Rename" stays on for the preview of an edit.
pub(super) const GRACE: Duration = Duration::from_millis(150);

impl State {
    /// Whether a rename may start, once a preview shows what it does.
    fn may_run(&self) -> bool {
        self.run.is_none() && !self.recovery && !self.finished && !self.has_unusable_text() && self.issues().is_empty()
    }
}

impl Ctx {
    /// Schedules a preview (debounced) and a workspace save.
    pub(super) fn changed(&self, rescan: bool) {
        self.st.borrow_mut().touch(rescan);
        if let Some(ui) = self.ui() {
            ui.global::<Files>().set_busy(true);
        }
        self.refresh_can_rename();
        let c = self.clone();
        let pause = pause(self.model.latest().map(|p| p.took));
        self.debounce.start(TimerMode::SingleShot, pause, move || c.submit());
        let c = self.clone();
        self.save_timer.start(TimerMode::SingleShot, Duration::from_secs(1), move || c.save_workspace());
    }

    /// Looks at the files again, which may have changed behind the app's back.
    /// The preview on screen can still be carried out until the new one takes
    /// its place: a run checks every file before it touches it.
    pub(super) fn rescan(&self) {
        self.st.borrow_mut().rescan();
        self.submit();
    }

    /// The preview job for the current state.
    pub(super) fn job(&self) -> Job {
        // Before borrowing the state: focus_path reads it too.
        let focus = self.focus_path();
        let st = self.st.borrow();
        st.job(focus, if st.mode == 1 { st.wb.stop_at } else { None })
    }

    pub(super) fn submit(&self) {
        let job = self.job();
        if job.inputs.paths.is_empty() {
            self.reset_preview();
            self.show_counts();
            if let Some(ui) = self.ui() {
                ui.global::<Files>().set_busy(false);
            }
            return;
        }
        self.worker.submit(job);
    }

    pub(super) fn on_preview(&self, p: Preview) {
        if p.generation != self.st.borrow().generation() {
            return; // outdated
        }
        let Some(ui) = self.ui() else { return };
        let s = ui.global::<Strings>();
        let mut parts: Vec<String> = Vec::new();
        if p.not_matching > 0 {
            parts.push(s.invoke_not_matching(p.not_matching as i32).into());
        }
        if p.hidden_skipped > 0 {
            parts.push(s.invoke_hidden_skipped(p.hidden_skipped as i32).into());
        }
        if p.scan_errors > 0 {
            parts.push(s.invoke_unreadable(p.scan_errors as i32).into());
        }
        if p.when_dropped > 0 {
            parts.push(s.invoke_when_dropped(p.when_dropped as i32).into());
        }
        if p.discovered > 0 {
            parts.push(s.invoke_companions_found(p.discovered as i32).into());
        }
        if !p.broken_links.is_empty() {
            parts.push(s.invoke_broken_links(p.broken_links.len() as i32).into());
        }
        if let Some(issue) = &p.error {
            parts.push(issue_line(&s, &p.recipe, issue).into());
        }
        let note = SharedString::from(parts.join(" · "));
        ui.set_rename_action(match p.action {
            edict_engine::plan::Action::Rename => 0,
            edict_engine::plan::Action::MoveTo => 1,
            edict_engine::plan::Action::Copy => 2,
        });
        ui.global::<Files>().set_progress(SharedString::new());
        self.st.borrow_mut().trace = p.trace.clone();
        let p = Arc::new(p);
        self.change_rows(|model| model.set(p.clone()));
        self.find_apart(p.clone());
        let first = self.model.source(0);
        {
            let mut st = self.st.borrow_mut();
            if st.mode == 1 {
                let present: HashSet<&Path> = p.plan.rows.iter().map(|r| r.source.as_path()).collect();
                st.wb.prune(&|p| present.contains(p));
                if st.wb.focus.is_none()
                    && let Some(f) = first
                {
                    st.wb.show(f);
                }
            }
        }
        self.refresh_result();
        self.refresh_tokens();
        ui.global::<Files>().set_note(note);
        ui.global::<Files>().set_busy(false);
        self.show_counts();
        self.refresh_workbench();
        self.hint_at_inspect(&ui);
    }

    /// Tells once that a double-click follows a file through the steps: when
    /// there are steps to follow, and no other message is on screen.
    fn hint_at_inspect(&self, ui: &AppWindow) {
        let due = {
            let st = self.st.borrow();
            !st.settings.layout.workbench_hint_seen
                && st.dirs.is_some()
                && st.mode == 0
                && !st.finished
                && !st.recipe.steps.is_empty()
                && ui.get_toast().is_empty()
                && ui.global::<Files>().get_count_changes() > 0
        };
        if !due {
            return;
        }
        self.st.borrow_mut().settings.layout.workbench_hint_seen = true;
        self.save_settings();
        self.toast(ui.global::<Strings>().invoke_workbench_hint());
    }

    pub(super) fn on_trace(&self, t: TraceResult) {
        if t.generation != self.st.borrow().generation() {
            return;
        }
        self.st.borrow_mut().trace = t.trace;
        self.refresh_result();
        self.refresh_workbench();
    }

    pub(super) fn on_progress(&self, p: Progress) {
        if p.generation != self.st.borrow().generation() {
            return;
        }
        let Some(ui) = self.ui() else { return };
        let text = if p.done >= p.total {
            SharedString::new()
        } else {
            ui.global::<Strings>().invoke_reading_meta(p.done as i32, p.total as i32)
        };
        ui.global::<Files>().set_progress(text);
    }

    pub(super) fn show_counts(&self) {
        let Some(ui) = self.ui() else { return };
        self.refresh_goals();
        self.refresh_problems();
        self.refresh_cond_notes();
        self.refresh_selection();
        let c = self.model.counts();
        let files = ui.global::<Files>();
        files.set_count_all(c.all as i32);
        files.set_count_changes(c.changes as i32);
        files.set_count_problems(c.problems as i32);
        files.set_count_unchanged(c.unchanged as i32);
        files.set_has_items(!self.st.borrow().inputs().paths.is_empty());
        let (runs, left_out) = self.model.latest().map_or((0, 0), |p| p.run_counts());
        files.set_count_runs(runs as i32);
        files.set_count_left_out(left_out as i32);
        self.refresh_can_rename();
    }

    /// What "Rename" carries out: the plan for the files and the recipe as they
    /// are, without the files that have a problem.
    pub(super) fn runnable_plan(&self) -> Option<Arc<Plan>> {
        let st = self.st.borrow();
        if !st.may_run() {
            return None;
        }
        self.model.latest().filter(|p| p.generation == st.generation())?.runnable.clone()
    }

    /// Nothing but the preview of the latest edit keeps "Rename" from running.
    fn awaits_preview(&self) -> bool {
        let st = self.st.borrow();
        st.may_run() && self.model.latest().is_some_and(|p| p.generation != st.generation())
    }

    /// Turns "Rename" on or off. While only the preview of an edit is missing
    /// it stays on for a moment, so it doesn't flicker with every key; pressing
    /// it then does nothing (see [`Ctx::runnable_plan`]).
    pub(super) fn refresh_can_rename(&self) {
        let Some(ui) = self.ui() else { return };
        let ready = self.runnable_plan().is_some();
        if !ready && ui.get_can_rename() && self.awaits_preview() {
            if !self.rename_timer.running() {
                let c = self.clone();
                self.rename_timer.start(TimerMode::SingleShot, GRACE, move || {
                    if let Some(ui) = c.ui() {
                        ui.set_can_rename(c.runnable_plan().is_some());
                    }
                });
            }
            return;
        }
        self.rename_timer.stop();
        ui.set_can_rename(ready);
    }
}
