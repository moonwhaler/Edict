//! UI tests: the window, its panels and dialogs.

use slint::Model;

use super::tests::*;
use super::*;
use crate::{Command, PaletteGroup, PaletteItem, StepForm};

#[test]
fn one_click_is_enough() {
    // A FocusScope above a TouchArea takes the first press for the focus.
    use i_slint_backend_testing::ElementHandle;
    use slint::platform::PointerEventButton;
    let (_dir, ui, _app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1200.0, 800.0));
    ui.show().unwrap();
    let find = |label: &str| {
        ElementHandle::find_by_accessible_label(&ui, label)
            .find(|e| {
                matches!(
                    e.accessible_role(),
                    Some(
                        i_slint_backend_testing::AccessibleRole::Button
                            | i_slint_backend_testing::AccessibleRole::Switch
                    )
                )
            })
            .unwrap_or_else(|| panic!("no button {label}"))
    };
    assert!(!ui.get_settings_open());
    find("Settings").mock_single_click(PointerEventButton::Left);
    assert!(ui.get_settings_open(), "one click on a Button");
    find("Done").mock_single_click(PointerEventButton::Left);
    assert!(!ui.get_settings_open());

    let toggle = find("Include subfolders");
    assert_eq!(toggle.accessible_checked(), Some(false));
    toggle.mock_single_click(PointerEventButton::Left);
    assert_eq!(toggle.accessible_checked(), Some(true), "one click on a Toggle");
}

#[test]
fn panes_resize_with_a_divider_and_remember_it() {
    use slint::platform::PointerEventButton;
    let (dir, ui, _app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.show().unwrap();
    assert!(!ui.get_narrow());
    let width = |name: &str| element(&ui, name).size().width;
    let before = width("RecipePanel");
    assert!((before - 1280.0 * 0.34).abs() < 2.0, "{before}");

    // Drag the divider 200 px to the left: the recipe panel grows.
    let c = center(&element(&ui, "Splitter"));
    element(&ui, "Splitter").mock_drag(slint::LogicalPosition::new(c.x - 200.0, c.y), PointerEventButton::Left);
    let after = width("RecipePanel");
    assert!((after - (before + 200.0)).abs() < 3.0, "{before} -> {after}");
    let saved =
        || persist::load_settings(&Dirs { config: dir.path().join("config"), data: dir.path().join("data") }).value.0;
    assert!((saved().layout.recipe_ratio - after / 1280.0).abs() < 0.01, "saved after the drag");

    // Far right: the panel keeps its minimum; far left: the preview keeps its own.
    let c = center(&element(&ui, "Splitter"));
    element(&ui, "Splitter").mock_drag(slint::LogicalPosition::new(1279.0, c.y), PointerEventButton::Left);
    assert!(width("RecipePanel") >= 319.0, "{}", width("RecipePanel"));
    let c = center(&element(&ui, "Splitter"));
    element(&ui, "Splitter").mock_drag(slint::LogicalPosition::new(1.0, c.y), PointerEventButton::Left);
    assert!(width("PreviewPane") >= 419.0, "{}", width("PreviewPane"));

    // Double-click resets the default and saves it.
    let c = center(&element(&ui, "Splitter"));
    press_release(&ui, c);
    press_release(&ui, c);
    assert!((ui.get_recipe_ratio() - 0.34).abs() < 0.001, "{}", ui.get_recipe_ratio());
    assert!((saved().layout.recipe_ratio - 0.34).abs() < 0.001);
}

/// The divider in Inspect follows the pointer while it is dragged (step by
/// step, as a hand moves it) and the result is remembered.
#[test]
fn the_inspect_divider_follows_the_pointer() {
    use i_slint_backend_testing::ElementHandle;
    use slint::platform::{PointerEventButton, WindowEvent};
    let (dir, ui, app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.show().unwrap();
    ui.global::<Library>().invoke_add_step("case".into());
    app.ctx.set_mode(1);
    let divider = || {
        // The Rename page keeps its own divider further right; this is the
        // one between the steps and the step settings.
        ElementHandle::find_by_element_type_name(&ui, "Splitter")
            .filter(|s| s.size().height > 100.0)
            .min_by(|a, b| a.absolute_position().x.total_cmp(&b.absolute_position().x))
            .expect("divider")
    };
    let start = center(&divider());
    let before = ui.global::<Inspect>().get_ratio();
    let total = 1280.0 - 32.0; // the page's padding on both sides
    ui.window().dispatch_event(WindowEvent::PointerMoved { position: start });
    ui.window().dispatch_event(WindowEvent::PointerPressed { position: start, button: PointerEventButton::Left });
    for step in 1..=5 {
        let position = slint::LogicalPosition::new(start.x + 20.0 * step as f32, start.y);
        ui.window().dispatch_event(WindowEvent::PointerMoved { position });
        // The divider is under the pointer after every move.
        let at = center(&divider()).x;
        assert!((at - position.x).abs() < 3.0, "step {step}: divider at {at}, pointer at {}", position.x);
    }
    let end = slint::LogicalPosition::new(start.x + 100.0, start.y);
    ui.window().dispatch_event(WindowEvent::PointerReleased { position: end, button: PointerEventButton::Left });
    let after = ui.global::<Inspect>().get_ratio();
    // The ratio is the right pane's share: 100 px to the right makes it smaller.
    assert!((after - (before - 100.0 / total)).abs() < 0.01, "{before} -> {after}");
    let saved =
        persist::load_settings(&Dirs { config: dir.path().join("config"), data: dir.path().join("data") }).value.0;
    assert!((saved.layout.workbench_ratio - after).abs() < 0.001);
}

#[test]
fn narrow_windows_slide_the_recipe_in() {
    let (_dir, ui, _app) = setup();
    ui.window().set_size(slint::LogicalSize::new(700.0, 520.0));
    ui.show().unwrap();
    assert!(ui.get_narrow());
    assert!(i_slint_backend_testing::ElementHandle::find_by_element_type_name(&ui, "Splitter").next().is_none());
    // Closed while there is nothing to show, toggled by the Recipe button.
    assert!(!ui.get_recipe_open());
    let toggle = i_slint_backend_testing::ElementHandle::find_by_accessible_label(&ui, "Recipe (0)")
        .find(|e| e.type_name().is_some_and(|t| t == "Button"))
        .expect("recipe toggle in narrow windows");
    press_release(&ui, center(&toggle));
    assert!(ui.get_recipe_open());
    press_release(&ui, center(&toggle));
    assert!(!ui.get_recipe_open());
    press_release(&ui, center(&toggle));
    assert!(ui.get_recipe_open());
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(250));
    let panel = element(&ui, "RecipePanel");
    assert!(panel.size().width <= 700.0 * 0.92 + 1.0);
    assert!(panel.absolute_position().x + panel.size().width <= 701.0, "inside the window");
    // Wide again: docked, the divider is back.
    ui.window().set_size(slint::LogicalSize::new(1100.0, 700.0));
    assert!(!ui.get_narrow());
    assert!(i_slint_backend_testing::ElementHandle::find_by_element_type_name(&ui, "Splitter").next().is_some());
}

#[test]
fn dialogs_and_history_fit_small_windows() {
    let (_dir, ui, _app) = setup();
    ui.window().set_size(slint::LogicalSize::new(640.0, 480.0));
    ui.show().unwrap();
    assert_eq!(ui.window().size().to_logical(ui.window().scale_factor()).width as u32, 640);
    ui.invoke_open_settings();
    assert!(ui.get_settings_open());
    let modals: Vec<_> = i_slint_backend_testing::ElementHandle::find_by_element_type_name(&ui, "Modal").collect();
    assert!(!modals.is_empty(), "the settings dialog is shown");
    for e in modals {
        let (p, s) = (e.absolute_position(), e.size());
        assert!(p.x >= 0.0 && p.y >= 0.0 && p.x + s.width <= 640.5 && p.y + s.height <= 480.5, "{p:?} {s:?}");
    }
    let done = i_slint_backend_testing::ElementHandle::find_by_accessible_label(&ui, "Done")
        .find(|e| e.type_name().is_some_and(|t| t == "Button"));
    if let Some(d) = done {
        let (p, s) = (d.absolute_position(), d.size());
        assert!(p.y + s.height <= 480.5 && p.x + s.width <= 640.5, "{p:?} {s:?}");
    }
    ui.invoke_close_settings();
    ui.invoke_open_history();
    // Long wrapped text in a dialog wraps inside the card instead of widening it.
    ui.set_failure("x ".repeat(400).into());
    for e in i_slint_backend_testing::ElementHandle::find_by_element_type_name(&ui, "Modal") {
        assert!(e.size().width <= 640.5);
    }
}

#[test]
fn workbench_end_to_end() {
    let (dir, ui, app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1400.0, 900.0));
    ui.show().unwrap();
    let files = dir.path().join("files");
    std::fs::create_dir_all(&files).unwrap();
    for n in ["a_1.txt", "b_2.txt", "c_3.txt"] {
        std::fs::write(files.join(n), "x").unwrap();
    }
    app.ctx.add_paths(vec![files.clone()]);
    ui.global::<Library>().invoke_add_step("case".into());
    ui.global::<Fields>().invoke_chosen("mode".into(), 3); // UPPER
    ui.global::<Library>().invoke_add_step("number".into());
    app.ctx.st.borrow_mut().wb = crate::workbench::Workbench::with_seed(7);

    ui.invoke_mode_changed(1);
    assert_eq!(ui.get_mode(), 1);
    let saved =
        persist::load_settings(&Dirs { config: dir.path().join("config"), data: dir.path().join("data") }).value.0;
    assert_eq!(saved.layout.mode, 1, "the mode is remembered");
    preview_now(&app);
    assert!(ui.global::<Inspect>().get_has_example());
    assert_eq!(ui.global::<Inspect>().get_original(), "a_1.txt");
    let flow = ui.global::<Inspect>().get_flow();
    assert_eq!(flow.row_count(), 2);
    let row1 = flow.row_data(1).unwrap();
    assert_eq!(row1.state, 1, "applied");
    let name: String = row1.name.iter().map(|p| p.text.to_string()).collect();
    assert_eq!(name, "+ 1␣", "only what the step changed");
    assert!(row1.name.iter().any(|p| p.kind == crate::workbench::INSERTED));

    // Random: another file.
    ui.global::<Inspect>().invoke_random();
    assert_ne!(ui.global::<Inspect>().get_original(), "a_1.txt");
    ui.global::<Inspect>().invoke_back();
    assert_eq!(ui.global::<Inspect>().get_original(), "a_1.txt");

    // Search and pick.
    ui.global::<Inspect>().invoke_search("C_".into());
    assert_eq!(ui.global::<Inspect>().get_search_results().row_count(), 1);
    ui.global::<Inspect>().invoke_pick(0);
    assert_eq!(ui.global::<Inspect>().get_original(), "c_3.txt");

    // Pin by key.
    key(&ui, "p");
    assert_eq!(ui.global::<Inspect>().get_pins().row_count(), 1);
    key(&ui, "P");
    assert_eq!(ui.global::<Inspect>().get_pins().row_count(), 0);

    // Stop after step 1: later steps dim, renaming is off until a full preview.
    preview_now(&app);
    assert!(ui.get_can_rename());
    ui.global::<Inspect>().invoke_stop(0);
    assert_eq!(ui.global::<Inspect>().get_stop_at(), 0);
    preview_now(&app);
    assert!(!ui.get_can_rename());
    assert_eq!(ui.global::<Inspect>().get_flow().row_data(1).unwrap().state, 6);
    ui.global::<Inspect>().invoke_clear_stop();
    assert!(!ui.get_can_rename(), "still the partial preview");
    preview_now(&app);
    assert!(ui.get_can_rename());

    // The recipe item shows the recipe settings.
    ui.global::<CurrentRecipe>().invoke_select_step(-1);
    assert!(ui.global::<OptionsForm>().get_sections().row_count() > 0);

    // Text view: valid text applies after the pause, invalid text reports.
    ui.global::<Inspect>().set_text_view(true);
    assert!(ui.global::<Inspect>().get_text().contains("type = \"number\""));
    ui.global::<Inspect>()
        .invoke_text_edited("schema = 1\nname = \"t\"\n# mine\n[[step]]\ntype = \"case\"\nmode = \"lower\"\n".into());
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(400));
    assert_eq!(ui.global::<CurrentRecipe>().get_steps().row_count(), 1);
    assert!(app.ctx.st.borrow().original().is_some_and(|o| o.contains("# mine")));
    ui.global::<Inspect>().invoke_text_edited("schema = 1\nname = [".into());
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(400));
    assert!(!ui.global::<Inspect>().get_text_error().is_empty());
    assert_eq!(ui.global::<CurrentRecipe>().get_steps().row_count(), 1, "the last valid recipe stays");

    // Back to Simple: the stop is gone, the page too.
    ui.global::<Inspect>().invoke_stop(0);
    ui.invoke_mode_changed(0);
    assert_eq!(app.ctx.st.borrow().wb.stop_at, None);
}

#[test]
fn long_dropdowns_search_as_you_type() {
    assert!(matches_words("Camera model", "cam MOD"));
    assert!(!matches_words("Camera model", "lens"));
    let (_dir, ui, _app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.show().unwrap();
    // The recipe chooser lists more than six recipes: it has a search box.
    // The recipe chooser at the top of the recipe panel.
    let select = i_slint_backend_testing::ElementHandle::find_by_element_type_name(&ui, "Select")
        .find(|s| s.absolute_position().y < 200.0)
        .expect("recipe chooser");
    press_release(&ui, center(&select));
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
    for ch in "photo".chars() {
        key(&ui, &ch.to_string());
    }
    key(&ui, &SharedString::from(slint::platform::Key::Return));
    assert!(ui.global::<CurrentRecipe>().get_name().contains("photos"), "{}", ui.global::<CurrentRecipe>().get_name());

    // The steps library: typing narrows it, Enter adds the first match.
    ui.global::<CurrentRecipe>().invoke_new();
    ui.global::<Library>().invoke_add_step("case".into());
    ui.global::<CurrentRecipe>().invoke_select_step(-1);
    let add = i_slint_backend_testing::ElementHandle::find_by_accessible_label(&ui, "Add step")
        .find(|e| e.type_name().is_some_and(|t| t == "Button"))
        .expect("add step button");
    press_release(&ui, center(&add));
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
    for ch in "counter".chars() {
        key(&ui, &ch.to_string());
    }
    assert_eq!(ui.global::<Library>().get_items().row_count(), 1);
    key(&ui, &SharedString::from(slint::platform::Key::Return));
    let kinds: Vec<String> = ui.global::<CurrentRecipe>().get_steps().iter().map(|s| s.kind.to_string()).collect();
    assert_eq!(kinds.last().map(String::as_str), Some("number"), "{kinds:?}");
}

#[test]
fn density_is_applied_and_remembered() {
    let (dir, ui, _app) = setup();
    assert_eq!(ui.global::<Theme>().get_density(), 1, "comfortable by default");
    ui.invoke_density_changed(2);
    assert_eq!(ui.global::<Theme>().get_density(), 2);
    assert!(ui.global::<Theme>().get_row_h() > 40.0);
    let saved =
        persist::load_settings(&Dirs { config: dir.path().join("config"), data: dir.path().join("data") }).value.0;
    assert_eq!(saved.density, 2);
    ui.invoke_density_changed(9);
    assert_eq!(ui.global::<Theme>().get_density(), 2, "clamped");
}

/// The empty window shows as many goal cards as fit, so the recent folders
/// below them stay in view; "Show all" brings the rest.
#[test]
fn goal_cards_leave_room_for_the_recent_folders() {
    use i_slint_backend_testing::ElementHandle;
    let (_dir, ui, _app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    let folders: Vec<SharedString> = (1..=5).map(|n| format!("/pictures/{n}").into()).collect();
    ui.global::<Files>().set_recent(ModelRc::new(VecModel::from(folders)));
    ui.show().unwrap();

    let find = |label: &str| ElementHandle::find_by_accessible_label(&ui, label).next();
    assert!(find("Sort photos into day folders").is_some());
    let last = find("/pictures/5").expect("the last recent folder");
    assert!(last.absolute_position().y + last.size().height < 740.0, "above the bottom bar");
    assert!(find("Add a checksum").is_none());

    find("Show all").expect("show all").mock_single_click(slint::platform::PointerEventButton::Left);
    assert!(find("Show all").is_none());
    assert!(find("Add a checksum").is_some());
}

/// The details panel lists what a file really has; a click on a value puts
/// it into the name: into the selected template, or as a new step.
#[test]
fn file_details_list_values_and_add_them_to_the_name() {
    use i_slint_backend_testing::ElementHandle;
    let (dir, ui, app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.show().unwrap();
    let root = dir.path().join("Trip");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.txt"), b"hello").unwrap();
    {
        let mut st = app.ctx.st.borrow_mut();
        st.replace_paths(&[root]);
        st.touch(true);
    }
    preview_now(&app);
    ui.global::<Selection>().invoke_press(0, false, false);
    let details = ui.global::<Details>();
    assert_eq!(details.get_file(), "a.txt");
    let values: Vec<(String, String)> =
        details.get_values().iter().map(|v| (v.name.to_string(), v.value.to_string())).collect();
    assert!(values.contains(&("parent".to_owned(), "Trip".to_owned())), "{values:?}");
    assert!(values.iter().all(|(_, v)| !v.is_empty()), "only values the file has");
    assert!(!values.iter().any(|(n, _)| n.starts_with("audio.")), "a text file has no tags");

    // Counting which files have which values (what the panel does when it
    // opens): values read from the file's content get "n of m".
    {
        let now = app.ctx.model.latest().unwrap();
        let paths: Vec<PathBuf> = now.plan.rows.iter().map(|r| r.source.clone()).collect();
        let stop = AtomicBool::new(false);
        let (have, total) = counts::count(&paths, &*app.ctx.worker.meta, &stop).unwrap();
        assert_eq!((have.len(), total), (0, 1), "a text file has no such values");
        stop.store(true, Ordering::Relaxed);
        assert!(counts::count(&paths, &*app.ctx.worker.meta, &stop).is_none(), "a stopped count gives nothing");
    }

    // No step yet: the value becomes a new step.
    details.set_open(true);
    let parent = ElementHandle::find_by_accessible_label(&ui, "Folder")
        .find(|e| e.accessible_value().as_deref() == Some("Trip"))
        .expect("the value is listed");
    parent.mock_single_click(slint::platform::PointerEventButton::Left);
    assert!(!details.get_open());
    let text = recipe::save("", &app.ctx.st.borrow().recipe).unwrap();
    assert!(text.contains("type = \"insert\"") && text.contains("text = \" {parent}\""), "{text}");
    preview_now(&app);
    assert_eq!(ui.global::<Files>().get_rows().row_data(0).unwrap().target, "a Trip.txt");

    // A template is selected: the value goes into it; dates get a format.
    details.invoke_use("modified".into());
    let text = recipe::save("", &app.ctx.st.borrow().recipe).unwrap();
    assert!(text.contains("text = \" {parent}{modified:%Y-%m-%d}\""), "{text}");
    assert_eq!(ui.global::<CurrentRecipe>().get_steps().row_count(), 1);
}

/// In every language each step reads as a sentence whose slots are real
/// fields, and switching the language in Settings changes the texts at once.
#[test]
fn sentences_fit_their_fields_in_every_language_and_the_language_switches_live() {
    let (dir, ui, app) = setup();
    let strings = ui.global::<Strings>();
    assert_eq!(strings.invoke_step_title("number".into()), "Number");
    for (i, (code, _)) in language::LANGUAGES.iter().enumerate() {
        ui.invoke_language_changed(i as i32 + 1);
        for (_, kind) in recipe_edit::LIBRARY {
            ui.global::<CurrentRecipe>().invoke_new();
            ui.invoke_confirm_done(true);
            ui.global::<Library>().invoke_add_step((*kind).into());
            let form = ui.global::<StepForm>();
            assert!(form.get_sentence().row_count() > 0, "{code}, {kind}: the sentence names a field the step lacks");
            assert_eq!(fields(&ui).len(), visible_fields(&app), "{code}, {kind}");
        }
        // The recipe settings' sentences fit their fields too.
        let sections = ui.global::<OptionsForm>().get_sections();
        for (i, id) in ["files", "order", "result"].iter().enumerate() {
            let s = sections.row_data(i).unwrap();
            assert_eq!(s.id, *id);
            assert!(s.sentence.iter().any(|p| p.is_field), "{code}, {id}: the sentence lost its fields");
        }
    }
    ui.invoke_language_changed(2);
    assert_eq!(strings.invoke_step_title("number".into()), "Nummer");
    // Engine messages are shown in German.
    ui.global::<CurrentRecipe>().invoke_new();
    ui.invoke_confirm_done(true);
    ui.global::<Library>().invoke_add_step("pad_numbers".into());
    ui.global::<Fields>().invoke_edited("digits".into(), "0".into());
    let errors: Vec<String> = ui.global::<StepForm>().get_errors().iter().map(|e| e.to_string()).collect();
    assert!(errors.iter().any(|e| e.contains("1 bis 12 Stellen")), "{errors:?}");
    // The choice is remembered.
    let saved = std::fs::read_to_string(dir.path().join("config/settings.toml")).unwrap();
    assert!(saved.contains("language = \"de\""), "{saved}");
    // Back to English, for the tests that share this thread's texts.
    ui.invoke_language_changed(1);
    assert_eq!(strings.invoke_step_title("number".into()), "Number");
}

/// Inspect names an example's problem in the language chosen in Settings.
#[test]
fn inspect_shows_problems_in_the_chosen_language() {
    let (dir, ui, app) = setup();
    let file = dir.path().join("song.txt");
    std::fs::write(&file, "x").unwrap();
    app.ctx.add_paths(vec![file]);
    ui.invoke_language_changed(2);
    ui.global::<Library>().invoke_add_step("info".into());
    ui.invoke_mode_changed(1);
    preview_now(&app);
    let page = ui.global::<Inspect>();
    assert_eq!(page.get_problem_text(), "Kein Wert für „Interpret“.");
    assert_eq!(page.get_flow().row_data(0).unwrap().note, "Kein Wert für „Interpret“.");
    ui.invoke_language_changed(1);
    assert_eq!(page.get_problem_text(), "No value for “Artist”.");
}

/// Ctrl+K lists commands, steps, goals and saved recipes for the typed
/// text, and runs the chosen one from the keyboard.
#[test]
fn the_command_palette_finds_and_runs_things() {
    use i_slint_backend_testing::ElementHandle;
    let (_dir, ui, _app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.show().unwrap();
    let palette = ui.global::<Palette>();
    let titles = |p: &Palette| p.get_results().iter().map(|r| r.title.to_string()).collect::<Vec<_>>();
    palette.invoke_search("".into());
    assert_eq!(titles(&palette)[0], "Add files…");
    // Steps are found by what they do, not only by their name.
    palette.invoke_search("counter".into());
    assert_eq!(titles(&palette), ["Add step: Number"]);
    palette.invoke_search("zzz nothing".into());
    assert!(titles(&palette).is_empty());

    // By keyboard: open, type, arrow down, Enter.
    palette.set_open(true);
    palette.invoke_search("".into());
    // The panel exists once it is looked at; it then takes the focus.
    assert!(ElementHandle::find_by_accessible_label(&ui, "Commands").next().is_some());
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
    for ch in "add step case".chars() {
        key(&ui, &ch.to_string());
    }
    assert_eq!(titles(&palette), ["Add step: Change case"]);
    key(&ui, &SharedString::from(slint::platform::Key::Return));
    assert!(!palette.get_open());
    assert_eq!(ui.global::<CurrentRecipe>().get_steps().row_data(0).unwrap().kind, "case");

    let strings = ui.global::<Strings>();
    assert!(palette::COMMANDS.iter().all(|c| !strings.invoke_palette_action(*c).is_empty()));

    // Goals and mode switches run too.
    let run = |command| palette.invoke_run(PaletteItem { command, ..Default::default() });
    run(Command::ModeInspect);
    assert_eq!(ui.get_mode(), 1);
    run(Command::ModeRename);
    ui.global::<CurrentRecipe>().invoke_new();
    ui.invoke_confirm_done(true);
    palette.invoke_run(PaletteItem { group: PaletteGroup::Goal, id: "series".into(), ..Default::default() });
    assert!(ui.global::<CurrentRecipe>().get_steps().row_count() >= 2);
}
