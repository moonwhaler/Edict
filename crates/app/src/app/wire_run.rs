//! Callbacks: run.

use super::*;

pub(super) fn wire_run(ui: &AppWindow, ctx: &Ctx) {
    macro_rules! on {
        ($name:ident, |$c:ident $(, $arg:ident)*| $body:block) => {{
            let $c = ctx.clone();
            ui.$name(move |$($arg),*| $body);
        }};
    }

    // Run settings
    on!(on_policy_changed, |c, i| {
        c.st.borrow_mut().settings.policy = i;
        if let Some(ui) = c.ui() {
            ui.set_policy(i);
        }
        c.checkpoint();
        c.refresh_recipe();
        c.save_settings();
        c.changed(false);
    });
    on!(on_portable_changed, |c, v| {
        c.st.borrow_mut().settings.portable = v;
        if let Some(ui) = c.ui() {
            ui.set_portable(v);
        }
        c.checkpoint();
        c.refresh_recipe();
        c.save_settings();
        c.changed(false);
    });

    // Running
    on!(on_rename, |c| {
        let Some(p) = c.model.latest() else { return };
        if !p.plan.is_clean() || p.plan.ops.is_empty() || p.stop_after.is_some() {
            return;
        }
        let recipe = serde_json::to_value(&c.st.borrow().recipe).ok();
        c.start_work(Work::Run { ops: p.plan.ops.clone(), recipe });
    });
    on!(on_cancel_run, |c| {
        if let Some(h) = &c.st.borrow().run {
            h.cancel.store(true, Ordering::SeqCst);
        }
    });
    on!(on_failure_choice, |c, i| {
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
    on!(on_recovery_choice, |c, i| {
        if let Some(ui) = c.ui() {
            ui.set_recovery(SharedString::new());
        }
        c.start_work(Work::Recover { resume: i == 0 });
    });
    let undo_last = |c: &Ctx| {
        let id = c.st.borrow().last_run.clone().or_else(|| {
            let st = c.st.borrow();
            let store = Store::open(&st.dirs.as_ref()?.data).ok()?;
            let undone = store.undone().ok()?;
            store
                .journals()
                .ok()?
                .into_iter()
                .filter_map(Result::ok)
                .rev()
                .find(|j| {
                    j.header.kind == RunKind::Run
                        && j.end.is_some()
                        && !j.applied().is_empty()
                        && !undone.contains(&j.header.run_id)
                })
                .map(|j| j.header.run_id)
        });
        if let Some(id) = id {
            if let Some(ui) = c.ui() {
                ui.set_toast(SharedString::new());
            }
            c.start_work(Work::Undo { run_id: id });
        }
    };
    {
        let c = ctx.clone();
        ui.on_toast_action(move || undo_last(&c));
        let c = ctx.clone();
        ui.on_undo_last(move || undo_last(&c));
    }
    // Ctrl+Z takes back the latest edit; with none left (always the case
    // right after a run), it undoes the last rename run.
    {
        let c = ctx.clone();
        ui.on_undo_edit(move || {
            if !c.step_history(true) {
                undo_last(&c);
            }
        });
    }
    on!(on_redo_edit, |c| {
        c.step_history(false);
    });
    on!(on_toast_dismiss, |c| {
        if let Some(ui) = c.ui() {
            ui.set_toast(SharedString::new());
        }
    });
    on!(on_open_history, |c| {
        c.load_history();
        if let Some(ui) = c.ui() {
            ui.set_history_open(true);
        }
    });
    on!(on_close_history, |c| {
        if let Some(ui) = c.ui() {
            ui.set_history_open(false);
        }
    });
    on!(on_undo_run, |c, id| {
        c.start_work(Work::Undo { run_id: id.to_string() });
    });

    // Settings
    on!(on_open_settings, |c| {
        if let Some(ui) = c.ui() {
            ui.set_settings_open(true);
        }
    });
    on!(on_close_settings, |c| {
        if let Some(ui) = c.ui() {
            ui.set_settings_open(false);
        }
    });
    on!(on_density_changed, |c, i| {
        let d = i.clamp(0, 2);
        if let Some(ui) = c.ui() {
            ui.global::<Theme>().set_density(d);
        }
        c.st.borrow_mut().settings.density = d;
        c.save_settings();
    });
    on!(on_theme_changed, |c, i| {
        c.st.borrow_mut().settings.theme = i;
        if let Some(ui) = c.ui() {
            ui.global::<Theme>().set_mode(i);
            ui.set_theme_mode(i);
        }
        c.save_settings();
    });
    on!(on_language_changed, |c, i| {
        let code = ["", "en", "de"].get(i.max(0) as usize).copied().unwrap_or("");
        c.st.borrow_mut().settings.language = code.to_owned();
        if let Some(ui) = c.ui() {
            ui.set_language(i);
        }
        // A named language applies at once; "system" from the next start.
        if !code.is_empty() {
            let _ = slint::select_bundled_translation(code);
        }
        c.save_settings();
        // Texts made in Rust (summaries, notes) are written again.
        c.refresh_recipe();
        c.show_counts();
    });
    on!(on_keep_runs_changed, |c, t| {
        if let Ok(n) = t.trim().parse::<usize>() {
            c.st.borrow_mut().settings.keep_runs = n.max(1);
            c.save_settings();
        }
    });

    // Closing during a run stops it and rolls back; the app quits afterwards.
    {
        let c = ctx.clone();
        ui.window().on_close_requested(move || {
            c.save_workspace();
            c.remember_window();
            let running = c.st.borrow().run.is_some();
            if running {
                c.st.borrow_mut().close_after_run = true;
                if let Some(h) = &c.st.borrow().run {
                    h.cancel.store(true, Ordering::SeqCst);
                    let _ = h.choices.send(Choice::Rollback);
                }
                return slint::CloseRequestResponse::KeepWindowShown;
            }
            slint::CloseRequestResponse::HideWindow
        });
    }
    let _ = ui.get_rows().row_count();
}
