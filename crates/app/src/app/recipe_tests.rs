//! UI tests: steps, groups and recipe settings.

use slint::Model;

use super::tests::*;
use super::*;
use crate::persist::Workspace;
use crate::{GroupAction, StepForm};

#[test]
fn result_line_follows_the_trace() {
    use edict_engine::pipeline::{StepTrace, Trace, TraceState};
    let (_dir, ui, _app) = setup();
    let result_line = |trace, selected| result_line(&ui.global::<Strings>(), trace, selected);
    let step = |index, dir: &[&str], stem: &str, state| {
        let dir = dir.iter().map(|d| (*d).to_owned()).collect();
        let before = edict_engine::NameParts { dir, stem: stem.into(), ext: Some("txt".into()), vars: Vec::new() };
        StepTrace { index, before, state }
    };
    let missing = edict_engine::Problem::MissingValue { token: "audio.artist".into(), step: Some(2) };
    let t = Trace {
        path: "/r/a.txt".into(),
        before: "a.txt".into(),
        steps: vec![
            step(0, &[], "a", TraceState::Done("A.txt".into())),
            step(1, &[], "A", TraceState::Skipped),
            step(2, &[], "A", TraceState::Failed(vec![missing])),
            step(3, &[], "A", TraceState::NotReached),
        ],
        companion_of: None,
    };
    assert_eq!(result_line(Some(&t), 0), (1, "a.txt".into(), "A.txt".into(), String::new()));
    assert_eq!(result_line(Some(&t), 1), (2, "A.txt".into(), String::new(), String::new()));
    assert_eq!(result_line(Some(&t), 2), (4, "A.txt".into(), "No value for “Artist”.".into(), String::new()));
    assert_eq!(result_line(Some(&t), 3).0, 5);
    assert_eq!(result_line(Some(&t), -1).0, 0);
    assert_eq!(result_line(None, 0).0, 0);
    let c =
        Trace { path: "/x/a.xmp".into(), before: "a.xmp".into(), steps: vec![], companion_of: Some("/x/a.cr3".into()) };
    assert_eq!(result_line(Some(&c), 0), (6, "a.xmp".into(), "a.cr3".into(), String::new()));
    // A step that moves the file into folders: file name plus the folder.
    let f = Trace {
        path: "/r/sub/a.txt".into(),
        before: "sub/a.txt".into(),
        steps: vec![step(0, &["sub"], "a", TraceState::Done("2024/2024-07-15/a.txt".into()))],
        companion_of: None,
    };
    assert_eq!(result_line(Some(&f), 0), (1, "a.txt".into(), "a.txt".into(), "2024/2024-07-15".into()));
}

#[test]
fn steps_come_from_the_library_by_mouse() {
    use i_slint_backend_testing::ElementHandle;
    use slint::platform::PointerEventButton;
    let (_dir, ui, _app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1200.0, 900.0));
    ui.show().unwrap();
    ui.global::<Library>().invoke_add_step("case".into()); // the add button shows below the steps
    let click = |label: &str| {
        ElementHandle::find_by_accessible_label(&ui, label)
            .find(|e| e.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Button))
            .unwrap_or_else(|| panic!("no button {label}"))
            .mock_single_click(PointerEventButton::Left);
    };
    click("Add step");
    let number =
        ElementHandle::find_by_accessible_label(&ui, "Number").next().expect("the library lists the Number step");
    number.mock_single_click(PointerEventButton::Left);
    assert_eq!(ui.global::<CurrentRecipe>().get_steps().row_count(), 2);
    assert_eq!(ui.global::<CurrentRecipe>().get_steps().row_data(1).unwrap().kind, "number");
    assert_eq!(ui.global::<CurrentRecipe>().get_selected(), 1);
    let keys: Vec<String> = fields(&ui).iter().map(|f| f.key.to_string()).collect();
    assert!(keys.contains(&"digits".to_owned()) && keys.contains(&"position".to_owned()), "{keys:?}");
}

#[test]
fn steps_reorder_by_dragging() {
    use i_slint_backend_testing::ElementHandle;
    use slint::platform::PointerEventButton;
    let (_dir, ui, _app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1200.0, 900.0));
    ui.show().unwrap();
    for k in ["template", "replace", "case"] {
        ui.global::<Library>().invoke_add_step(k.into());
    }
    ui.global::<CurrentRecipe>().invoke_select_step(-1);
    let kinds = || ui.global::<CurrentRecipe>().get_steps().iter().map(|s| s.kind.to_string()).collect::<Vec<_>>();
    let cards = || ElementHandle::find_by_element_type_name(&ui, "StepCardView").collect::<Vec<_>>();
    assert_eq!(cards().len(), 3);

    // First card dropped into the lower half of the last one: it moves to the end.
    let last = &cards()[2];
    let target = slint::LogicalPosition::new(
        last.absolute_position().x + 100.0,
        last.absolute_position().y + last.size().height * 0.8,
    );
    cards()[0].mock_drag(target, PointerEventButton::Left);
    assert_eq!(kinds(), ["replace", "case", "template"]);
    assert_eq!(cards().len(), 3, "the floating copy is gone after the drop");
    assert_eq!(ui.global::<CurrentRecipe>().get_selected(), -1, "a drag doesn't select");

    // A plain click still selects.
    cards()[1].mock_single_click(PointerEventButton::Left);
    assert_eq!(ui.global::<CurrentRecipe>().get_selected(), 1);
}

#[test]
fn editing_steps_through_the_ui() {
    let (_dir, ui, _app) = setup();
    assert_eq!(ui.global::<CurrentRecipe>().get_steps().row_count(), 0);
    assert!(!ui.get_can_rename());

    ui.global::<Library>().invoke_add_step("clean".into());
    ui.global::<Library>().invoke_add_step("sanitize".into());
    ui.global::<CurrentRecipe>().invoke_select_step(0);
    assert_eq!(ui.global::<CurrentRecipe>().get_steps().row_count(), 2);
    assert!(ui.global::<CurrentRecipe>().get_dirty());
    assert_eq!(ui.global::<CurrentRecipe>().get_selected(), 0);
    assert!(!fields(&ui).is_empty());

    ui.global::<Library>().invoke_add_step("replace".into());
    assert_eq!(ui.global::<CurrentRecipe>().get_steps().row_count(), 3);
    assert_eq!(ui.global::<CurrentRecipe>().get_selected(), 2);
    ui.global::<Fields>().invoke_toggled("regex".into(), true);
    ui.global::<Fields>().invoke_edited("find".into(), "(".into());
    let find = fields(&ui).into_iter().find(|f| f.key == "find").unwrap();
    assert_eq!(find.value, "(");
    assert!(!find.error.is_empty(), "invalid regex is reported on the field");
    assert!(ui.global::<CurrentRecipe>().get_issues().row_count() > 0, "and blocks the recipe");

    ui.global::<CurrentRecipe>().invoke_move_step(2, -1);
    assert_eq!(ui.global::<CurrentRecipe>().get_selected(), 1);
    assert_eq!(ui.global::<CurrentRecipe>().get_steps().row_data(1).unwrap().kind, "replace");
    ui.global::<CurrentRecipe>().invoke_delete_step(1);
    assert_eq!(ui.global::<CurrentRecipe>().get_steps().row_count(), 2);
    assert_eq!(ui.global::<CurrentRecipe>().get_issues().row_count(), 0);
    ui.global::<CurrentRecipe>().invoke_toggle_step(0, false);
    assert!(!ui.global::<CurrentRecipe>().get_steps().row_data(0).unwrap().enabled);
}

#[test]
fn starters_open_as_editable_copies() {
    let (dir, ui, _app) = setup();
    assert!(ui.global::<CurrentRecipe>().get_saved().row_count() >= 7);
    ui.global::<CurrentRecipe>().invoke_open(0);
    assert!(!ui.global::<CurrentRecipe>().get_dirty());
    assert_eq!(ui.global::<CurrentRecipe>().get_saved_index(), -1, "it is a copy, not the starter itself");

    ui.global::<CurrentRecipe>().invoke_save_as();
    assert!(!ui.get_prompt_title().is_empty());
    ui.set_prompt_value("My numbering".into());
    ui.invoke_prompt_done(true);
    assert!(ui.get_prompt_title().is_empty());
    assert!(!ui.global::<CurrentRecipe>().get_dirty());
    assert_eq!(ui.global::<CurrentRecipe>().get_name(), "My numbering");
    let saved = dir.path().join("config/recipes/my-numbering.toml");
    let text = std::fs::read_to_string(&saved).unwrap();
    assert!(text.contains("name = \"My numbering\""), "{text}");
    assert!(text.contains("# Puts a running number"), "starter comments survive: {text}");
    // The library now lists it and selects it.
    assert_eq!(
        ui.global::<CurrentRecipe>()
            .get_saved()
            .row_data(ui.global::<CurrentRecipe>().get_saved_index() as usize)
            .unwrap(),
        "My numbering"
    );
}

#[test]
fn presets_and_settings_persist() {
    let (dir, ui, _app) = setup();
    ui.global::<Library>().invoke_add_step("case".into());
    ui.global::<CurrentRecipe>().invoke_save_preset(0);
    ui.set_prompt_value("Title it".into());
    ui.invoke_prompt_done(true);
    assert_eq!(ui.global::<Library>().get_presets().row_count(), 1);
    ui.global::<Library>().invoke_add_preset(0);
    assert_eq!(ui.global::<CurrentRecipe>().get_steps().row_count(), 2);

    ui.invoke_theme_changed(2);
    ui.global::<Fields>().invoke_chosen("run.policy".into(), 2);
    let dirs = Dirs { config: dir.path().join("config"), data: dir.path().join("data") };
    let s = persist::load_settings(&dirs);
    assert_eq!((s.value.0.theme, s.value.1.policy), (2, 2));
}

#[test]
fn unsaved_edits_need_confirmation() {
    let (_dir, ui, _app) = setup();
    ui.global::<Library>().invoke_add_step("case".into());
    assert!(ui.global::<CurrentRecipe>().get_dirty());
    ui.global::<CurrentRecipe>().invoke_open(0);
    assert!(!ui.get_confirm_text().is_empty(), "asks before discarding");
    ui.invoke_confirm_done(false);
    assert!(ui.get_confirm_text().is_empty());
    assert_eq!(ui.global::<CurrentRecipe>().get_steps().row_count(), 1, "edits kept");
    ui.global::<CurrentRecipe>().invoke_open(0);
    ui.invoke_confirm_done(true);
    assert!(!ui.global::<CurrentRecipe>().get_dirty());
    assert!(
        ui.global::<CurrentRecipe>().get_steps().row_count() >= 1
            && ui.global::<CurrentRecipe>().get_name() != "Untitled recipe",
        "starter loaded"
    );
}

#[test]
fn options_change_the_recipe() {
    let (_dir, ui, _app) = setup();
    ui.global::<Fields>().invoke_edited("counter.start".into(), "5".into());
    assert!(ui.global::<CurrentRecipe>().get_dirty());
    let order = ui.global::<OptionsForm>().get_sections().iter().find(|s| s.id == "order").unwrap();
    let start = order.sentence.iter().find(|p| p.field.key == "counter.start").unwrap();
    assert_eq!(start.field.value, "5");
}

/// Every step type and setting of the engine can be edited and has its texts.
#[test]
fn every_step_type_and_setting_has_a_label_and_a_field() {
    let (_dir, ui, _app) = setup();
    let s = ui.global::<Strings>();
    let labelled = |key: &str, value: &str| {
        let label = s.invoke_choice_label_for(key.into(), value.into());
        assert!(label != value || value.parse::<u8>().is_ok(), "{key}: no label for \"{value}\"");
    };
    let mut r = Recipe::new("x");
    for (i, t) in edict_engine::steps::STEP_TYPES.iter().enumerate() {
        let name = t.name;
        assert_ne!(s.invoke_step_title(name.into()), s.invoke_step_title("?".into()), "{name} has no title");
        assert_ne!(s.invoke_step_hint(name.into()), "", "{name} has no description");
        assert_ne!(s.invoke_step_example(name.into()), "", "{name} has no example");
        assert_ne!(s.invoke_sentence(name.into()), "", "{name} has no sentence");
        r.steps.push(t.new_step());
        let shown = recipe_edit::fields(&r, i);
        for key in t.fields.iter().map(|f| f.key).chain(["when"]) {
            assert!(shown.iter().any(|f| f.key == key), "{name}.{key} can't be edited");
        }
        for f in shown {
            assert_ne!(s.invoke_field_label(f.key.into()), f.key, "{name}.{} has no label", f.key);
            f.choices.iter().for_each(|c| labelled(f.key, c));
        }
    }
    let formats = ui.global::<TokenSearch>().get_date_formats();
    assert!(formats.row_count() > 0);
    formats.iter().for_each(|f| labelled("format", &f));
}

/// Every step in the library has a sentence that names only fields the step
/// really has (otherwise the editor falls back to the stacked form).
#[test]
fn every_step_type_reads_as_a_sentence() {
    let (_dir, ui, app) = setup();
    for (_, kind) in recipe_edit::LIBRARY {
        ui.global::<CurrentRecipe>().invoke_new();
        ui.global::<Library>().invoke_add_step((*kind).into());
        let form = ui.global::<StepForm>();
        assert!(form.get_sentence().row_count() > 0, "{kind} has no usable sentence");
        assert_eq!(fields(&ui).len(), visible_fields(&app), "{kind}: every visible field is offered exactly once");
    }
}

/// The controls inside the sentence work like a user expects: a click opens
/// the picker and a choice changes the recipe; typing keeps the focus.
#[test]
fn sentence_controls_edit_the_step() {
    use i_slint_backend_testing::ElementHandle;
    let (_dir, ui, app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.show().unwrap();
    ui.global::<Library>().invoke_add_step("number".into());

    let field = |ui: &AppWindow, label: &str, ty: &str| {
        ElementHandle::find_by_accessible_label(ui, label)
            .find(|e| e.type_name().is_some_and(|t| t == ty))
            .unwrap_or_else(|| panic!("no {ty} labelled {label}"))
    };
    // "Where": before the name -> after the name.
    press_release(&ui, center(&field(&ui, "Where", "Select")));
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
    let after = ElementHandle::find_by_accessible_label(&ui, "after the name").next().expect("choice in the list");
    after.mock_single_click(slint::platform::PointerEventButton::Left);
    let text = recipe::save("", &app.ctx.st.borrow().recipe).unwrap();
    assert!(text.contains("position = \"end\""), "{text}");

    // "Start at" holds 1; typing two more digits must both land in it (the
    // field keeps the focus while the recipe updates after each key).
    let start = field(&ui, "Start at", "ValueField");
    press_release(&ui, center(&start));
    for ch in "25".chars() {
        key(&ui, &ch.to_string());
    }
    let text = recipe::save("", &app.ctx.st.borrow().recipe).unwrap();
    assert!(text.contains("start = 125"), "every key reaches the field: {text}");

    // Undo reaches the field that was typed in: it shows the old value again.
    assert_eq!(field(&ui, "Start at", "ValueField").accessible_value().as_deref(), Some("125"));
    ui.invoke_undo_edit();
    // The field catches up when the UI next processes its changes.
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(20));
    assert_eq!(field(&ui, "Start at", "ValueField").accessible_value().as_deref(), Some("1"));
    ui.invoke_redo_edit();

    // The rest is one click away.
    assert!(ElementHandle::find_by_accessible_label(&ui, "Count up by").next().is_none());
    let more = ElementHandle::find_by_accessible_label(&ui, "More settings").next().expect("more settings");
    press_release(&ui, center(&more));
    assert!(ElementHandle::find_by_accessible_label(&ui, "Count up by").next().is_some());
}

/// The "…" on a step card opens its actions, also for a recipe that came
/// from a built-in starter; Duplicate clones the step, and so does Ctrl+D.
#[test]
fn step_actions_open_from_the_card_and_clone_steps() {
    use i_slint_backend_testing::ElementHandle;
    let (_dir, ui, _app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.show().unwrap();
    ui.global::<CurrentRecipe>().invoke_open(0);
    let before = ui.global::<CurrentRecipe>().get_steps().row_count();
    assert!(before >= 1);
    let actions = ElementHandle::find_by_accessible_label(&ui, "Step actions").next().expect("the … button");
    press_release(&ui, center(&actions));
    let duplicate =
        ElementHandle::find_by_accessible_label(&ui, "Duplicate   Ctrl+D").next().expect("the menu is open");
    duplicate.mock_single_click(slint::platform::PointerEventButton::Left);
    assert_eq!(ui.global::<CurrentRecipe>().get_steps().row_count(), before + 1);
    let kinds: Vec<String> = ui.global::<CurrentRecipe>().get_steps().iter().map(|s| s.kind.to_string()).collect();
    assert_eq!(kinds[0], kinds[1], "the clone sits next to its original");

    ui.global::<CurrentRecipe>().invoke_select_step(0);
    ui.global::<CurrentRecipe>().invoke_duplicate_step(ui.global::<CurrentRecipe>().get_selected());
    assert_eq!(ui.global::<CurrentRecipe>().get_steps().row_count(), before + 2);
}

#[test]
fn a_step_is_inspected_from_its_menu() {
    use i_slint_backend_testing::ElementHandle;
    let (_dir, ui, _app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.show().unwrap();
    ui.global::<Library>().invoke_add_step("case".into());
    ui.global::<CurrentRecipe>().invoke_select_step(-1);
    let click = |label: &str| {
        let found = ElementHandle::find_by_accessible_label(&ui, label).next();
        found.unwrap_or_else(|| panic!("no {label}")).mock_single_click(slint::platform::PointerEventButton::Left);
    };
    click("Step actions");
    click("Inspect this step");
    assert_eq!((ui.get_mode(), ui.global::<CurrentRecipe>().get_selected()), (1, 0));
}

#[test]
fn the_step_editor_names_the_folder_a_step_moves_the_file_to() {
    use i_slint_backend_testing::ElementHandle;
    let (dir, ui, app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 1000.0));
    ui.show().unwrap();
    listed(dir.path(), &app, &["a.txt"]);
    ui.global::<Library>().invoke_add_step("folders".into());
    preview_now(&app);
    let folder = ui.global::<StepForm>().get_result_folder();
    assert!(!folder.is_empty());
    assert!(ElementHandle::find_by_accessible_label(&ui, &folder).next().is_some());
}

/// The switch on a step card turns the step off and on by mouse, and
/// follows changes made elsewhere (the menu, undo).
#[test]
fn step_switches_work_by_mouse_and_follow_the_recipe() {
    use i_slint_backend_testing::ElementHandle;
    let (_dir, ui, _app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.show().unwrap();
    ui.global::<CurrentRecipe>().invoke_open(0);
    let enabled = |ui: &AppWindow| ui.global::<CurrentRecipe>().get_steps().row_data(0).unwrap().enabled;
    let switch = |ui: &AppWindow| {
        ElementHandle::find_by_element_type_name(ui, "Toggle")
            .find(|t| t.absolute_position().x > 900.0 && t.absolute_position().y > 150.0)
            .expect("the step's switch")
    };
    let shown = |ui: &AppWindow| switch(ui).accessible_checked();
    assert!(enabled(&ui));
    press_release(&ui, center(&switch(&ui)));
    assert!(!enabled(&ui), "one click turns the step off");
    assert_eq!(shown(&ui), Some(false));
    press_release(&ui, center(&switch(&ui)));
    assert!(enabled(&ui), "and one more turns it on");
    // Changed from elsewhere: the switch shows it.
    ui.global::<CurrentRecipe>().invoke_toggle_step(0, false);
    assert_eq!(shown(&ui), Some(false), "the switch follows the recipe");
    ui.invoke_undo_edit();
    assert!(enabled(&ui));
    assert_eq!(shown(&ui), Some(true));
}

/// A session that was saved with a built-in starter open restores as an
/// editable recipe: switches and step actions work.
#[test]
fn a_restored_starter_session_is_editable() {
    i_slint_backend_testing::init_no_event_loop();
    let dir = tempfile::tempdir().unwrap();
    let dirs = Dirs { config: dir.path().join("config"), data: dir.path().join("data") };
    let starter = library::starters().into_iter().find(|e| e.id == "starter:anime").unwrap();
    let ws = Workspace {
        recipe_text: starter.text.clone(),
        recipe_source: Some(persist::EncodedPath(starter.id.clone().into())),
        ..Workspace::default()
    };
    edict_engine::files::write_atomic(&dirs.workspace(), &persist::workspace_text(&ws).unwrap()).unwrap();
    let ui = AppWindow::new().unwrap();
    let _app = install(&ui, Vec::new(), Some(dirs)).unwrap();
    assert!(ui.global::<CurrentRecipe>().get_steps().row_count() >= 2, "the session's recipe is back");
    ui.global::<CurrentRecipe>().invoke_toggle_step(0, false);
    assert!(!ui.global::<CurrentRecipe>().get_steps().row_data(0).unwrap().enabled);
}

/// Conditions are built from rows, for a step and for the recipe's filter;
/// the text in the recipe is what the engine reads either way.
#[test]
fn conditions_are_built_from_rows() {
    let (dir, ui, app) = setup();
    let root = dir.path().join("in");
    std::fs::create_dir_all(&root).unwrap();
    for n in ["a.jpg", "b.jpg", "c.txt"] {
        std::fs::write(root.join(n), b"x").unwrap();
    }
    {
        let mut st = app.ctx.st.borrow_mut();
        st.replace_paths(&[root]);
        st.touch(true);
    }
    ui.global::<Library>().invoke_add_step("case".into());
    ui.global::<Fields>().invoke_chosen("mode".into(), 3);
    preview_now(&app);
    ui.global::<Selection>().invoke_press(2, false, false);
    let conditions = ui.global::<Conditions>();
    let when = |app: &App| app.ctx.st.borrow().recipe.steps[0].when().unwrap_or_default().to_owned();
    let field =
        |ui: &AppWindow| ui.global::<StepForm>().get_more().iter().find(|f| f.key == "when").expect("when field");

    // A new row starts from the selected file's extension, so it is true for it.
    conditions.invoke_add("when".into());
    assert_eq!(when(&app), "ext == 'txt'");
    conditions.invoke_set_op("when".into(), 0, "one_of".into());
    conditions.invoke_set_value("when".into(), 0, "jpg, png".into());
    assert_eq!(when(&app), "ext in ['jpg', 'png']");
    let f = field(&ui);
    assert!(f.cond_simple);
    let row = f.cond.row_data(0).unwrap();
    assert_eq!((row.token.as_str(), row.op.as_str(), row.value.as_str()), ("ext", "one_of", "jpg, png"));
    assert_eq!(ui.global::<Conditions>().get_tokens().row_data(row.token_index as usize).unwrap(), "ext");
    preview_now(&app);
    assert_eq!(conditions.get_step_note(), "Applies to 2 of 3 files.");
    assert_eq!(ui.global::<Files>().get_rows().row_data(2).unwrap().status, 0, "the text file is left alone");

    // A second row, joined with "any"; a number value is written bare.
    conditions.invoke_add("when".into());
    conditions.invoke_set_token("when".into(), 1, "size".into());
    conditions.invoke_set_op("when".into(), 1, "gt".into());
    conditions.invoke_set_value("when".into(), 1, "1000".into());
    conditions.invoke_set_any("when".into(), true);
    assert_eq!(when(&app), "ext in ['jpg', 'png'] or size > 1000");
    conditions.invoke_remove("when".into(), 0);
    assert_eq!(when(&app), "size > 1000");

    // Text the builder can't show stays text, and still works.
    ui.global::<Fields>().invoke_edited("when".into(), "not (ext in ['txt'])".into());
    assert!(!field(&ui).cond_simple);
    assert!(field(&ui).error.is_empty());

    // Pieces a "take apart the name" step produces can be tested too.
    let offered =
        |ui: &AppWindow| ui.global::<Conditions>().get_tokens().iter().map(|t| t.to_string()).collect::<Vec<_>>();
    assert!(!offered(&ui).contains(&"part.season".to_owned()));
    ui.global::<Library>().invoke_add_step("extract".into());
    assert_eq!(offered(&ui)[..2], ["part.season", "part.episode"]);
    ui.global::<CurrentRecipe>().invoke_delete_step(1);
    ui.global::<CurrentRecipe>().invoke_select_step(0);

    // The recipe's filter uses the same editor.
    conditions.invoke_add("filter.when".into());
    conditions.invoke_set_value("filter.when".into(), 0, "jpg".into());
    assert_eq!(app.ctx.st.borrow().recipe.filter.when.as_deref(), Some("ext == 'jpg'"));
    preview_now(&app);
    assert_eq!(ui.global::<Files>().get_rows().row_count(), 2);
    assert_eq!(conditions.get_filter_note(), "Applies to 2 of 3 files.");
}

/// Steps can be put into a named group: it shows a header, folds, switches
/// all its steps at once and moves as one; every change can be undone.
#[test]
fn steps_can_be_grouped_named_folded_and_moved() {
    use i_slint_backend_testing::ElementHandle;
    let (_dir, ui, _app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.show().unwrap();
    for kind in ["clean", "case", "number", "date"] {
        ui.global::<Library>().invoke_add_step(kind.into());
    }
    let groups = ui.global::<Groups>();
    let cards = |ui: &AppWindow| ui.global::<CurrentRecipe>().get_steps().iter().collect::<Vec<_>>();
    let names = |ui: &AppWindow| cards(ui).iter().map(|c| format!("{}:{}", c.kind, c.group)).collect::<Vec<_>>();

    // A new group asks for its name; the next step joins from its menu.
    groups.invoke_action(0, GroupAction::Group);
    assert_eq!(ui.get_prompt_title(), "Name of the group");
    ui.set_prompt_value("Tidy".into());
    ui.invoke_prompt_done(true);
    assert_eq!(cards(&ui)[1].above, "Tidy");
    groups.invoke_action(1, GroupAction::Join);
    assert_eq!(names(&ui), ["clean:Tidy", "case:Tidy", "number:", "date:"]);
    let head = &cards(&ui)[0];
    assert!(head.head && head.members == 2 && head.group_on && !cards(&ui)[1].head);
    assert!(ElementHandle::find_by_accessible_label(&ui, "Group actions").next().is_some(), "the header is shown");

    // One switch for the whole group.
    groups.invoke_toggled(1, false);
    assert!(cards(&ui)[..2].iter().all(|c| !c.enabled) && cards(&ui)[2].enabled);
    assert!(!cards(&ui)[0].group_on);
    groups.invoke_toggled(0, true);

    // Folded, its steps are hidden and the header says what is inside.
    groups.invoke_action(0, GroupAction::Fold);
    assert!(cards(&ui)[..2].iter().all(|c| c.hidden) && !cards(&ui)[2].hidden);
    assert_eq!(cards(&ui)[0].group_summary, "Clean up · Change case");
    groups.invoke_action(1, GroupAction::Fold);
    assert!(!cards(&ui)[0].hidden);

    // The group moves as one, is renamed, duplicated, and taken apart.
    groups.invoke_action(0, GroupAction::Down);
    assert_eq!(names(&ui), ["number:", "clean:Tidy", "case:Tidy", "date:"]);
    groups.invoke_action(2, GroupAction::Rename);
    assert_eq!(ui.get_prompt_value(), "Tidy");
    ui.set_prompt_value("Clean names".into());
    ui.invoke_prompt_done(true);
    assert_eq!(names(&ui)[1..3], ["clean:Clean names", "case:Clean names"]);
    groups.invoke_action(1, GroupAction::Duplicate);
    assert_eq!(names(&ui).len(), 6);
    assert_eq!(names(&ui)[3], "clean:Clean names (copy)");
    ui.invoke_undo_edit();
    assert_eq!(names(&ui).len(), 4);
    // A step that leaves goes behind the group; a step dragged in joins.
    groups.invoke_action(1, GroupAction::Leave);
    assert_eq!(names(&ui), ["number:", "case:Clean names", "clean:", "date:"]);
    ui.invoke_undo_edit();
    ui.global::<CurrentRecipe>().invoke_move_step_to(3, 2);
    assert_eq!(names(&ui), ["number:", "clean:Clean names", "date:Clean names", "case:Clean names"]);
    groups.invoke_action(2, GroupAction::Ungroup);
    assert!(names(&ui).iter().all(|n| n.ends_with(':')));
}

/// "Insert value" has a search box: typing narrows the long list, and
/// Enter inserts the first match.
#[test]
fn insert_value_list_can_be_searched() {
    use i_slint_backend_testing::ElementHandle;
    let (dir, ui, app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.show().unwrap();
    let root = dir.path().join("in");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.txt"), b"x").unwrap();
    {
        let mut st = app.ctx.st.borrow_mut();
        st.replace_paths(&[root]);
        st.touch(true);
    }
    ui.global::<Library>().invoke_add_step("insert".into());
    preview_now(&app);
    let open = ElementHandle::find_by_accessible_label(&ui, "Insert value…").next().expect("the button");
    open.mock_single_click(slint::platform::PointerEventButton::Left);
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
    let entry = |label: &str| ElementHandle::find_by_accessible_label(&ui, label).next().is_some();
    let popup_open = ElementHandle::find_by_element_type_name(&ui, "TextField")
        .any(|t| t.accessible_placeholder_text().as_deref() == Some("Search…"));
    assert!(popup_open, "popup open");
    assert!(entry("Extension"), "ext");
    // (Entries further down are scrolled out of view until the search finds them.)
    // The search box has the keyboard.
    for ch in "album".chars() {
        key(&ui, &ch.to_string());
    }
    assert!(entry("Album") && !entry("Extension"), "narrowed to what matches");
    key(&ui, &SharedString::from(slint::platform::Key::Return));
    let text = match &app.ctx.st.borrow().recipe.steps[0] {
        edict_engine::steps::StepConfig::Insert(s) => s.text.clone(),
        _ => unreachable!(),
    };
    assert!(text.contains("{audio.album"), "{text}");
    assert!(!entry("Album"), "the list closed");
    let first = ui.global::<TokenSearch>();
    assert_eq!(first.invoke_first(ui.global::<TokenSearch>().get_tokens(), "zzzz".into()), "");
}

/// A condition on a date gets a calendar: a click on a day writes it, a
/// time can be added, and what is typed shows in the calendar.
#[test]
fn dates_in_conditions_are_picked_from_a_calendar() {
    use i_slint_backend_testing::ElementHandle;
    let (dir, ui, app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.show().unwrap();
    let root = dir.path().join("in");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.txt"), b"x").unwrap();
    {
        let mut st = app.ctx.st.borrow_mut();
        st.replace_paths(&[root]);
        st.touch(true);
    }
    ui.global::<Library>().invoke_add_step("case".into());
    preview_now(&app);
    let conditions = ui.global::<Conditions>();
    let when = |app: &App| app.ctx.st.borrow().recipe.steps[0].when().unwrap_or_default().to_owned();
    conditions.invoke_add("when".into());
    conditions.invoke_set_token("when".into(), 0, "modified".into());
    conditions.invoke_set_op("when".into(), 0, "ge".into());
    conditions.invoke_set_value("when".into(), 0, "2024-07-15".into());
    ui.global::<StepForm>().set_more_open(true);
    let row = ui.global::<StepForm>().get_more().iter().find(|f| f.key == "when").unwrap().cond.row_data(0).unwrap();
    assert!(row.date, "a date row");
    let strings = ui.global::<Strings>();
    assert_eq!(strings.invoke_choice_label_for("cond.op.date".into(), "ge".into()), "is at the earliest");
    assert_eq!(strings.invoke_choice_label_for("cond.op.date".into(), "is".into()), "is");
    assert_eq!(strings.invoke_choice_label_for("cond.op.date".into(), "has".into()), "has a value");

    let click = |label: &str| {
        let e = ElementHandle::find_by_accessible_label(&ui, label).next().unwrap_or_else(|| panic!("{label}"));
        e.mock_single_click(slint::platform::PointerEventButton::Left);
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
    };
    let shown = |label: &str| ElementHandle::find_by_accessible_label(&ui, label).next().is_some();
    // The calendar opens on the month of the date in the field.
    click("Pick a date");
    assert!(shown("July 2024") && shown("2024-07-15"), "July 2024 is on show");
    // Days of the months beside fill the first and last week (July 2024 starts on a Monday).
    assert!(shown("2024-08-04") && !shown("2024-06-30"));
    click("Month after");
    assert!(shown("August 2024"));
    click("2024-08-20");
    assert_eq!(when(&app), "modified >= '2024-08-20'");
    assert!(!shown("August 2024"), "picking a day closes the calendar");

    // With a time the calendar stays, and the day can still be changed.
    click("Pick a date");
    click("At a time of day");
    assert_eq!(when(&app), "modified >= '2024-08-20 12:00'");
    click("2024-08-21");
    assert_eq!(when(&app), "modified >= '2024-08-21 12:00'");
    assert!(shown("August 2024"));
    // The year's months, and a year back.
    click("August 2024");
    click("Year before");
    click("March");
    assert!(shown("March 2023"));
    click("2023-03-09");
    assert_eq!(when(&app), "modified >= '2023-03-09 12:00'");
    click("At a time of day");
    assert_eq!(when(&app), "modified >= '2023-03-09'");
    click("Today");
    let today = crate::dates::today();
    assert_eq!(when(&app), format!("modified >= '{today}'"));

    // A whole month or a whole year instead of a day.
    click("Pick a date");
    click("Month");
    click("Year before");
    click("March");
    assert_eq!(when(&app), format!("modified >= '{}-03'", today.year() - 1));
    assert!(!shown("March"), "picking a month closes the calendar");
    click("Pick a date");
    assert!(shown("March") && !shown("Month before"), "a month in the field opens on the months");
    click("Year");
    click("Years before");
    let old = today.year() - 1 - (today.year() - 1) % 12 - 12;
    click(&old.to_string());
    assert_eq!(when(&app), format!("modified >= '{old}'"));
    preview_now(&app);
    assert_eq!(conditions.get_step_note(), "Applies to 1 of 1 files.");
    click("Pick a date");
    click("This year");
    assert_eq!(when(&app), format!("modified >= '{}'", today.year()));
    conditions.invoke_set_op("when".into(), 0, "is".into());
    preview_now(&app);
    assert_eq!(conditions.get_step_note(), "Applies to 1 of 1 files.", "modified this year");
    click("Pick a date");
    click("Month");
    click("Last month");
    preview_now(&app);
    assert_eq!(conditions.get_step_note(), "Applies to 0 of 1 files.");
    click("Pick a date");
    click("Day");
    click("Today");
    conditions.invoke_set_op("when".into(), 0, "ge".into());

    // The engine reads a day as the whole day.
    preview_now(&app);
    assert_eq!(conditions.get_step_note(), "Applies to 1 of 1 files.");
    conditions.invoke_set_op("when".into(), 0, "is".into());
    preview_now(&app);
    assert_eq!(conditions.get_step_note(), "Applies to 1 of 1 files.", "modified today");
    conditions.invoke_set_op("when".into(), 0, "lt".into());
    preview_now(&app);
    assert_eq!(conditions.get_step_note(), "Applies to 0 of 1 files.");
}

/// List-like settings are stored in their own form ("jpg, png", sorted
/// map entries). Typing keeps the text as typed, each key lands where the
/// caret is, and the recipe follows; leaving the field shows the stored form.
#[test]
fn lists_can_be_typed_key_by_key() {
    use i_slint_backend_testing::ElementHandle;
    use slint::platform::Key;
    let (_dir, ui, app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1500.0, 1400.0));
    ui.show().unwrap();
    ui.invoke_mode_changed(1);
    let text = r#"
schema = 1
name = "t"
[filter]
extensions = ["e0"]
[[lookup]]
name = "map"
entries = { l0 = "x" }
[[step]]
type = "case"
mode = "lower"
when = "ext in ['w0']"
[[step]]
type = "extension"
map = { m0 = "x" }
[[step]]
type = "remove"
classes = ["digits"]
"#;
    app.ctx.st.borrow_mut().recipe = recipe::parse(text).unwrap().recipe;
    app.ctx.refresh_recipe();
    ui.global::<StepForm>().set_more_open(true);

    let settle = || i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(20));
    let press = |k: &str| {
        key(&ui, k);
        settle();
    };
    let shows = |value: &str| {
        ElementHandle::find_by_element_type_name(&ui, "ValueField")
            .any(|e| e.accessible_value().as_deref() == Some(value))
    };
    let type_over = |step: i32, old: &str, new: &str| {
        ui.global::<CurrentRecipe>().invoke_select_step(step);
        settle();
        if step < 0 {
            // The sections of the recipe's settings start folded.
            for more in ElementHandle::find_by_accessible_label(&ui, "More settings").collect::<Vec<_>>() {
                press_release(&ui, center(&more));
                settle();
            }
        }
        let field = ElementHandle::find_by_element_type_name(&ui, "ValueField")
            .find(|e| e.accessible_value().as_deref() == Some(old))
            .unwrap_or_else(|| panic!("no field shows {old}"));
        press_release(&ui, center(&field));
        press(&SharedString::from(Key::End));
        for _ in old.chars() {
            press(&SharedString::from(Key::Backspace));
        }
        for c in new.chars() {
            press(&c.to_string());
        }
        assert!(shows(new), "{new:?} stays as typed");
    };
    let leave = || press(&SharedString::from(Key::Tab));
    let saved = || recipe::save("", &app.ctx.st.borrow().recipe).unwrap();

    type_over(-1, "e0", "jpg,.png,gif");
    assert_eq!(app.ctx.st.borrow().recipe.filter.extensions, ["jpg", "png", "gif"]);
    leave();
    assert!(shows("jpg, png, gif"));

    type_over(-1, "l0 = x", "b=2;a=3");
    let entries = app.ctx.st.borrow().recipe.lookups[0].entries.clone();
    assert_eq!(entries.into_iter().collect::<Vec<_>>(), [("a".into(), "3".into()), ("b".into(), "2".into())]);
    leave();
    assert!(shows("a = 3; b = 2"));

    type_over(0, "w0", "jpg,png,gif");
    assert_eq!(app.ctx.st.borrow().recipe.steps[0].when(), Some("ext in ['jpg', 'png', 'gif']"));
    // A change made elsewhere shows although the field has the focus.
    ui.invoke_undo_edit();
    settle();
    assert!(!shows("jpg,png,gif"));
    ui.invoke_redo_edit();
    settle();
    assert!(shows("jpg, png, gif"));

    type_over(1, "m0=x", "mp4=m4v,jpeg=jpg");
    assert!(saved().contains("jpeg = \"jpg\"\nmp4 = \"m4v\""), "{}", saved());
    leave();
    assert!(shows("jpeg=jpg, mp4=m4v"));

    type_over(2, "digits", "letters,Non-ASCII");
    assert!(saved().contains(r#"classes = ["letters", "non_ascii"]"#), "{}", saved());
    leave();
    assert!(shows("letters, non_ascii"));
    // Text the setting can't take stays, with the reason, until it is corrected.
    type_over(2, "letters, non_ascii", "letters,dig");
    leave();
    assert!(shows("letters,dig"));
    let error = fields(&ui).into_iter().find(|f| f.key == "classes").unwrap().error;
    assert!(error.starts_with("“dig” is not one of: digits, letters"), "{error}");
}

/// "%Y_%H" passes "%Y", which the list of formats offers too: the text
/// field stays until a format is picked from the list.
#[test]
fn a_custom_date_format_can_be_typed_key_by_key() {
    use i_slint_backend_testing::ElementHandle;
    use slint::platform::Key;
    let (_dir, ui, app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1500.0, 1400.0));
    ui.show().unwrap();
    ui.invoke_mode_changed(1);
    ui.global::<Library>().invoke_add_step("date".into());
    let format = || {
        let st = app.ctx.st.borrow();
        let i = st.selected_step as usize;
        recipe_edit::fields(&st.recipe, i).into_iter().find(|f| f.key == "custom_format").unwrap().value
    };
    let shown = |key: &str| fields(&ui).into_iter().find(|f| f.key == key);
    let custom = shown("format").unwrap().choices.row_count() as i32 - 1;
    ui.global::<Fields>().invoke_chosen("format".into(), custom);
    let before = shown("custom_format").expect("the text field shows").value;
    let field = ElementHandle::find_by_element_type_name(&ui, "ValueField")
        .find(|e| e.accessible_value().as_deref() == Some(before.as_str()))
        .expect("the format's text field");
    press_release(&ui, center(&field));
    for _ in 0..before.chars().count() {
        key(&ui, &SharedString::from(Key::End));
        key(&ui, &SharedString::from(Key::Backspace));
    }
    for c in "%Y_%H".chars() {
        key(&ui, &c.to_string());
    }
    assert_eq!(format(), "%Y_%H");

    ui.global::<Fields>().invoke_edited("custom_format".into(), "%Y".into());
    assert!(shown("custom_format").is_some());
    assert_eq!(shown("format").unwrap().current, custom);
    ui.global::<Fields>().invoke_chosen("format".into(), 0);
    assert!(shown("custom_format").is_none(), "a format from the list needs no text field");
}

/// The step being edited stays selected when a step next to it moves past it.
#[test]
fn moving_a_neighbour_keeps_the_selected_step() {
    let (_dir, ui, _app) = setup();
    for kind in ["case", "number", "date"] {
        ui.global::<Library>().invoke_add_step(kind.into());
    }
    ui.global::<CurrentRecipe>().invoke_select_step(1);
    let state = || {
        let kinds: Vec<String> = ui.global::<CurrentRecipe>().get_steps().iter().map(|s| s.kind.to_string()).collect();
        (kinds.join(" "), ui.global::<CurrentRecipe>().get_selected())
    };
    ui.global::<CurrentRecipe>().invoke_move_step(0, 1);
    assert_eq!(state(), ("number case date".into(), 0));
    ui.global::<CurrentRecipe>().invoke_move_step(1, -1);
    assert_eq!(state(), ("case number date".into(), 1));
    ui.global::<CurrentRecipe>().invoke_move_step(2, -1);
    assert_eq!(state(), ("case date number".into(), 2));
    ui.global::<CurrentRecipe>().invoke_move_step(2, 1);
    assert_eq!(state(), ("case date number".into(), 2), "the last step stays last");
}

/// The fields a recipe asks for show its own values, also right after
/// something was typed for another recipe.
#[test]
fn asked_values_follow_the_recipe() {
    use i_slint_backend_testing::ElementHandle;
    let (_dir, ui, app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1400.0, 1400.0));
    ui.show().unwrap();
    for mode in [0, 1] {
        ui.invoke_mode_changed(mode);
        let load = |default: &str| {
            let text = format!("schema = 1\nname = \"t\"\n[[param]]\nid = \"event\"\ndefault = \"{default}\"\n");
            app.ctx.st.borrow_mut().open(recipe::parse(&text).unwrap().recipe, None, -1);
            app.ctx.refresh_recipe();
        };
        let values = || -> Vec<String> {
            ElementHandle::find_by_element_type_name(&ui, "TextField")
                .filter_map(|e| e.accessible_value())
                .map(Into::into)
                .collect()
        };
        load("holiday");
        let field = ElementHandle::find_by_element_type_name(&ui, "TextField")
            .find(|e| e.accessible_value().as_deref() == Some("holiday"))
            .expect("the asked value");
        press_release(&ui, center(&field));
        for c in "xyz".chars() {
            key(&ui, &c.to_string());
        }
        let typed = app.ctx.st.borrow().param("event").unwrap().clone();
        assert!(typed.contains("xyz"), "{typed}");
        load("party");
        assert!(values().contains(&"party".to_owned()), "{:?}", values());
        assert!(!values().contains(&typed), "{:?}", values());
    }
}
