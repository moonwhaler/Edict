//! Callbacks: recipe.

use edict_engine::steps::StepConfig;

use super::*;

/// Changes a condition through the builder: reads the rows the text stands
/// for, lets `change` edit them, and writes the text back the usual way.
/// `key` is "filter.when" for the recipe's filter, else the selected step's.
fn change_condition(c: &Ctx, key: &str, typing: bool, change: impl FnOnce(&mut crate::cond_edit::Simple)) {
    let filter = key == "filter.when";
    let (step, text) = {
        let st = c.st.borrow();
        let step = st.selected_step;
        let text = if filter {
            st.recipe.filter.when.clone().unwrap_or_default()
        } else {
            match st.recipe.steps.get(step.max(0) as usize) {
                Some(s) if step >= 0 => s.when().unwrap_or_default().to_owned(),
                _ => return,
            }
        };
        (step, text)
    };
    let Some(mut rows) = crate::cond_edit::parse(&text) else { return };
    change(&mut rows);
    let text = Edit::Text(crate::cond_edit::write(&rows));
    let done = {
        let mut st = c.st.borrow_mut();
        if filter {
            recipe_edit::apply_option(&mut st.recipe, key, text).is_ok()
        } else {
            recipe_edit::apply(&mut st.recipe, step as usize, "when", text).is_ok()
        }
    };
    if done {
        c.st.borrow_mut().history.typing = typing;
        c.edited(Change::Setting);
    }
}

/// Moves step `from` into gap `slot`; the selection stays on its step.
fn move_step(c: &Ctx, from: i32, slot: i32) {
    {
        let mut st = c.st.borrow_mut();
        let (Ok(from), Ok(slot)) = (usize::try_from(from), usize::try_from(slot)) else { return };
        let Some(to) = recipe_edit::move_to(&mut st.recipe.steps, from, slot) else { return };
        // Dropped between two steps of a group it joins; moved away from its
        // own group it leaves.
        recipe_edit::settle_group(&mut st.recipe, to);
        st.selected_step = recipe_edit::follow_move(st.selected_step, from, to);
        st.wb.step_moved(from, to);
    }
    c.edited(Change::Recipe);
}

/// Two settings shown with the recipe belong to the app, not the file.
fn edit_check(c: &Ctx, key: &str, e: Edit) {
    {
        let mut st = c.st.borrow_mut();
        match (key, e) {
            ("run.policy", Edit::Choice(i)) => st.checks.policy = i as i32,
            ("run.portable", Edit::Switch(v)) => st.checks.portable = v,
            _ => return,
        }
    }
    c.edited(Change::Checks);
}

/// An edit made in either form: of one of the recipe's settings when the key
/// has a dot, else of one of the selected step's. `typing`: with the keyboard,
/// one letter after the other.
pub(super) fn edit_field(c: &Ctx, key: &str, e: Edit, typing: bool) {
    if key.starts_with("run.") {
        return edit_check(c, key, e);
    }
    let of_step = !key.contains('.');
    let step = if of_step { c.st.borrow().selected_step } else { -1 };
    if of_step && step < 0 {
        return;
    }
    let typed = match &e {
        Edit::Text(t) => Some(t.clone()),
        _ => None,
    };
    let place = (step, key.to_owned());
    let result = {
        let mut st = c.st.borrow_mut();
        if of_step {
            recipe_edit::apply(&mut st.recipe, step as usize, key, e)
        } else {
            recipe_edit::apply_option(&mut st.recipe, key, e)
        }
    };
    match (result, typed) {
        (Ok(()), typed) => {
            {
                let mut st = c.st.borrow_mut();
                st.refused.remove(&place);
                // Another place in the name takes another number, or none.
                if key == "position" {
                    st.refused.remove(&(step, "index".into()));
                }
                st.history.typing = typing;
                if matches!(key, "format" | "custom_format") {
                    st.typed_format = typed;
                }
            }
            c.edited(Change::Setting);
        }
        (Err(why), Some(text)) if typing => {
            {
                let mut st = c.st.borrow_mut();
                st.refused.insert(place, text, why);
                st.history.refused_last = true;
            }
            c.leave_finished();
            c.refresh_recipe();
            c.refresh_can_rename();
        }
        // Picked, not typed: the setting stays as it was.
        (Err(why), _) => c.toast(why.text().into()),
    }
}

fn wire_fields(ui: &AppWindow, ctx: &Ctx) {
    let fields = ui.global::<Fields>();
    on!(ctx, fields.on_edited, |c, key, text| edit_field(&c, &key, Edit::Text(text.to_string()), true));
    on!(ctx, fields.on_toggled, |c, key, on| edit_field(&c, &key, Edit::Switch(on), false));
    on!(ctx, fields.on_chosen, |c, key, i| edit_field(&c, &key, Edit::Choice(i.max(0) as usize), false));
    on!(ctx, fields.on_pick, |c, key| {
        // The lookup table is a file; everything else picked here a folder.
        let table = key == "lookup.file";
        let recipe = c.st.borrow().document();
        let done = move |c: &Ctx, picked: rfd::FileHandle| {
            // Another recipe may have been opened behind the dialog.
            if c.st.borrow().document() == recipe {
                edit_field(c, &key, Edit::Text(picked.path().display().to_string()), false);
            }
        };
        if table {
            c.pick(rfd::AsyncFileDialog::new().add_filter("CSV", &["csv", "tsv", "txt"]).pick_file(), done);
        } else {
            c.pick(rfd::AsyncFileDialog::new().pick_folder(), done);
        }
    });
    on!(ctx, fields.on_insert, |c, key, token| {
        let i = c.st.borrow().selected_step;
        if i >= 0 && recipe_edit::insert_token(&mut c.st.borrow_mut().recipe, i as usize, &key, &token).is_ok() {
            c.edited(Change::Setting);
        }
    });
}

/// Puts the selected step's text where it was picked in the example's name.
fn pick_place(c: &Ctx, at: i32, by_key: bool) {
    let Some(ui) = c.ui() else { return };
    let place = ui.global::<Place>();
    let (first, last) = (place.get_first(), place.get_last());
    let changed = {
        let mut st = c.st.borrow_mut();
        let selected = st.selected_step;
        let step = usize::try_from(selected).ok().and_then(|i| st.recipe.steps.get_mut(i));
        let Some(StepConfig::Insert(step)) = step else { return };
        let changed = recipe_edit::pick(step, (at - first) as usize, (last - first) as usize, by_key);
        let refused = st.refused.remove(&(selected, "index".into()));
        changed || refused
    };
    if changed {
        c.st.borrow_mut().history.typing = by_key;
        c.edited(Change::Setting);
    }
}

fn wire_conditions(ui: &AppWindow, ctx: &Ctx) {
    use crate::cond_edit::{Row, ops_for};
    let conditions = ui.global::<Conditions>();
    conditions.set_tokens(list(cond_tokens().into_iter().map(SharedString::from)));
    on!(ctx, conditions.on_add, |c, key| {
        // Start from something true for the selected file: its own extension.
        let ext = c
            .focus_path()
            .and_then(|p| p.extension().map(|e| e.to_string_lossy().to_lowercase()))
            .unwrap_or_else(|| "jpg".into());
        change_condition(&c, &key, false, |s| s.rows.push(Row { token: "ext".into(), op: "is", value: ext }));
    });
    on!(ctx, conditions.on_use_like, |c, key, index| {
        if let Some(row) = c.like_row(index) {
            change_condition(&c, &key, false, |s| s.rows.push(row));
        }
    });
    on!(ctx, conditions.on_remove, |c, key, row| {
        change_condition(&c, &key, false, |s| {
            if (row as usize) < s.rows.len() {
                s.rows.remove(row as usize);
            }
        });
    });
    on!(ctx, conditions.on_set_token, |c, key, row, token| {
        change_condition(&c, &key, false, |s| {
            let Some(r) = s.rows.get_mut(row.max(0) as usize) else { return };
            r.token = token.to_string();
            // A comparison the new value can't do falls back to "is".
            if !ops_for(&r.token).contains(&r.op) {
                r.op = "is";
            }
            r.value.clear();
        });
    });
    on!(ctx, conditions.on_set_op, |c, key, row, op| {
        change_condition(&c, &key, false, |s| {
            let Some(r) = s.rows.get_mut(row.max(0) as usize) else { return };
            if let Some(op) = ops_for(&r.token).iter().find(|o| **o == op.as_str()) {
                r.op = op;
            }
        });
    });
    on!(ctx, conditions.on_set_value, |c, key, row, value| {
        change_condition(&c, &key, true, |s| {
            if let Some(r) = s.rows.get_mut(row.max(0) as usize) {
                r.value = value.to_string();
            }
        });
    });
    on!(ctx, conditions.on_set_any, |c, key, any| change_condition(&c, &key, false, |s| s.any = any));
}

/// Asks for the name to save the recipe under.
fn ask_name(c: &Ctx) {
    let Some(ui) = c.ui() else { return };
    c.st.borrow_mut().prompt = Some(Prompt::SaveAs);
    ui.set_prompt_value(shown_name(&ui.global::<Strings>(), &c.st.borrow()));
    ui.set_prompt_title(ui.global::<Strings>().invoke_save_as_title());
}

pub(super) fn wire_recipe(ui: &AppWindow, ctx: &Ctx) {
    let recipe = ui.global::<CurrentRecipe>();
    let options = ui.global::<OptionsForm>();
    let library = ui.global::<Library>();

    wire_conditions(ui, ctx);
    wire_fields(ui, ctx);
    let place = ui.global::<Place>();
    on!(ctx, place.on_picked, |c, at, by_key| pick_place(&c, at, by_key));

    // Recipe and library
    on!(ctx, recipe.on_open, |c, i| {
        let entry = c.st.borrow().library.get(i as usize).cloned();
        if let Some(entry) = entry {
            c.discard_guard(Pending::Load(Box::new(entry)));
        }
    });
    on!(ctx, recipe.on_new, |c| {
        c.discard_guard(Pending::New);
    });
    on!(ctx, ui.on_confirm_done, |c, ok| {
        if let Some(ui) = c.ui() {
            ui.set_confirm_text(SharedString::new());
        }
        let pending = c.st.borrow_mut().pending.take();
        match (ok, pending) {
            (true, Some(p)) => c.perform(p),
            _ => c.refresh_recipe(),
        }
    });
    on!(ctx, options.on_toggle, |c| {
        {
            let mut st = c.st.borrow_mut();
            st.options_open = !st.options_open;
        }
        c.refresh_recipe();
    });
    on!(ctx, recipe.on_save, |c| {
        if !c.ready_to_save() {
            return;
        }
        let path = c.st.borrow().source().map(Path::to_path_buf);
        match path {
            Some(p) => c.save_to_source(p),
            None => ask_name(&c),
        }
    });
    on!(ctx, recipe.on_save_as, |c| {
        if c.ready_to_save() {
            ask_name(&c);
        }
    });
    on!(ctx, recipe.on_save_preset, |c, i| {
        c.st.borrow_mut().prompt = Some(Prompt::Preset(i as usize));
        if let Some(ui) = c.ui() {
            let kind = c.st.borrow().recipe.steps.get(i as usize).map(recipe_edit::kind_of).unwrap_or("");
            let title = ui.global::<Strings>().invoke_step_title(kind.into());
            ui.set_prompt_value(title);
            ui.set_prompt_title(ui.global::<Strings>().invoke_preset_title());
        }
    });
    on!(ctx, ui.on_prompt_done, |c, ok| {
        let prompt = c.st.borrow_mut().prompt.take();
        let Some(ui) = c.ui() else { return };
        let value = ui.get_prompt_value().to_string();
        ui.set_prompt_title(SharedString::new());
        if !ok || value.trim().is_empty() {
            return;
        }
        if let Some(p) = &prompt
            && c.group_named(p, &value)
        {
            return;
        }
        let Some(dirs) = c.st.borrow().dirs.as_ref().map(|d| (d.recipes(), d.presets())) else { return };
        match prompt {
            Some(Prompt::SaveAs) => {
                if c.st.borrow().recipe.name != value.trim() {
                    c.st.borrow_mut().recipe.name = value.trim().to_owned();
                    c.checkpoint();
                }
                let path = library::new_path(&dirs.0, value.trim());
                c.save(path);
            }
            Some(Prompt::Preset(i)) => {
                let step = c.st.borrow().recipe.steps.get(i).cloned();
                if let Some(step) = step {
                    if let Err(e) = library::save_preset(&dirs.1, value.trim(), &step) {
                        c.not_saved(value.trim(), &e);
                    }
                    c.reload_library();
                    c.refresh_recipe();
                }
            }
            // Group names were handled above.
            Some(Prompt::NewGroup(_) | Prompt::RenameGroup(_)) | None => {}
        }
    });
    on!(ctx, library.on_search, |c, query| {
        let Some(ui) = c.ui() else { return };
        let s = ui.global::<Strings>();
        // Group titles are left out: "Numbers & dates" would make every
        // step of that group match "date".
        let text = |_group: &str, kind: &str| {
            format!(
                "{} {} {}",
                s.invoke_step_title(kind.into()),
                s.invoke_step_hint(kind.into()),
                s.invoke_step_example(kind.into())
            )
        };
        let items = recipe_edit::search_library(&query, &text)
            .into_iter()
            .map(|(group, kind)| LibraryItem { group: group.into(), kind: kind.into() });
        let library = ui.global::<Library>();
        library.set_items(list(items));
        library.set_filtered(!query.trim().is_empty());
    });
    on!(ctx, recipe.on_select_step, |c, i| {
        {
            let mut st = c.st.borrow_mut();
            st.selected_step = i;
            st.typed_format = None;
        }
        c.refresh_recipe();
    });
    on!(ctx, recipe.on_toggle_step, |c, i, v| {
        recipe_edit::set_enabled(&mut c.st.borrow_mut().recipe, i as usize, v);
        c.edited(Change::Recipe);
    });
    on!(ctx, recipe.on_move_step_to, |c, from, slot| {
        move_step(&c, from, slot);
    });
    on!(ctx, recipe.on_move_step, |c, i, d| {
        move_step(&c, i, if d < 0 { i - 1 } else { i + 2 });
    });
    on!(ctx, recipe.on_delete_step, |c, i| {
        {
            let mut st = c.st.borrow_mut();
            if (i as usize) < st.recipe.steps.len() {
                st.recipe.steps.remove(i as usize);
                st.wb.step_removed(i as usize);
            }
            st.selected_step = -1;
        }
        c.edited(Change::Recipe);
    });
    on!(ctx, recipe.on_duplicate_step, |c, i| {
        {
            let mut st = c.st.borrow_mut();
            if let Some(s) = st.recipe.steps.get(i as usize).cloned() {
                st.recipe.steps.insert(i as usize + 1, s);
                st.wb.step_inserted(i as usize + 1);
                st.selected_step = i + 1;
            }
        }
        c.edited(Change::Recipe);
    });
    on!(ctx, library.on_add_step, |c, kind| {
        if let Some(step) = recipe_edit::new_step(&kind) {
            let mut st = c.st.borrow_mut();
            st.recipe.steps.push(step);
            st.selected_step = st.recipe.steps.len() as i32 - 1;
        }
        c.edited(Change::Recipe);
    });
    on!(ctx, library.on_add_preset, |c, i| {
        {
            let mut st = c.st.borrow_mut();
            if let Some(p) = st.presets.get(i as usize).cloned() {
                st.recipe.steps.push(p.step);
                st.selected_step = st.recipe.steps.len() as i32 - 1;
            }
        }
        c.edited(Change::Recipe);
    });
    on!(ctx, recipe.on_param_edited, |c, id, v| {
        {
            let mut st = c.st.borrow_mut();
            st.set_param(id.to_string(), v.to_string());
            st.history.typing = true;
        }
        c.edited(Change::Files);
    });
}
