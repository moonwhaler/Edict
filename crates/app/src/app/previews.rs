//! From the session to the preview on screen, and what "Rename" may run.

use super::*;

impl Ctx {
    /// Schedules a preview (debounced) and a workspace save.
    pub(super) fn changed(&self, rescan: bool) {
        self.st.borrow_mut().touch(rescan);
        if let Some(ui) = self.ui() {
            ui.global::<Files>().set_busy(true);
        }
        self.refresh_can_rename();
        let c = self.clone();
        self.debounce.start(TimerMode::SingleShot, Duration::from_millis(40), move || c.submit());
        let c = self.clone();
        self.save_timer.start(TimerMode::SingleShot, Duration::from_secs(1), move || c.save_workspace());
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
            self.model.clear();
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
        if let Some(e) = &p.error {
            // "where: why", and the reason is a known one.
            parts.push(match e.split_once(": ") {
                Some((place, why)) => format!("{place}: {}", crate::messages::localize(why)),
                None => e.clone(),
            });
        }
        let note = SharedString::from(parts.join(" · "));
        ui.set_rename_action(match p.action {
            edict_engine::plan::Action::Rename => 0,
            edict_engine::plan::Action::MoveTo => 1,
            edict_engine::plan::Action::Copy => 2,
        });
        ui.global::<Files>().set_progress(SharedString::new());
        self.st.borrow_mut().trace = p.trace.clone();
        let present: HashSet<PathBuf> = p.plan.rows.iter().map(|r| r.source.clone()).collect();
        let p = Arc::new(p);
        self.model.set(p.clone());
        self.find_apart(p);
        let first = self.model.source(0);
        {
            let mut st = self.st.borrow_mut();
            if st.mode == 1 {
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
        self.refresh_can_rename();
    }

    /// The preview "Rename" carries out: the one for the files and the recipe
    /// as they are, when nothing stands in its way.
    pub(super) fn runnable_plan(&self) -> Option<Arc<Preview>> {
        let st = self.st.borrow();
        if st.run.is_some() || st.recovery || st.pending_text.is_some() {
            return None;
        }
        self.model.latest().filter(|p| {
            p.generation == st.generation()
                // "Stop here" shows a partial recipe.
                && p.stop_after.is_none()
                && p.plan.is_clean()
                && !p.plan.ops.is_empty()
                && st.issues().is_empty()
        })
    }

    pub(super) fn refresh_can_rename(&self) {
        if let Some(ui) = self.ui() {
            ui.set_can_rename(self.runnable_plan().is_some());
        }
    }
}
