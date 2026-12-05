//! Callbacks: the Problems panel.

use super::*;
use crate::fixes::{self, Fix};
use crate::recipe_edit::Edit;

pub(super) fn wire_problems(ui: &AppWindow, ctx: &Ctx) {
    let problems = ui.global::<Problems>();
    let c = ctx.clone();
    problems.on_fix(move |group, fix| apply(&c, group.max(0) as usize, fix.max(0) as usize));
    let c = ctx.clone();
    ui.global::<crate::Details>().on_use(move |token| use_value(&c, &token));
    let c = ctx.clone();
    problems.on_opened(move || c.start_trials());
    let c = ctx.clone();
    problems.on_show(move |group| {
        let Some(ui) = c.ui() else { return };
        let Some(files) = c.st.borrow().problem_groups.get(group.max(0) as usize).map(|(files, _)| files.clone())
        else {
            return;
        };
        let problems = ui.global::<Problems>();
        let title = problems
            .get_groups()
            .row_data(group.max(0) as usize)
            .map(|g| ui.global::<Strings>().invoke_cause_title(g.cause, g.arg));
        c.model.show_only(Some(files.into_iter().collect()));
        c.model.set_filter(0);
        ui.set_filter(0);
        problems.set_showing(title.unwrap_or_default());
        problems.set_open(false);
        c.show_counts();
    });
    let c = ctx.clone();
    problems.on_show_all(move || {
        c.model.show_only(None);
        if let Some(ui) = c.ui() {
            ui.global::<Problems>().set_showing(SharedString::new());
        }
        c.show_counts();
    });
}

/// Puts a value picked in the details panel into the name: into the
/// selected step's template when it has one, otherwise as a new step that
/// appends it.
pub(super) fn use_value(c: &Ctx, token: &str) {
    let Some(ui) = c.ui() else { return };
    let date = edict_engine::tokens::find(token).is_some_and(|t| t.kind == edict_engine::value::ValueKind::DateTime);
    let written = if date { format!("{token}:%Y-%m-%d") } else { token.to_owned() };
    {
        let mut st = c.st.borrow_mut();
        let selected = st.selected_step;
        let template_key =
            (selected >= 0).then(|| recipe_edit::fields(&st.recipe, selected as usize)).and_then(|fields| {
                fields.into_iter().find(|f| f.kind == recipe_edit::Kind::Template && !f.hidden).map(|f| f.key)
            });
        let done = match template_key {
            Some(key) => recipe_edit::insert_token(&mut st.recipe, selected as usize, key, &written).is_ok(),
            None => match recipe_edit::new_step("insert") {
                Some(step) => {
                    st.recipe.steps.push(step);
                    let i = st.recipe.steps.len() - 1;
                    st.selected_step = i as i32;
                    recipe_edit::apply(&mut st.recipe, i, "text", Edit::Text(format!(" {{{written}}}"))).is_ok()
                }
                None => false,
            },
        };
        if !done {
            return;
        }
    }
    ui.global::<crate::Details>().set_open(false);
    c.recipe_changed();
    let label = ui.global::<Strings>().invoke_token_label(token.into());
    c.toast_edit(ui.global::<Strings>().invoke_value_added(label));
}

fn apply(c: &Ctx, group: usize, fix: usize) {
    let Some((files, fix)) =
        c.st.borrow()
            .problem_groups
            .get(group)
            .and_then(|(files, fixes)| Some((files.clone(), fixes.get(fix)?.clone())))
    else {
        return;
    };
    let Some(ui) = c.ui() else { return };
    let done = ui.global::<Strings>().invoke_fix_label(fix.id().into(), SharedString::new());
    // Recipe fixes first: they show the step they added or changed.
    let step = fixes::apply_to_recipe(&fix, &mut c.st.borrow_mut().recipe);
    if let Some(step) = step {
        c.st.borrow_mut().selected_step = step as i32;
        c.recipe_changed();
        c.toast_edit(done);
        return;
    }
    let mut rescan = false;
    match &fix {
        Fix::Suffix => {
            c.st.borrow_mut().settings.policy = 2;
            ui.set_policy(2);
            c.save_settings();
        }
        Fix::PortableOff => {
            c.st.borrow_mut().settings.portable = false;
            ui.set_portable(false);
            c.save_settings();
        }
        Fix::Exclude => c.st.borrow_mut().excluded.extend(files),
        Fix::Drop => {
            c.st.borrow_mut().removed.extend(files);
            rescan = true;
        }
        Fix::Rescan => {
            c.worker.fs.invalidate_all();
            c.changed(true);
            return;
        }
        Fix::GoToStep { step } => {
            c.st.borrow_mut().selected_step = *step as i32;
            ui.global::<Problems>().set_open(false);
            c.refresh_recipe();
            return;
        }
        // Handled above; reaching here means the recipe refused the edit.
        _ => return,
    }
    debug_assert!(!fix.navigates());
    c.checkpoint();
    c.refresh_recipe();
    c.changed(rescan);
    c.toast_edit(done);
}
