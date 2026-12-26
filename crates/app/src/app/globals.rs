//! Callbacks of the UI's globals: dates, searches, goals, names, groups.

use edict_engine::steps::DATE_FORMATS;

use super::*;
use crate::{PreviewRow, marks};

/// Every word of `query` appears in `text`, ignoring case.
pub(super) fn matches_words(text: &str, query: &str) -> bool {
    let text = text.to_lowercase();
    query.split_whitespace().all(|w| text.contains(&w.to_lowercase()))
}

/// Helpers that need no app state.
pub(super) fn wire_helpers(ui: &AppWindow) {
    wire_names(ui);
    {
        use crate::dates;
        let shown = |p: Option<dates::Parts>| match p {
            Some(p) => crate::DateParts {
                valid: true,
                year: p.year,
                month: p.month,
                day: p.day,
                hour: p.hour,
                minute: p.minute,
                timed: p.timed,
                level: p.level,
            },
            None => crate::DateParts::default(),
        };
        let d = ui.global::<crate::Dates>();
        // Tests always get weeks that start on Monday.
        let week_start = if cfg!(test) { 0 } else { dates::week_start(&dates::time_locale()) };
        d.set_week_start(week_start);
        d.on_parse(move |text| shown(dates::parse(&text)));
        d.on_grid(move |year, month| {
            let (offset, days, before) = dates::grid(year, month, week_start);
            crate::MonthGrid { offset, days, before }
        });
        d.on_text(|year, month, day, hour, minute, timed| {
            let level = if timed { 3 } else { 2 };
            dates::text(dates::Parts { year, month, day, hour, minute, timed, level }).into()
        });
        d.on_coarse(|year, month, level| {
            let level = level.clamp(0, 1);
            dates::text(dates::Parts { year, month, day: 1, hour: 0, minute: 0, timed: false, level }).into()
        });
        d.on_today(move || shown(Some(dates::parts(dates::today()))));
        d.on_preset(move |id| shown(dates::preset(&id, dates::today()).map(dates::parts)));
    }
    {
        ui.global::<Util>().on_matches(|text, query| matches_words(&text, &query));
        let weak = ui.as_weak();
        ui.global::<Util>().on_next_match(move |values, labels, key, query, from, by| {
            let Some(ui) = weak.upgrade() else { return -1 };
            let strings = ui.global::<Strings>();
            let n = values.row_count().max(labels.row_count()) as i32;
            std::iter::successors(Some(from + by), |i| Some(i + by))
                .take_while(|i| (0..n).contains(i))
                .find(|&i| {
                    let i = i as usize;
                    let label = labels.row_data(i).filter(|_| i < labels.row_count()).unwrap_or_else(|| {
                        strings.invoke_choice_label_for(key.clone(), values.row_data(i).unwrap_or_default())
                    });
                    matches_words(&label, &query)
                })
                .unwrap_or(-1)
        });
    }
    {
        // "Insert value": the date formats, also one for the time alone, and
        // the first value the search matches.
        let formats = DATE_FORMATS.iter().chain(&["%H.%M"]).map(|f| SharedString::from(*f));
        ui.global::<TokenSearch>().set_date_formats(list(formats));
        let weak = ui.as_weak();
        ui.global::<TokenSearch>().on_first(move |tokens, query| {
            let Some(ui) = weak.upgrade() else { return SharedString::new() };
            let strings = ui.global::<Strings>();
            tokens
                .iter()
                .find(|t| {
                    let text = format!(
                        "{} {} {} {}",
                        strings.invoke_token_label(t.name.clone()),
                        t.name,
                        t.value,
                        strings.invoke_token_group(t.group.clone())
                    );
                    matches_words(&text, &query)
                })
                .map(|t| t.name)
                .unwrap_or_default()
        });
    }
    {
        let weak = ui.as_weak();
        crate::messages::set_translator(Box::new(move |notice| {
            let Some(ui) = weak.upgrade() else { return String::new() };
            let strings = ui.global::<Strings>();
            let [a, b] = notice.args.each_ref().map(SharedString::from);
            let text = strings.invoke_issue(notice.code.id().into(), a, b);
            notice.at.map_or(text.clone(), |at| strings.invoke_issue_at(at as i32, text)).into()
        }));
    }
}

/// How the list shows its names (see [`crate::marks`]). Asked for rows on
/// screen only.
fn wire_names(ui: &AppWindow) {
    let parts =
        |pieces: Vec<(String, i32)>| list(pieces.into_iter().map(|(text, kind)| DiffPart { text: text.into(), kind }));
    // Only a row that is renamed has a name to compare with.
    let after = |row: &PreviewRow| if row.status == 1 { row.target_name.clone() } else { row.original.clone() };
    let names = ui.global::<Names>();
    names.on_old_parts(move |row, room| {
        // A companion is indented under its file, whose folder it shares.
        let folder = if row.folder.is_empty() || row.role == 2 { String::new() } else { format!("{}/", row.folder) };
        parts(marks::old_name(&folder, &row.original, &after(&row), room.max(0) as usize))
    });
    names.on_new_parts(move |row, room| {
        parts(marks::new_name(&row.kept_folder, &row.new_folder, &row.original, &row.target_name, room.max(0) as usize))
    });
}

pub(super) fn wire_globals(ui: &AppWindow, ctx: &Ctx) {
    let goals = ui.global::<Goals>();
    goals.set_cards(list(
        crate::goals::GALLERY.iter().map(|(id, kind)| GoalCard { id: (*id).into(), kind: (*kind).into() }),
    ));
    on!(ctx, goals.on_picked, |c, id| c.discard_guard(Pending::Starter(id.to_string())));
    on!(ctx, goals.on_hint, |c, id| {
        let Some(hint) = crate::goals::Hint::from_id(&id) else { return };
        let digits = c
            .model
            .latest()
            .map_or(2, |p| crate::goals::longest_number(p.plan.rows.iter().map(|r| r.source.as_path())));
        let text = format!("schema = 1\nname = \"hint\"\n{}", hint.steps(digits));
        let Ok(loaded) = recipe::parse(&text) else { return };
        {
            let mut st = c.st.borrow_mut();
            let at = crate::goals::remedy_place(&st.recipe.steps);
            st.recipe.steps.splice(at..at, loaded.recipe.steps);
            st.selected_step = at as i32;
            if hint.may_clash() && st.checks.policy == 0 {
                st.checks.policy = 2;
            }
        }
        c.edited(Change::Recipe);
        if hint.may_clash() {
            c.save_settings();
        }
        if let Some(ui) = c.ui() {
            let title = ui.global::<Strings>().invoke_step_title(hint.step_kind().into());
            c.toast_with(ui.global::<Strings>().invoke_step_added(title), ToastAction::UndoEdit);
        }
    });
    on!(ctx, goals.on_dismissed, |c| {
        c.st.borrow_mut().goals_dismissed = true;
        c.refresh_goals();
    });
    on!(ctx, goals.on_hints_dismissed, |c| {
        c.st.borrow_mut().hints_dismissed = true;
        c.refresh_goals();
    });

    // Names typed by hand in the list.
    let names = ui.global::<Names>();
    on!(ctx, names.on_typed, |c, row, text| {
        let Some(path) = c.model.source(row.max(0) as usize) else { return };
        let name = text.trim().to_owned();
        let first = c.st.borrow().typed_names().is_empty();
        c.st.borrow_mut().set_name(path.clone(), (!name.is_empty()).then(|| name.clone()));
        c.edited(Change::Files);
        if first {
            c.offer_as_example(path, &name);
        }
    });
    on!(ctx, names.on_edit_selected, |c| {
        // The selected row, as the list shows it now.
        let Some(ui) = c.ui() else { return };
        let Some(path) = c.model.selection().into_iter().next() else { return };
        if let Some(row) = c.model.row_of(&path) {
            ui.global::<Names>().invoke_start(row as i32);
        }
    });
    on!(ctx, names.on_inspect, |c, row| {
        let Some(path) = c.model.source(row.max(0) as usize) else { return };
        c.set_mode(1);
        c.wb_show(path);
    });
    on!(ctx, names.on_reset, |c, row| {
        let Some(path) = c.model.source(row.max(0) as usize) else { return };
        c.st.borrow_mut().set_name(path, None);
        c.edited(Change::Files);
    });

    let selection = ui.global::<Selection>();
    on!(ctx, selection.on_act, |c, what| c.selection_act(what));
    on!(ctx, selection.on_step, |c, by, extend| c.step_row(by, extend));
    on!(ctx, selection.on_open, |c, row, reveal| c.open_file(c.row_file(row), reveal));
    let details = ui.global::<Details>();
    on!(ctx, details.on_launch, |c, reveal| c.open_file(c.focus_path(), reveal));
    on!(ctx, details.on_opened, |c| c.start_value_counts());
    let groups = ui.global::<Groups>();
    on!(ctx, groups.on_action, |c, i, what| c.group_action(i.max(0) as usize, what));
    on!(ctx, groups.on_toggled, |c, i, on| c.group_toggled(i.max(0) as usize, on));

    on!(ctx, ui.on_follow_example, |c| c.follow_example());
    let example = ui.global::<Example>();
    on!(ctx, example.on_changed, |c, wanted| {
        // An empty text is the panel opening: start from the file's name.
        if wanted.is_empty() {
            c.example_reset();
        } else {
            c.example_changed(&wanted);
        }
    });
    on!(ctx, example.on_second_changed, |c| c.example_ask());
    on!(ctx, example.on_use, |c, i| c.example_use(i.max(0) as usize));
    let palette = ui.global::<Palette>();
    on!(ctx, palette.on_search, |c, q| c.palette_search(&q));
    on!(ctx, palette.on_run, |c, item| c.palette_run(&item));
}
