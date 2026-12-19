//! Callbacks: run.

use super::*;

pub(super) fn wire_run(ui: &AppWindow, ctx: &Ctx) {
    // Running
    on!(ctx, ui.on_rename, |c| {
        let Some(p) = c.runnable_plan() else { return };
        let recipe = serde_json::to_value(&*p.recipe).ok();
        c.start_work(Work::Run { ops: p.plan.ops.clone(), recipe });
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
        c.st.borrow_mut().recovery = false;
        c.start_work(Work::Recover { resume: i == 0 });
    });
    on!(ctx, ui.on_toast_action, |c| {
        c.undo_last_run();
    });
    // Ctrl+Z takes back the latest edit; with none left (always the case
    // right after a run), it undoes the run made last.
    on!(ctx, ui.on_undo_edit, |c| {
        if !c.step_history(true) {
            c.undo_last_run();
        }
    });
    on!(ctx, ui.on_redo_edit, |c| {
        c.step_history(false);
    });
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
            c.save_all();
            if c.st.borrow().pending_text.is_some() {
                c.discard_guard(Pending::Close);
                return slint::CloseRequestResponse::KeepWindowShown;
            }
            if c.stop_run_to_close() {
                slint::CloseRequestResponse::KeepWindowShown
            } else {
                slint::CloseRequestResponse::HideWindow
            }
        });
    }
}
