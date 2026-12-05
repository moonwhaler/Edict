//! Callbacks: the Problems panel.

use super::*;
use crate::fixes::{self, Fix};

pub(super) fn wire_problems(ui: &AppWindow, ctx: &Ctx) {
    let problems = ui.global::<Problems>();
    let c = ctx.clone();
    problems.on_fix(move |group, fix| apply(&c, group.max(0) as usize, fix.max(0) as usize));
    let c = ctx.clone();
    problems.on_show(move |_| {
        c.model.set_filter(2);
        if let Some(ui) = c.ui() {
            ui.set_filter(2);
        }
    });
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
