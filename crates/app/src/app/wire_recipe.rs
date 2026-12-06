//! Callbacks: recipe.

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
        c.recipe_changed();
        if filter {
            // The filter decides which items exist: scan again.
            c.changed(true);
        }
    }
}

pub(super) fn wire_recipe(ui: &AppWindow, ctx: &Ctx) {
    {
        use crate::cond_edit::{Row, ops_for};
        let conditions = ui.global::<crate::Conditions>();
        conditions.set_tokens(ModelRc::new(VecModel::from(
            cond_tokens().into_iter().map(SharedString::from).collect::<Vec<_>>(),
        )));
        let c = ctx.clone();
        conditions.on_add(move |key| {
            // Start from something true for the selected file: its own extension.
            let ext = c
                .focus_path()
                .and_then(|p| p.extension().map(|e| e.to_string_lossy().to_lowercase()))
                .unwrap_or_else(|| "jpg".into());
            change_condition(&c, &key, false, |s| s.rows.push(Row { token: "ext".into(), op: "is", value: ext }));
        });
        let c = ctx.clone();
        conditions.on_use_like(move |key, index| {
            if let Some(row) = c.like_row(index) {
                change_condition(&c, &key, false, |s| s.rows.push(row));
            }
        });
        let c = ctx.clone();
        conditions.on_remove(move |key, row| {
            change_condition(&c, &key, false, |s| {
                if (row as usize) < s.rows.len() {
                    s.rows.remove(row as usize);
                }
            });
        });
        let c = ctx.clone();
        conditions.on_set_token(move |key, row, token| {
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
        let c = ctx.clone();
        conditions.on_set_op(move |key, row, op| {
            change_condition(&c, &key, false, |s| {
                let Some(r) = s.rows.get_mut(row.max(0) as usize) else { return };
                if let Some(op) = ops_for(&r.token).iter().find(|o| **o == op.as_str()) {
                    r.op = op;
                }
            });
        });
        let c = ctx.clone();
        conditions.on_set_value(move |key, row, value| {
            change_condition(&c, &key, true, |s| {
                if let Some(r) = s.rows.get_mut(row.max(0) as usize) {
                    r.value = value.to_string();
                }
            });
        });
        let c = ctx.clone();
        conditions.on_set_any(move |key, any| change_condition(&c, &key, false, |s| s.any = any));
    }
    macro_rules! on {
        ($name:ident, |$c:ident $(, $arg:ident)*| $body:block) => {{
            let $c = ctx.clone();
            ui.$name(move |$($arg),*| $body);
        }};
    }

    // Recipe and library
    on!(on_library_selected, |c, i| {
        c.discard_guard(Pending::Load(i as usize));
    });
    on!(on_new_recipe, |c| {
        c.discard_guard(Pending::New);
    });
    on!(on_confirm_done, |c, ok| {
        if let Some(ui) = c.ui() {
            ui.set_confirm_text(SharedString::new());
        }
        let pending = c.st.borrow_mut().pending.take();
        match (ok, pending) {
            (true, Some(p)) => c.perform(p),
            _ => c.refresh_recipe(),
        }
    });
    on!(on_toggle_options, |c| {
        {
            let mut st = c.st.borrow_mut();
            st.options_open = !st.options_open;
        }
        c.refresh_recipe();
    });
    let option = |c: &Ctx, key: &str, e: Edit| {
        // Two settings shown with the recipe belong to the app, not the file.
        match (key, &e) {
            ("run.policy", Edit::Choice(i)) => {
                c.st.borrow_mut().settings.policy = *i as i32;
                if let Some(ui) = c.ui() {
                    ui.set_policy(*i as i32);
                }
            }
            ("run.portable", Edit::Switch(v)) => {
                c.st.borrow_mut().settings.portable = *v;
                if let Some(ui) = c.ui() {
                    ui.set_portable(*v);
                }
            }
            _ => {}
        }
        if key.starts_with("run.") {
            c.checkpoint();
            c.save_settings();
            c.refresh_recipe();
            c.changed(false);
            return;
        }
        if recipe_edit::apply_option(&mut c.st.borrow_mut().recipe, key, e).is_ok() {
            c.recipe_changed();
            // The filter decides which items exist: scan again.
            if key.starts_with("filter.") {
                c.changed(true);
            }
        }
    };
    {
        let c = ctx.clone();
        ui.on_option_edited(move |k, v| option(&c, &k, Edit::Text(v.to_string())));
        let c = ctx.clone();
        ui.on_option_toggled(move |k, v| option(&c, &k, Edit::Switch(v)));
        let c = ctx.clone();
        ui.on_option_chosen(move |k, i| option(&c, &k, Edit::Choice(i.max(0) as usize)));
        let c = ctx.clone();
        ui.on_option_pick(move |k| {
            // The lookup table is a file; everything else picked here a folder.
            let picked = if k == "lookup.file" {
                rfd::FileDialog::new().add_filter("CSV", &["csv", "tsv", "txt"]).pick_file()
            } else {
                rfd::FileDialog::new().pick_folder()
            };
            if let Some(path) = picked {
                option(&c, &k, Edit::Text(path.display().to_string()));
            }
        });
    }
    on!(on_cancel_preview, |c| {
        c.worker.cancel();
        if let Some(ui) = c.ui() {
            ui.set_progress_meta(SharedString::new());
            ui.set_busy(false);
        }
    });
    on!(on_insert_token, |c, key, token| {
        let i = c.st.borrow().selected_step;
        if i >= 0 && recipe_edit::insert_token(&mut c.st.borrow_mut().recipe, i as usize, &key, &token).is_ok() {
            c.recipe_changed();
        }
    });
    on!(on_duplicate_recipe, |c| {
        {
            let mut st = c.st.borrow_mut();
            st.recipe.name = format!("{} (2)", st.recipe.name);
            st.source = None;
            st.dirty = true;
        }
        c.refresh_recipe();
    });
    on!(on_save_recipe, |c| {
        let path = {
            let st = c.st.borrow();
            if st.readonly() { None } else { st.source.as_ref().map(PathBuf::from) }
        };
        match path {
            Some(p) => c.save(p),
            None => {
                c.st.borrow_mut().prompt = Some(Prompt::SaveAs);
                if let Some(ui) = c.ui() {
                    ui.set_prompt_value(c.st.borrow().recipe.name.clone().into());
                    ui.set_prompt_title(ui.global::<Strings>().invoke_save_as_title());
                }
            }
        }
    });
    on!(on_save_recipe_as, |c| {
        c.st.borrow_mut().prompt = Some(Prompt::SaveAs);
        if let Some(ui) = c.ui() {
            ui.set_prompt_value(c.st.borrow().recipe.name.clone().into());
            ui.set_prompt_title(ui.global::<Strings>().invoke_save_as_title());
        }
    });
    on!(on_save_preset, |c, i| {
        c.st.borrow_mut().prompt = Some(Prompt::Preset(i as usize));
        if let Some(ui) = c.ui() {
            let kind = c.st.borrow().recipe.steps.get(i as usize).map(recipe_edit::kind_of).unwrap_or("");
            let title = ui.global::<Strings>().invoke_step_title(kind.into());
            ui.set_prompt_value(title);
            ui.set_prompt_title(ui.global::<Strings>().invoke_preset_title());
        }
    });
    on!(on_prompt_done, |c, ok| {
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
                c.st.borrow_mut().recipe.name = value.trim().to_owned();
                let path = library::new_path(&dirs.0, value.trim());
                c.save(path);
            }
            Some(Prompt::Preset(i)) => {
                let step = c.st.borrow().recipe.steps.get(i).cloned();
                if let Some(step) = step {
                    if let Err(e) = library::save_preset(&dirs.1, value.trim(), &step) {
                        c.toast(e.into(), false);
                    }
                    c.reload_library();
                    c.refresh_recipe();
                }
            }
            // Group names were handled above.
            Some(Prompt::NewGroup(_) | Prompt::RenameGroup(_)) | None => {}
        }
    });
    on!(on_library_search, |c, query| {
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
        let items: Vec<LibraryItem> = recipe_edit::search_library(&query, &text)
            .into_iter()
            .map(|(group, kind)| LibraryItem { group: group.into(), kind: kind.into() })
            .collect();
        ui.set_library(ModelRc::new(VecModel::from(items)));
        ui.set_library_filtered(!query.trim().is_empty());
    });
    on!(on_layout_changed, |c, ratio| {
        c.st.borrow_mut().settings.layout.recipe_ratio = ratio;
        c.save_settings();
    });
    on!(on_recipe_open_changed, |c, open| {
        c.st.borrow_mut().settings.layout.recipe_open_narrow = open;
        c.save_settings();
    });
    on!(on_select_step, |c, i| {
        c.st.borrow_mut().selected_step = i;
        c.refresh_recipe();
    });
    on!(on_toggle_step, |c, i, v| {
        recipe_edit::set_enabled(&mut c.st.borrow_mut().recipe, i as usize, v);
        c.recipe_changed();
    });
    on!(on_move_step_to, |c, from, slot| {
        let moved = {
            let mut st = c.st.borrow_mut();
            let (Ok(from), Ok(slot)) = (usize::try_from(from), usize::try_from(slot)) else { return };
            let to = recipe_edit::move_to(&mut st.recipe.steps, from, slot);
            if let Some(to) = to {
                // Dropped between two steps of a group it joins; moved away
                // from its own group it leaves.
                recipe_edit::settle_group(&mut st.recipe, to);
                st.selected_step = recipe_edit::follow_move(st.selected_step, from, to);
                st.wb.step_moved(from, to);
            }
            to.is_some()
        };
        if moved {
            c.recipe_changed();
        }
    });
    on!(on_move_step, |c, i, d| {
        {
            let mut st = c.st.borrow_mut();
            let (i, j) = (i as usize, (i + d) as usize);
            if j < st.recipe.steps.len() && i < st.recipe.steps.len() {
                st.recipe.steps.swap(i, j);
                recipe_edit::settle_group(&mut st.recipe, j);
                st.wb.step_moved(i, j);
                if st.selected_step == i as i32 {
                    st.selected_step = j as i32;
                }
            }
        }
        c.recipe_changed();
    });
    on!(on_delete_step, |c, i| {
        {
            let mut st = c.st.borrow_mut();
            if (i as usize) < st.recipe.steps.len() {
                st.recipe.steps.remove(i as usize);
                st.wb.step_removed(i as usize);
            }
            st.selected_step = -1;
        }
        c.recipe_changed();
    });
    on!(on_duplicate_step, |c, i| {
        {
            let mut st = c.st.borrow_mut();
            if let Some(s) = st.recipe.steps.get(i as usize).cloned() {
                st.recipe.steps.insert(i as usize + 1, s);
                st.wb.step_inserted(i as usize + 1);
                st.selected_step = i + 1;
            }
        }
        c.recipe_changed();
    });
    on!(on_add_step, |c, kind| {
        if let Some(step) = recipe_edit::new_step(&kind) {
            let mut st = c.st.borrow_mut();
            st.recipe.steps.push(step);
            st.selected_step = st.recipe.steps.len() as i32 - 1;
        }
        c.recipe_changed();
    });
    on!(on_add_preset, |c, i| {
        {
            let mut st = c.st.borrow_mut();
            if let Some(p) = st.presets.get(i as usize).cloned() {
                st.recipe.steps.push(p.step);
                st.selected_step = st.recipe.steps.len() as i32 - 1;
            }
        }
        c.recipe_changed();
    });
    on!(on_quick_action, |c, id| {
        {
            let mut st = c.st.borrow_mut();
            let steps = recipe_edit::quick_action(&id);
            let first = st.recipe.steps.len() as i32;
            st.recipe.steps.extend(steps);
            if recipe_edit::quick_action_companions(&id) && st.recipe.companions.is_none() {
                st.recipe.companions = Some(Default::default());
            }
            st.selected_step = first;
        }
        c.recipe_changed();
    });
    let edit = |c: &Ctx, key: &str, e: Edit| {
        let i = c.st.borrow().selected_step;
        if i < 0 {
            return;
        }
        let typing = matches!(e, Edit::Text(_));
        let r = recipe_edit::apply(&mut c.st.borrow_mut().recipe, i as usize, key, e);
        if r.is_ok() {
            c.st.borrow_mut().history.typing = typing;
            c.recipe_changed();
        }
    };
    {
        let c = ctx.clone();
        ui.on_field_edited(move |k, v| edit(&c, &k, Edit::Text(v.to_string())));
        let c = ctx.clone();
        ui.on_field_toggled(move |k, v| edit(&c, &k, Edit::Switch(v)));
        let c = ctx.clone();
        ui.on_field_chosen(move |k, i| edit(&c, &k, Edit::Choice(i.max(0) as usize)));
    }
    on!(on_param_edited, |c, id, v| {
        c.st.borrow_mut().params.insert(id.to_string(), v.to_string());
        c.changed(false);
    });
}
