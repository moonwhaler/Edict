//! Callbacks: run.

use super::*;

impl Ctx {
    /// The recipe of the preview for the run's journal, under the name it is
    /// shown with: the history lists it.
    pub(super) fn recipe_to_record(&self) -> Option<serde_json::Value> {
        let ui = self.ui()?;
        let name = shown_name(&ui.global::<Strings>(), &self.st.borrow()).into();
        let recipe = Recipe { name, ..(*self.model.latest()?.recipe).clone() };
        serde_json::to_value(recipe).ok()
    }
}

pub(super) fn wire_run(ui: &AppWindow, ctx: &Ctx) {
    // Running
    on!(ctx, ui.on_rename, |c| {
        let Some(plan) = c.runnable_plan() else { return };
        c.start_work(Work::Run { ops: plan.ops.clone(), recipe: c.recipe_to_record() });
    });
    on!(ctx, ui.on_cancel_run, |c| {
        if let Some(h) = &c.st.borrow().run {
            h.cancel.store(true, Ordering::SeqCst);
        }
    });
    on!(ctx, ui.on_failure_choice, |c, i| {
        let choice = match i {
            0 => Choice::Retry,
            1 => Choice::Skip,
            _ => Choice::Rollback,
        };
        if let Some(h) = &c.st.borrow().run {
            let _ = h.choices.send(choice);
        }
        if let Some(ui) = c.ui() {
            ui.set_failure(SharedString::new());
        }
    });
    on!(ctx, ui.on_recovery_choice, |c, i| {
        if let Some(ui) = c.ui() {
            ui.set_recovery(SharedString::new());
        }
        let work = match i {
            0 => Work::Recover { resume: true },
            1 => Work::Recover { resume: false },
            2 => return c.check_store(None),
            _ => Work::FinishWithout,
        };
        c.st.borrow_mut().recovery = false;
        c.start_work(work);
    });
    on!(ctx, ui.on_rename_back_anyway, |c, run_id| {
        c.start_work(Work::UndoReplaced { run_id: run_id.to_string() });
    });
    on!(ctx, ui.on_undo_last_run, |c| {
        c.undo_last_run();
    });
    on!(ctx, ui.on_rename_again, |c| {
        c.leave_finished();
    });
    // Ctrl+Z takes back the latest edit. It never goes on to files on the
    // disk by itself.
    on!(ctx, ui.on_undo_edit, |c| {
        if !c.step_history(true) {
            c.no_more_edits();
        }
    });
    on!(ctx, ui.on_redo_edit, |c| {
        c.step_history(false);
    });
    on!(ctx, ui.on_toast_held_changed, |c| c.time_toast());
    on!(ctx, ui.on_toast_dismiss, |c| {
        if let Some(ui) = c.ui() {
            ui.set_toast(SharedString::new());
        }
    });
    on!(ctx, ui.on_open_history, |c| {
        c.load_history();
        if let Some(ui) = c.ui() {
            ui.set_history_open(true);
        }
    });
    on!(ctx, ui.on_close_history, |c| {
        if let Some(ui) = c.ui() {
            ui.set_history_open(false);
        }
    });
    on!(ctx, ui.on_undo_run, |c, id| {
        c.start_work(Work::Undo { run_id: id.to_string() });
    });

    // Settings
    on!(ctx, ui.on_open_settings, |c| {
        if let Some(ui) = c.ui() {
            ui.set_settings_open(true);
        }
    });
    on!(ctx, ui.on_close_settings, |c| {
        if let Some(ui) = c.ui() {
            ui.set_settings_open(false);
        }
    });
    on!(ctx, ui.on_density_changed, |c, i| {
        let d = i.clamp(0, 2);
        if let Some(ui) = c.ui() {
            ui.global::<Theme>().set_density(d);
        }
        c.st.borrow_mut().settings.density = d;
        c.save_settings();
    });
    on!(ctx, ui.on_theme_changed, |c, i| {
        c.st.borrow_mut().settings.theme = i;
        if let Some(ui) = c.ui() {
            ui.global::<Theme>().set_mode(i);
            ui.set_theme_mode(i);
        }
        c.save_settings();
    });
    on!(ctx, ui.on_language_changed, |c, i| {
        let code = language::code_at(i);
        c.st.borrow_mut().settings.language = code.to_owned();
        // A named language applies at once; "system" from the next start.
        if !code.is_empty() {
            let _ = slint::select_bundled_translation(code);
        }
        if let Some(ui) = c.ui() {
            language::show(&ui, code);
        }
        c.save_settings();
        // Texts made in Rust (summaries, notes) are written again.
        c.refresh_recipe();
        c.show_counts();
    });
    on!(ctx, ui.on_keep_runs_changed, |c, t| {
        if let Ok(n) = t.trim().parse::<usize>() {
            c.st.borrow_mut().settings.keep_runs = n.max(1);
            c.save_settings();
        }
    });

    // Closing during a run stops it and rolls back; the app quits afterwards.
    {
        let c = ctx.clone();
        ui.window().on_close_requested(move || {
            c.discard_guard(Pending::Close);
            slint::CloseRequestResponse::KeepWindowShown
        });
    }
}
