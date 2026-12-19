use slint::Model;

use super::*;
use crate::persist::Workspace;
use crate::{Field, StepForm};

pub(super) fn setup() -> (tempfile::TempDir, AppWindow, App) {
    i_slint_backend_testing::init_no_event_loop();
    let dir = tempfile::tempdir().unwrap();
    let dirs = Dirs { config: dir.path().join("config"), data: dir.path().join("data") };
    let ui = AppWindow::new().unwrap();
    let app = install(&ui, Vec::new(), Some(dirs)).unwrap();
    (dir, ui, app)
}

/// The fields the step editor shows.
pub(super) fn fields(ui: &AppWindow) -> Vec<Field> {
    let form = ui.global::<StepForm>();
    let sentence = form.get_sentence().iter().filter(|p| p.is_field).map(|p| p.field).collect::<Vec<_>>();
    sentence.into_iter().chain(form.get_blocks().iter()).chain(form.get_more().iter()).collect()
}

/// How many fields the selected step has for its current settings.
fn visible_fields(app: &App) -> usize {
    let st = app.ctx.st.borrow();
    recipe_edit::fields(&st.recipe, st.selected_step as usize).iter().filter(|f| !f.hidden).count()
}

#[test]
fn one_click_is_enough() {
    // A FocusScope above a TouchArea used to swallow the first press
    // (it takes focus instead), so buttons needed two clicks.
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

/// Renders the app with the software renderer and writes PPM screenshots
/// to `EDICT_SHOTS` (a folder): the Number step with its result
/// line, the steps library and the insert picker. Run alone:
/// `cargo test -p edict-app screenshots -- --ignored`.
#[test]
#[ignore = "writes screenshots for a visual check"]
fn screenshots() {
    use i_slint_backend_testing::ElementHandle;
    use slint::platform::{PointerEventButton, WindowEvent};

    use super::shots::{software_window, write_ppm};

    let Some(out) = std::env::var_os("EDICT_SHOTS").map(PathBuf::from) else { return };
    let (w, h) = (1280u32, 860u32);
    let window = software_window(w, h);
    let dir = tempfile::tempdir().unwrap();
    let dirs = Dirs { config: dir.path().join("config"), data: dir.path().join("data") };
    let ui = AppWindow::new().unwrap();
    let _app = install(&ui, Vec::new(), Some(dirs)).unwrap();
    ui.show().unwrap();
    let shot = |name: &str| write_ppm(&window, &out.join(format!("{name}.ppm")));
    let click = |label: &str| {
        let e = ElementHandle::find_by_accessible_label(&ui, label)
            .find(|e| e.type_name().is_some_and(|t| t == "Button"))
            .unwrap_or_else(|| panic!("no button {label}"));
        let (p, s) = (e.absolute_position(), e.size());
        let position = slint::LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0);
        ui.window().dispatch_event(WindowEvent::PointerMoved { position });
        ui.window().dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
        ui.window().dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
    };
    ui.global::<Library>().invoke_add_step("date".into());
    ui.global::<Library>().invoke_add_step("number".into());
    for (sw, sh) in [(1600u32, 1000u32), (1024, 700), (700, 520)] {
        window.set_size(slint::PhysicalSize::new(sw, sh));
        shot(&format!("0-size-{sw}x{sh}"));
    }
    window.set_size(slint::PhysicalSize::new(w, h));
    ui.global::<StepForm>().set_result_state(1);
    ui.global::<StepForm>().set_result_before("2024-07-15 IMG_0042.jpg".into());
    ui.global::<StepForm>().set_result_after("001 2024-07-15 IMG_0042.jpg".into());
    shot("1-number-step");
    // Off-screen elements aren't found: close the editor so the button shows.
    ui.global::<CurrentRecipe>().invoke_select_step(-1);
    click("Add step");
    shot("2-library");
    ui.global::<Library>().invoke_search("date".into());
    shot("2b-library-search");
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: slint::platform::Key::Escape.into() });
    // A long dropdown with its search box, filtered.
    ui.global::<Library>().invoke_add_step("info".into());
    // The "Value" dropdown of the info step (the one below the step cards).
    let value_select = ElementHandle::find_by_element_type_name(&ui, "Select")
        .filter(|s| s.absolute_position().y > 400.0 && s.absolute_position().x > 800.0)
        .min_by(|a, b| a.absolute_position().y.total_cmp(&b.absolute_position().y));
    if let Some(sel) = value_select {
        let (p, s) = (sel.absolute_position(), sel.size());
        let c = slint::LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0);
        ui.window().dispatch_event(WindowEvent::PointerPressed { position: c, button: PointerEventButton::Left });
        ui.window().dispatch_event(WindowEvent::PointerReleased { position: c, button: PointerEventButton::Left });
        shot("2c-select-open");
        for ch in "cam".chars() {
            ui.window().dispatch_event(WindowEvent::KeyPressed { text: ch.to_string().into() });
            ui.window().dispatch_event(WindowEvent::KeyReleased { text: ch.to_string().into() });
        }
        shot("2d-select-search");
        ui.window().dispatch_event(WindowEvent::KeyPressed { text: slint::platform::Key::Escape.into() });
    }
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: slint::platform::Key::Escape.into() });
    ui.window().dispatch_event(WindowEvent::KeyReleased { text: slint::platform::Key::Escape.into() });
    ui.global::<Library>().invoke_add_step("template".into());
    let sample = dir.path().join("IMG_0042.jpg");
    std::fs::write(&sample, "x").unwrap();
    let meta = edict_meta::MetaCache::new(Arc::new(edict_engine::fs::RealFs));
    ui.global::<TokenSearch>().set_tokens(ModelRc::new(VecModel::from(token_chips(&sample, &meta))));
    ui.global::<StepForm>().set_result_state(1);
    ui.global::<StepForm>().set_result_before("IMG_0042.jpg".into());
    ui.global::<StepForm>().set_result_after("IMG_0042 2024-07-15.jpg".into());
    shot("3-custom-name");
    click("Insert value…");
    shot("4-insert-picker");

    // Workbench with real files, a pin and a stop.
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: slint::platform::Key::Escape.into() });
    let files = dir.path().join("Holiday 2024");
    std::fs::create_dir_all(&files).unwrap();
    for n in ["IMG_0042.jpg", "IMG_0043.jpg", "beach_party [HD].jpg", "notes.txt"] {
        std::fs::write(files.join(n), "x").unwrap();
    }
    _app.ctx.add_paths(vec![files.clone()]);
    {
        let mut st = _app.ctx.st.borrow_mut();
        st.recipe.steps.clear();
        for s in [
            "type = \"clean\"",
            "type = \"case\"\nmode = \"title\"",
            "type = \"date\"\nsource = \"modified\"",
            "type = \"number\"\ndigits = 3\nposition = \"end\"",
        ] {
            st.recipe.steps.push(toml::from_str(s).unwrap());
        }
        st.selected_step = 1;
    }
    _app.ctx.refresh_recipe();
    ui.invoke_mode_changed(1);
    preview_now(&_app);
    ui.global::<Inspect>().invoke_search("beach".into());
    ui.global::<Inspect>().invoke_pick(0);
    ui.global::<Inspect>().invoke_pin();
    ui.global::<Inspect>().invoke_search("0043".into());
    ui.global::<Inspect>().invoke_pick(0);
    ui.global::<Inspect>().invoke_pin();
    ui.global::<Inspect>().invoke_search("0042".into());
    ui.global::<Inspect>().invoke_pick(0);
    preview_now(&_app);
    shot("5-workbench");
    // Mid-drag: the floating card keeps its own height.
    {
        let cards: Vec<_> = ElementHandle::find_by_element_type_name(&ui, "FlowItem").collect();
        if let Some(c) = cards.get(1) {
            let (p, s) = (c.absolute_position(), c.size());
            let start = slint::LogicalPosition::new(p.x + 200.0, p.y + s.height / 2.0);
            ui.window().dispatch_event(WindowEvent::PointerMoved { position: start });
            ui.window()
                .dispatch_event(WindowEvent::PointerPressed { position: start, button: PointerEventButton::Left });
            for dy in [10.0, 40.0, 90.0] {
                let to = slint::LogicalPosition::new(start.x, start.y + dy);
                ui.window().dispatch_event(WindowEvent::PointerMoved { position: to });
            }
            shot("5b-workbench-drag");
            ui.window().dispatch_event(WindowEvent::KeyPressed { text: slint::platform::Key::Escape.into() });
            let to = slint::LogicalPosition::new(start.x, start.y + 90.0);
            ui.window().dispatch_event(WindowEvent::PointerReleased { position: to, button: PointerEventButton::Left });
        }
    }
    ui.global::<Inspect>().invoke_stop(2);
    preview_now(&_app);
    shot("6-workbench-stop");
    window.set_size(slint::PhysicalSize::new(760, 560));
    shot("7-workbench-narrow");

    // Long names and a step that creates folders.
    window.set_size(slint::PhysicalSize::new(w, h));
    ui.global::<Inspect>().invoke_clear_stop();
    let long = "Summer holiday in Portugal with the whole family - beach day at Praia da Marinha (original export, full resolution).jpg";
    std::fs::write(files.join(long), "x").unwrap();
    {
        let mut st = _app.ctx.st.borrow_mut();
        st.touch(true);
        st.recipe.steps.clear();
        for s in [
            "type = \"folders\"\nby = \"year_slash_day\"\nsource = \"modified\"",
            "type = \"template\"\npattern = \"{modified:%Y-%m-%d %H.%M.%S} {stem} - {parent} - copy of the original\"",
            "type = \"number\"\ndigits = 4\nposition = \"end\"",
        ] {
            st.recipe.steps.push(toml::from_str(s).unwrap());
        }
        st.selected_step = 0;
    }
    _app.ctx.refresh_recipe();
    preview_now(&_app);
    ui.global::<Inspect>().invoke_search("Portugal".into());
    ui.global::<Inspect>().invoke_pick(0);
    ui.global::<Inspect>().invoke_pin();
    preview_now(&_app);
    shot("8-workbench-long");
    ui.invoke_mode_changed(0);
    ui.global::<CurrentRecipe>().invoke_select_step(1);
    shot("9-simple-long");
    for d in 0..3 {
        ui.invoke_density_changed(d);
        shot(&format!("10-density-{d}"));
    }
    // The recipe's settings, opened from the summary line.
    ui.invoke_density_changed(1);
    ui.global::<CurrentRecipe>().invoke_select_step(-1);
    ui.global::<OptionsForm>().invoke_toggle();
    shot("11-options");
    ui.global::<OptionsForm>().invoke_toggle();
    // Problems and their fixes: every file gets the same name, one has no artist.
    ui.global::<CurrentRecipe>().invoke_new();
    ui.invoke_confirm_done(true);
    ui.global::<Library>().invoke_add_step("set".into());
    ui.global::<Fields>().invoke_edited("text".into(), "holiday: best".into());
    ui.global::<Library>().invoke_add_step("info".into());
    preview_now(&_app);
    ui.global::<Problems>().set_open(true);
    shot("12-problems");
    ui.global::<Problems>().set_open(false);
    // Taking a name apart.
    ui.global::<CurrentRecipe>().invoke_new();
    ui.invoke_confirm_done(true);
    ui.global::<Library>().invoke_add_step("extract".into());
    ui.global::<Library>().invoke_add_step("set".into());
    ui.global::<Fields>().invoke_edited("text".into(), "Show - S{part.season:02}E{part.episode:03}".into());
    ui.global::<CurrentRecipe>().invoke_select_step(0);
    preview_now(&_app);
    shot("13-extract");
    // The condition builder: a step's "only for files where…".
    ui.global::<Conditions>().invoke_add("when".into());
    ui.global::<Conditions>().invoke_set_op("when".into(), 0, "one_of".into());
    ui.global::<Conditions>().invoke_set_value("when".into(), 0, "jpg, png".into());
    ui.global::<Conditions>().invoke_add("when".into());
    ui.global::<StepForm>().set_more_open(true);
    preview_now(&_app);
    shot("15-condition");
    // The date picker of a condition on a date.
    {
        let conditions = ui.global::<Conditions>();
        conditions.invoke_set_token("when".into(), 1, "modified".into());
        conditions.invoke_set_op("when".into(), 1, "ge".into());
        conditions.invoke_set_value("when".into(), 1, "2024-07-15 14:30".into());
        preview_now(&_app);
        if let Some(b) = ElementHandle::find_by_accessible_label(&ui, "Pick a date").next() {
            b.mock_single_click(PointerEventButton::Left);
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
            shot("25-date-picker");
            if let Some(t) = ElementHandle::find_by_accessible_label(&ui, "July 2024").next() {
                t.mock_single_click(PointerEventButton::Left);
                i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
                shot("26-date-picker-months");
            }
            if let Some(t) = ElementHandle::find_by_accessible_label(&ui, "Year").next() {
                t.mock_single_click(PointerEventButton::Left);
                i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
                shot("27-date-picker-years");
            }
            let position = slint::LogicalPosition::new(300.0, 700.0);
            let button = PointerEventButton::Left;
            ui.window().dispatch_event(WindowEvent::PointerPressed { position, button });
            ui.window().dispatch_event(WindowEvent::PointerReleased { position, button });
        }
        conditions.invoke_remove("when".into(), 1);
        conditions.invoke_add("when".into());
        preview_now(&_app);
    }
    // The hint on a row button.
    if let Some(b) = ElementHandle::find_by_accessible_label(&ui, "File details").next() {
        let (p, s) = (b.absolute_position(), b.size());
        let position = slint::LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0);
        ui.window().dispatch_event(WindowEvent::PointerMoved { position });
        std::thread::sleep(Duration::from_millis(450));
        slint::platform::update_timers_and_animations();
        shot("22-row-hint");
        ui.window().dispatch_event(WindowEvent::PointerMoved { position: slint::LogicalPosition::new(300.0, 700.0) });
    }
    // Several rows selected: the bar, and "files like these" in a step.
    ui.global::<Selection>().invoke_press(0, false, false);
    ui.global::<Selection>().invoke_press(2, true, false);
    shot("23-selection");
    ui.global::<Selection>().invoke_act("clear".into());
    // Settings.
    ui.invoke_open_settings();
    shot("24-settings");
    ui.invoke_close_settings();
    // A group of steps, open and folded.
    ui.global::<CurrentRecipe>().invoke_new();
    ui.invoke_confirm_done(true);
    for kind in ["clean", "case", "date", "number"] {
        ui.global::<Library>().invoke_add_step(kind.into());
    }
    let groups = ui.global::<Groups>();
    groups.invoke_action(0, "group".into());
    ui.set_prompt_value("Tidy up".into());
    ui.invoke_prompt_done(true);
    groups.invoke_action(1, "join".into());
    ui.global::<CurrentRecipe>().invoke_select_step(1);
    preview_now(&_app);
    shot("20-group");
    groups.invoke_action(0, "fold".into());
    shot("21-group-folded");
    // Rename by example and the command palette.
    ui.global::<CurrentRecipe>().invoke_new();
    ui.invoke_confirm_done(true);
    preview_now(&_app);
    ui.global::<Selection>().invoke_press(1, false, false);
    ui.global::<Example>().invoke_changed("".into());
    ui.global::<Example>().set_open(true);
    ui.global::<Example>().invoke_changed("Holiday 0042 - S01E42.jpg".into());
    shot("18-example");
    ui.global::<Example>().set_open(false);
    ui.global::<Palette>().invoke_search("add".into());
    ui.global::<Palette>().set_open(true);
    shot("19-palette");
    ui.global::<Palette>().set_open(false);
    ui.invoke_language_changed(2);
    shot("16-german");
    ui.global::<Problems>().set_open(true);
    shot("17-german-problems");
    ui.global::<Problems>().set_open(false);
    ui.invoke_language_changed(1);
    ui.global::<StepForm>().set_more_open(false);
    ui.global::<Selection>().invoke_press(0, false, false);
    ui.global::<Details>().set_open(true);
    shot("14-details");
    ui.global::<Details>().set_open(false);
}

fn element(ui: &AppWindow, type_name: &str) -> i_slint_backend_testing::ElementHandle {
    i_slint_backend_testing::ElementHandle::find_by_element_type_name(ui, type_name)
        .next()
        .unwrap_or_else(|| panic!("no {type_name}"))
}

fn press_release(ui: &AppWindow, position: slint::LogicalPosition) {
    use slint::platform::{PointerEventButton, WindowEvent};
    ui.window().dispatch_event(WindowEvent::PointerMoved { position });
    ui.window().dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
    ui.window().dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
}

pub(super) fn center(e: &i_slint_backend_testing::ElementHandle) -> slint::LogicalPosition {
    let (p, s) = (e.absolute_position(), e.size());
    slint::LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0)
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
    // Open by default (remembered), toggled by the Recipe button.
    assert!(ui.get_recipe_open());
    let toggle = i_slint_backend_testing::ElementHandle::find_by_accessible_label(&ui, "Recipe (0)")
        .find(|e| e.type_name().is_some_and(|t| t == "Button"))
        .expect("recipe toggle in narrow windows");
    press_release(&ui, center(&toggle));
    assert!(!ui.get_recipe_open());
    press_release(&ui, center(&toggle));
    assert!(ui.get_recipe_open());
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

/// Runs the preview the app would request and delivers it like the
/// event loop would (headless tests have none).
pub(super) fn preview_now(app: &App) {
    let job = app.ctx.job();
    let (tx, rx) = std::sync::mpsc::channel();
    let w = Worker::spawn(app.ctx.caches.clone(), move |p| {
        let _ = tx.send(p);
    });
    w.submit(job);
    let p = rx.recv_timeout(Duration::from_secs(10)).expect("preview");
    app.ctx.on_preview(p);
}

pub(super) fn key(ui: &AppWindow, text: &str) {
    use slint::platform::WindowEvent;
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: text.into() });
    ui.window().dispatch_event(WindowEvent::KeyReleased { text: text.into() });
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
    assert!(ui.global::<CurrentRecipe>().get_name().contains("Photo"), "{}", ui.global::<CurrentRecipe>().get_name());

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

#[test]
fn result_line_follows_the_trace() {
    use edict_engine::pipeline::{StepTrace, Trace, TraceState};
    let t = Trace {
        path: "/r/a.txt".into(),
        before: "a.txt".into(),
        steps: vec![
            StepTrace { index: 0, state: TraceState::Done("A.txt".into()) },
            StepTrace { index: 1, state: TraceState::Skipped },
            StepTrace { index: 2, state: TraceState::Failed("missing value: artist".into()) },
            StepTrace { index: 3, state: TraceState::NotReached },
        ],
        companion_of: None,
    };
    assert_eq!(result_line(Some(&t), 0), (1, "a.txt".into(), "A.txt".into(), String::new()));
    assert_eq!(result_line(Some(&t), 1), (2, "A.txt".into(), String::new(), String::new()));
    assert_eq!(result_line(Some(&t), 2).0, 4);
    assert_eq!(result_line(Some(&t), 3).0, 5);
    assert_eq!(result_line(Some(&t), -1).0, 0);
    assert_eq!(result_line(None, 0).0, 0);
    let c =
        Trace { path: "/x/a.xmp".into(), before: "a.xmp".into(), steps: vec![], companion_of: Some("/x/a.cr3".into()) };
    assert_eq!(result_line(Some(&c), 0), (6, "a.xmp".into(), "a.cr3".into(), String::new()));
    // A step that moves the file into folders: file name plus the folder.
    let f = Trace {
        path: "/r/sub/a.jpg".into(),
        before: "sub/a.jpg".into(),
        steps: vec![StepTrace { index: 0, state: TraceState::Done("2024/2024-07-15/a.jpg".into()) }],
        companion_of: None,
    };
    assert_eq!(result_line(Some(&f), 0), (1, "a.jpg".into(), "a.jpg".into(), "2024/2024-07-15".into()));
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

/// Speed baseline for a large batch. Run in release mode:
/// `cargo test --release -p edict-app speed_baseline -- --ignored --nocapture`
#[test]
#[ignore = "speed baseline; run by hand in release mode"]
fn speed_baseline() {
    use std::time::Instant;
    let n: usize = std::env::var("SPEED_FILES").ok().and_then(|v| v.parse().ok()).unwrap_or(100_000);
    let (dir, ui, app) = setup();
    let root = dir.path().join("in");
    for d in 0..100 {
        let sub = root.join(format!("folder {d:03}"));
        std::fs::create_dir_all(&sub).unwrap();
        for f in 0..n / 100 {
            std::fs::write(sub.join(format!("IMG_{f:05} some_name.JPG")), b"").unwrap();
        }
    }
    {
        let mut st = app.ctx.st.borrow_mut();
        st.replace_paths(std::slice::from_ref(&root));
        st.set_recursive(true);
        st.recipe = recipe::parse(
            "schema = 1\nname = \"t\"\n[[step]]\ntype = \"case\"\nmode = \"title\"\n[[step]]\ntype = \"number\"\n",
        )
        .unwrap()
        .recipe;
        st.touch(true);
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let w = Worker::spawn(Caches::new(), move |p| {
        let _ = tx.send(p);
    });
    let round = |label: &str| {
        let t = Instant::now();
        let job = app.ctx.job();
        let t_job = t.elapsed();
        let t = Instant::now();
        w.submit(job);
        let p = rx.recv_timeout(Duration::from_secs(120)).expect("preview");
        let t_worker = t.elapsed();
        let t = Instant::now();
        app.ctx.on_preview(p);
        let t_ui = t.elapsed();
        eprintln!("{label}: job {t_job:?}, worker {t_worker:?}, UI thread {t_ui:?}");
    };
    // Resident memory in MB (Linux only; 0 elsewhere).
    let rss = || {
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|s| {
                s.lines()
                    .find(|l| l.starts_with("VmRSS:"))
                    .and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok())
            })
            .map_or(0, |kb| kb / 1024)
    };
    let before = rss();
    round("cold (scan)");
    eprintln!("memory: {before} MB before, {} MB with {n} files loaded", rss());
    round("warm, Rename mode");
    let t = Instant::now();
    ui.global::<Files>().invoke_filter_changed(1);
    eprintln!("filter change: {:?}", t.elapsed());
    let t = Instant::now();
    app.ctx.set_mode(1);
    eprintln!("switch to Inspect: {:?}", t.elapsed());
    round("warm, Inspect mode");
    let t = Instant::now();
    app.ctx.refresh_recipe();
    eprintln!("refresh_recipe: {:?}", t.elapsed());
    eprintln!("rows: {}", ui.global::<Files>().get_rows().row_count());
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

/// The empty window offers goals; picking one loads an editable copy of the
/// starter. With files loaded and no steps yet, the fitting ones are offered.
#[test]
fn goals_load_editable_starters_and_follow_the_files() {
    use i_slint_backend_testing::ElementHandle;
    let (dir, ui, app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 860.0));
    ui.show().unwrap();
    let goals = ui.global::<Goals>();
    assert_eq!(goals.get_cards().row_count(), crate::goals::GALLERY.len());

    let card = ElementHandle::find_by_accessible_label(&ui, "Number files").next().expect("goal card");
    card.mock_single_click(slint::platform::PointerEventButton::Left);
    assert_eq!(ui.global::<CurrentRecipe>().get_steps().row_data(0).unwrap().kind, "number");
    assert!(ui.global::<CurrentRecipe>().get_dirty());

    // Pictures and no steps: the photo starters are offered.
    let root = dir.path().join("in");
    std::fs::create_dir_all(&root).unwrap();
    for n in ["a.jpg", "b.JPG", "c.png", "d.cr3", "notes.txt"] {
        std::fs::write(root.join(n), b"x").unwrap();
    }
    app.ctx.perform(Pending::New);
    {
        let mut st = app.ctx.st.borrow_mut();
        st.replace_paths(&[root]);
        st.touch(true);
    }
    preview_now(&app);
    let ids: Vec<String> = goals.get_fitting().iter().map(|g| g.id.to_string()).collect();
    assert_eq!(ids, ["photos-by-day", "date-prefix", "number"]);
    assert!(goals.get_fitting_title().contains("4 of 5"), "{}", goals.get_fitting_title());

    // Picking one fills the recipe; the offer goes away.
    goals.invoke_picked("date-prefix".into());
    assert_eq!(ui.global::<CurrentRecipe>().get_steps().row_data(0).unwrap().kind, "date");
    assert_eq!(goals.get_fitting().row_count(), 0);
}

/// Ctrl+Z takes back edits one by one: a recipe change, an exclusion, a
/// setting. Redo brings them back; typing in one field is one step.
#[test]
fn edits_can_be_undone_and_redone() {
    let (_dir, ui, app) = setup();
    let kinds = |ui: &AppWindow| {
        ui.global::<CurrentRecipe>().get_steps().iter().map(|s| s.kind.to_string()).collect::<Vec<_>>()
    };
    let pause = || std::thread::sleep(Duration::from_millis(750));
    ui.global::<Library>().invoke_add_step("case".into());
    pause();
    ui.global::<Library>().invoke_add_step("number".into());
    pause();
    // Three quick edits of one field are a single step.
    for v in ["2", "25", "250"] {
        ui.global::<Fields>().invoke_edited("start".into(), v.into());
    }
    pause();
    ui.global::<Fields>().invoke_chosen("run.policy".into(), 2);
    assert_eq!(kinds(&ui), ["case", "number"]);
    assert!(app.ctx.st.borrow().history.can_undo());

    ui.invoke_undo_edit();
    assert_eq!(app.ctx.st.borrow().checks.policy, 0, "the setting is back");
    ui.invoke_undo_edit();
    let start = |ui: &AppWindow| fields(ui).into_iter().find(|f| f.key == "start").map(|f| f.value.to_string());
    assert_eq!(start(&ui).as_deref(), Some("1"), "the typed number is gone in one step");
    ui.invoke_undo_edit();
    assert_eq!(kinds(&ui), ["case"]);
    ui.invoke_undo_edit();
    assert!(kinds(&ui).is_empty());

    ui.invoke_redo_edit();
    ui.invoke_redo_edit();
    ui.invoke_redo_edit();
    assert_eq!(kinds(&ui), ["case", "number"]);
    assert_eq!(start(&ui).as_deref(), Some("250"));
    ui.invoke_redo_edit();
    assert_eq!(app.ctx.st.borrow().checks.policy, 2);
}

/// Problems are grouped by cause in the panel; a fix clears its group at
/// once, and Undo brings the problem back.
#[test]
fn problems_offer_fixes_that_work_and_undo() {
    let (dir, ui, app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.show().unwrap();
    let root = dir.path().join("in");
    std::fs::create_dir_all(&root).unwrap();
    for n in ["a.txt", "b.txt", "c.txt"] {
        std::fs::write(root.join(n), b"x").unwrap();
    }
    {
        let mut st = app.ctx.st.borrow_mut();
        st.replace_paths(&[root]);
        st.touch(true);
    }
    // Every file gets the same new name.
    ui.global::<Library>().invoke_add_step("set".into());
    ui.global::<Fields>().invoke_edited("text".into(), "same".into());
    preview_now(&app);
    let problems = ui.global::<Problems>();
    let groups = || problems.get_groups().iter().collect::<Vec<_>>();
    assert_eq!(groups().len(), 1);
    assert_eq!((groups()[0].cause.as_str(), groups()[0].count), ("clash", 3));
    let fixes: Vec<String> = groups()[0].fixes.iter().map(|f| f.id.to_string()).collect();
    // The files share folder, size and date; their original names differ.
    assert_eq!(fixes, ["suffix", "tell_apart", "exclude"]);
    assert_eq!(groups()[0].fixes.row_data(1).unwrap().arg, "Original name without extension");
    assert!(!ui.get_can_rename());

    // The panel opens from the list. Leaving files out needs no trial; the
    // other fix is tried on a copy and solves all three without new problems.
    problems.set_open(true);
    problems.invoke_opened();
    let offer = |i: usize| groups()[0].fixes.row_data(i).unwrap();
    assert_eq!((offer(2).solved, offer(2).fresh), (3, 0));
    {
        let job = app.ctx.trial_job(&crate::fixes::Fix::Suffix, 1).expect("a trial job");
        let (tx, rx) = std::sync::mpsc::channel();
        let w = Worker::spawn(app.ctx.caches.clone(), move |p| {
            let _ = tx.send(p);
        });
        w.submit(job);
        let trial = rx.recv_timeout(Duration::from_secs(10)).expect("trial preview");
        let now = app.ctx.model.latest().unwrap();
        let files: Vec<PathBuf> = now.plan.rows.iter().map(|r| r.source.clone()).collect();
        assert_eq!(trials::tally(&files, &now, &trial), (3, 0));
    }
    let button =
        i_slint_backend_testing::ElementHandle::find_by_accessible_label(&ui, "Add (2), (3), … to the clashing names")
            .next()
            .expect("the fix is a button in the panel");
    button.mock_single_click(slint::platform::PointerEventButton::Left);
    assert_eq!(app.ctx.st.borrow().checks.policy, 2);
    preview_now(&app);
    assert!(groups().is_empty(), "the clash is solved");
    assert!(ui.get_can_rename());
    assert!(ui.get_toast_edit(), "the toast offers Undo for the fix");

    ui.invoke_undo_edit();
    assert_eq!(app.ctx.st.borrow().checks.policy, 0);
    preview_now(&app);
    assert_eq!(groups().len(), 1, "the problem is back");

    // "Show these files" narrows the list to the group; "Show all" undoes it.
    std::fs::write(dir.path().join("in/other.md"), b"x").unwrap();
    app.ctx.st.borrow_mut().touch(true);
    ui.global::<Conditions>().invoke_add("when".into());
    ui.global::<Conditions>().invoke_set_value("when".into(), 0, "txt".into());
    preview_now(&app);
    assert_eq!(ui.global::<Files>().get_rows().row_count(), 4);
    problems.invoke_show(0);
    assert_eq!(ui.global::<Files>().get_rows().row_count(), 3);
    assert_eq!(problems.get_showing(), "New name is already taken");
    problems.invoke_show_all();
    assert_eq!(ui.global::<Files>().get_rows().row_count(), 4);

    // A value that tells the files apart goes into every name.
    problems.invoke_fix(0, 1);
    preview_now(&app);
    assert!(groups().is_empty(), "the original names tell them apart");
    assert_eq!(ui.global::<Files>().get_rows().row_data(0).unwrap().target, "same a.txt");
    ui.invoke_undo_edit();
    preview_now(&app);

    // Leaving the files out is always possible.
    problems.invoke_fix(0, 2);
    preview_now(&app);
    assert!(groups().is_empty());
    assert_eq!(app.ctx.st.borrow().workspace().excluded.len(), 3);
}

/// A new name can be typed by hand: it wins over the recipe, is checked like
/// any name, survives recipe changes, and can be reset or undone.
#[test]
fn names_can_be_typed_by_hand() {
    let (dir, ui, app) = setup();
    let root = dir.path().join("in");
    std::fs::create_dir_all(&root).unwrap();
    for n in ["a.txt", "b.txt"] {
        std::fs::write(root.join(n), b"x").unwrap();
    }
    {
        let mut st = app.ctx.st.borrow_mut();
        st.replace_paths(&[root]);
        st.touch(true);
    }
    ui.global::<Library>().invoke_add_step("case".into());
    ui.global::<Fields>().invoke_chosen("mode".into(), 3); // UPPER
    preview_now(&app);
    let rows = |ui: &AppWindow| {
        ui.global::<Files>().get_rows().iter().map(|r| (r.target.to_string(), r.manual, r.status)).collect::<Vec<_>>()
    };
    assert_eq!(rows(&ui)[0].0, "A.txt");

    let names = ui.global::<Names>();
    names.invoke_typed(0, "  special one.txt ".into());
    preview_now(&app);
    assert_eq!(rows(&ui)[0], ("special one.txt".to_owned(), true, 1));
    assert_eq!(rows(&ui)[1], ("B.txt".to_owned(), false, 1), "other files follow the recipe");

    // It stays when the recipe changes, and is still checked.
    ui.global::<Fields>().invoke_chosen("mode".into(), 2);
    preview_now(&app);
    assert_eq!(rows(&ui)[0].0, "special one.txt");
    names.invoke_typed(0, "b.txt".into());
    preview_now(&app);
    assert_eq!(rows(&ui)[0].2, 2, "a hand-made name that clashes is a problem");

    ui.invoke_undo_edit();
    preview_now(&app);
    assert_eq!(rows(&ui)[0].0, "special one.txt");
    names.invoke_reset(0);
    preview_now(&app);
    // Back to the recipe (lower case now), which leaves this name as it is.
    assert_eq!(rows(&ui)[0], ("a.txt".to_owned(), false, 0));
    assert!(app.ctx.st.borrow().workspace().manual.is_empty());
}

/// A double-click follows the file into Inspect; F2 or the pencil on a row
/// opens a field in place, and Enter applies what was typed.
#[test]
fn double_click_inspects_and_f2_edits_a_name_in_place() {
    use i_slint_backend_testing::ElementHandle;
    let (dir, ui, app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.show().unwrap();
    let root = dir.path().join("in");
    std::fs::create_dir_all(&root).unwrap();
    for n in ["a.txt", "b.txt"] {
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

    // Double-click the second file: Inspect opens with it.
    let name = ElementHandle::find_by_accessible_label(&ui, "b.txt").next().expect("the row shows the file");
    press_release(&ui, center(&name));
    let name = ElementHandle::find_by_accessible_label(&ui, "b.txt").next().expect("row again");
    press_release(&ui, center(&name));
    assert_eq!(ui.get_mode(), 1);
    assert_eq!(app.ctx.st.borrow().wb.focus.as_ref().and_then(|p| p.file_name()).unwrap(), "b.txt");
    assert!(app.ctx.st.borrow().typed_names().is_empty());

    // Back in the list, F2 opens the field for the selected row.
    app.ctx.set_mode(0);
    let label = "New name, typed by hand";
    assert!(ElementHandle::find_by_accessible_label(&ui, label).next().is_none());
    ui.global::<Selection>().invoke_press(0, false, false);
    ui.global::<Names>().invoke_edit_selected();
    assert_eq!(ui.global::<Names>().get_editing(), 0);
    assert!(ElementHandle::find_by_accessible_label(&ui, label).next().is_some(), "the field opens in the row");
    // The name is selected, so typing replaces it.
    for ch in "new.txt".chars() {
        key(&ui, &ch.to_string());
    }
    key(&ui, &SharedString::from(slint::platform::Key::Return));
    assert_eq!(app.ctx.st.borrow().typed_names().values().next().map(String::as_str), Some("new.txt"));
    assert!(ElementHandle::find_by_accessible_label(&ui, label).next().is_none(), "Enter closes the field");

    // The pencil on a row does the same.
    let pencil = ElementHandle::find_by_accessible_label(&ui, "Type this name by hand (F2)")
        .nth(1)
        .expect("pencil on the second row");
    pencil.mock_single_click(slint::platform::PointerEventButton::Left);
    assert_eq!(ui.global::<Names>().get_editing(), 1);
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
    assert!(ElementHandle::find_by_accessible_label(&ui, &format!("📁 {folder}")).next().is_some());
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
    assert_eq!(page.get_problem_text(), "Kein Wert für „artist“.");
    assert_eq!(page.get_flow().row_data(0).unwrap().note, "Kein Wert für „artist“.");
    ui.invoke_language_changed(1);
    assert_eq!(page.get_problem_text(), "No value for “artist”.");
}

/// Patterns in the loaded names are offered as one-click remedies; taking
/// one adds its step, and the offer for it goes away.
#[test]
fn spotted_patterns_become_steps() {
    let (dir, ui, app) = setup();
    let root = dir.path().join("in");
    std::fs::create_dir_all(&root).unwrap();
    for n in ["Copy of plan.txt", "notes (1).txt", "list - Copy.txt", "budget (2).txt", "plain.txt"] {
        std::fs::write(root.join(n), b"x").unwrap();
    }
    app.ctx.add_paths(vec![root]);
    preview_now(&app);
    let goals = ui.global::<Goals>();
    let hints = || goals.get_hints().iter().map(|h| (h.id.to_string(), h.count)).collect::<Vec<_>>();
    assert_eq!(hints(), [("copy_marks".to_owned(), 4)]);
    goals.invoke_hint("copy_marks".into());
    assert_eq!(ui.global::<CurrentRecipe>().get_steps().row_data(0).unwrap().kind, "replace");
    preview_now(&app);
    let names: Vec<String> = ui.global::<Files>().get_rows().iter().map(|r| r.target.to_string()).collect();
    assert!(names.contains(&"plan.txt".to_owned()) && names.contains(&"budget.txt".to_owned()), "{names:?}");
    assert!(hints().is_empty(), "the recipe deals with it now");
    ui.invoke_undo_edit();
    preview_now(&app);
    assert_eq!(hints().len(), 1);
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

    // Goals and mode switches run too.
    palette.invoke_run("act:mode_inspect".into());
    assert_eq!(ui.get_mode(), 1);
    palette.invoke_run("act:mode_rename".into());
    ui.global::<CurrentRecipe>().invoke_new();
    ui.invoke_confirm_done(true);
    palette.invoke_run("goal:series".into());
    assert!(ui.global::<CurrentRecipe>().get_steps().row_count() >= 2);
}

/// Rename by example: typing the wanted name for one file gives checked
/// proposals; using one makes it the recipe, and the other files follow.
#[test]
fn rename_by_example_builds_a_recipe_that_gives_the_typed_name() {
    let (dir, ui, app) = setup();
    let root = dir.path().join("Lisbon");
    std::fs::create_dir_all(&root).unwrap();
    for n in ["IMG_0041.jpg", "IMG_0042.jpg", "IMG_0043.jpg"] {
        std::fs::write(root.join(n), b"x").unwrap();
    }
    {
        let mut st = app.ctx.st.borrow_mut();
        st.replace_paths(&[root]);
        st.touch(true);
    }
    preview_now(&app);
    ui.global::<Selection>().invoke_press(1, false, false);
    let panel = ui.global::<Example>();
    panel.invoke_changed("".into());
    assert_eq!(panel.get_original(), "IMG_0042.jpg");
    assert!(!panel.get_tried());

    // Folder name, a number that makes this second file "02", the old name.
    panel.invoke_changed("Lisbon 02 - IMG_0042.jpg".into());
    let shapes: Vec<String> = panel.get_proposals().iter().map(|p| p.shape.to_string()).collect();
    // (The same as one template gives the same names: not shown again.)
    assert_eq!(shapes, ["steps", "fixed"]);
    let first = panel.get_proposals().row_data(0).unwrap();
    let samples: Vec<String> = first.samples.iter().map(|s| format!("{} → {}", s.original, s.target)).collect();
    assert_eq!(samples, ["IMG_0041.jpg → Lisbon 01 - IMG_0041.jpg", "IMG_0043.jpg → Lisbon 03 - IMG_0043.jpg"]);
    // Keeping the number as typed gives every file "02": shown as it is.
    let fixed = panel.get_proposals().row_data(1).unwrap();
    assert_eq!(fixed.samples.row_data(0).unwrap().target, "Lisbon 02 - IMG_0041.jpg");

    panel.invoke_use(0);
    assert!(!panel.get_open());
    let kinds: Vec<String> = ui.global::<CurrentRecipe>().get_steps().iter().map(|s| s.kind.to_string()).collect();
    assert_eq!(kinds, ["number", "info"]);
    preview_now(&app);
    let names: Vec<String> = ui.global::<Files>().get_rows().iter().map(|r| r.target.to_string()).collect();
    assert_eq!(names, ["Lisbon 01 - IMG_0041.jpg", "Lisbon 02 - IMG_0042.jpg", "Lisbon 03 - IMG_0043.jpg"]);
    // One undo brings the old (empty) recipe back.
    ui.invoke_undo_edit();
    assert_eq!(ui.global::<CurrentRecipe>().get_steps().row_count(), 0);

    // A name nothing of the file explains still works, as fixed text; an
    // impossible one (a path) gives no proposal and says so.
    panel.invoke_changed("holiday.jpg".into());
    assert_eq!(panel.get_proposals().row_count(), 1);
    panel.invoke_changed("a/b.jpg".into());
    assert!(panel.get_tried() && panel.get_proposals().row_count() == 0);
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
    groups.invoke_action(0, "group".into());
    assert_eq!(ui.get_prompt_title(), "Name of the group");
    ui.set_prompt_value("Tidy".into());
    ui.invoke_prompt_done(true);
    assert_eq!(cards(&ui)[1].above, "Tidy");
    groups.invoke_action(1, "join".into());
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
    groups.invoke_action(0, "fold".into());
    assert!(cards(&ui)[..2].iter().all(|c| c.hidden) && !cards(&ui)[2].hidden);
    assert_eq!(cards(&ui)[0].group_summary, "Clean up · Change case");
    groups.invoke_action(1, "fold".into());
    assert!(!cards(&ui)[0].hidden);

    // The group moves as one, is renamed, duplicated, and taken apart.
    groups.invoke_action(0, "down".into());
    assert_eq!(names(&ui), ["number:", "clean:Tidy", "case:Tidy", "date:"]);
    groups.invoke_action(2, "rename".into());
    assert_eq!(ui.get_prompt_value(), "Tidy");
    ui.set_prompt_value("Clean names".into());
    ui.invoke_prompt_done(true);
    assert_eq!(names(&ui)[1..3], ["clean:Clean names", "case:Clean names"]);
    groups.invoke_action(1, "duplicate".into());
    assert_eq!(names(&ui).len(), 6);
    assert_eq!(names(&ui)[3], "clean:Clean names (copy)");
    ui.invoke_undo_edit();
    assert_eq!(names(&ui).len(), 4);
    // A step that leaves goes behind the group; a step dragged in joins.
    groups.invoke_action(1, "leave".into());
    assert_eq!(names(&ui), ["number:", "case:Clean names", "clean:", "date:"]);
    ui.invoke_undo_edit();
    ui.global::<CurrentRecipe>().invoke_move_step_to(3, 2);
    assert_eq!(names(&ui), ["number:", "clean:Clean names", "date:Clean names", "case:Clean names"]);
    groups.invoke_action(2, "ungroup".into());
    assert!(names(&ui).iter().all(|n| n.ends_with(':')));
}

/// The small buttons on a row stay visible while the pointer is on any of
/// them (moving onto one used to hide the others, and the last hid itself).
#[test]
fn row_buttons_stay_while_the_pointer_is_on_one() {
    use i_slint_backend_testing::ElementHandle;
    use slint::platform::WindowEvent;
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
    preview_now(&app);
    let button =
        |label: &str| ElementHandle::find_by_accessible_label(&ui, label).next().unwrap_or_else(|| panic!("{label}"));
    let labels = ["Type this name by hand (F2)", "File details"];
    let hover = |position: slint::LogicalPosition| {
        ui.window().dispatch_event(WindowEvent::PointerMoved { position });
        // Hover changes and the fade settle on the next turns of the event loop.
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(200));
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(200));
    };
    let shown = |label: &str| button(label).computed_opacity();
    // Away from the row: hidden. On the row: shown.
    hover(slint::LogicalPosition::new(300.0, 600.0));
    assert!(labels.iter().all(|l| shown(l) < 0.05));
    hover(center(&ElementHandle::find_by_accessible_label(&ui, "a.txt").next().unwrap()));
    assert!(labels.iter().all(|l| shown(l) > 0.95));
    // On each button in turn, and on the last one in the row: all stay.
    for on in labels {
        hover(center(&button(on)));
        for l in labels {
            assert!(shown(l) > 0.95, "pointer on {on:?}: {l:?} is hidden");
        }
    }
    // Resting on a button shows what it does; leaving the row hides the hint.
    hover(center(&button("File details")));
    assert_eq!(ui.global::<crate::Tip>().get_text(), "File details");
    hover(center(&button("Type this name by hand (F2)")));
    assert_eq!(ui.global::<crate::Tip>().get_text(), "Type this name by hand (F2)");
    let last = ElementHandle::find_by_element_type_name(&ui, "Image")
        .filter(|e| e.size().width == 15.0)
        .max_by(|a, b| a.absolute_position().x.total_cmp(&b.absolute_position().x))
        .expect("the exclude button");
    hover(center(&last));
    assert!(last.computed_opacity() > 0.95, "the last button hides under the pointer");
    assert_eq!(ui.global::<crate::Tip>().get_text(), "Leave this file out");
    assert!(labels.iter().all(|l| shown(l) > 0.95));
    hover(slint::LogicalPosition::new(300.0, 600.0));
    assert_eq!(ui.global::<crate::Tip>().get_text(), "");
}

/// Several selected rows get a bar with actions on all of them, and a step
/// can be limited to "files like these" with one click.
#[test]
fn selected_files_can_be_left_out_and_steps_limited_to_them() {
    use i_slint_backend_testing::ElementHandle;
    let (dir, ui, app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.show().unwrap();
    let root = dir.path().join("in");
    std::fs::create_dir_all(&root).unwrap();
    for n in ["a.cr3", "b.cr3", "c.jpg", "d.jpg", "e.jpg"] {
        std::fs::write(root.join(n), b"x").unwrap();
    }
    {
        let mut st = app.ctx.st.borrow_mut();
        st.replace_paths(&[root]);
        st.touch(true);
    }
    ui.global::<Library>().invoke_add_step("case".into());
    ui.global::<Fields>().invoke_chosen("mode".into(), 1);
    preview_now(&app);
    let selection = ui.global::<Selection>();
    let status = |ui: &AppWindow| ui.global::<Files>().get_rows().iter().map(|r| r.status).collect::<Vec<_>>();
    let bar = |ui: &AppWindow| ElementHandle::find_by_accessible_label(ui, "Only these").next().is_some();

    // One row (a real click, so the list has the keyboard): no bar. Two
    // rows: the bar, with the count.
    press_release(&ui, center(&ElementHandle::find_by_accessible_label(&ui, "a.cr3").next().expect("first row")));
    assert!(!bar(&ui));
    ui.global::<Selection>().invoke_press(1, true, false);
    assert_eq!(selection.get_count(), 2);
    assert!(bar(&ui));

    // Leave out, put back (also with X), only these; each can be undone.
    selection.invoke_act("exclude".into());
    preview_now(&app);
    assert_eq!(status(&ui), [3, 3, 1, 1, 1]);
    assert!(selection.get_all_out());
    key(&ui, "x");
    preview_now(&app);
    assert_eq!(status(&ui), [1, 1, 1, 1, 1]);
    selection.invoke_act("only".into());
    preview_now(&app);
    assert_eq!(status(&ui), [1, 1, 3, 3, 3]);
    ui.invoke_undo_edit();
    preview_now(&app);
    assert_eq!(status(&ui), [1, 1, 1, 1, 1]);

    // What sets the two apart is offered as a condition for the step.
    let conditions = ui.global::<Conditions>();
    assert_eq!(
        conditions.get_likes().iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        ["Original extension is “cr3”"]
    );
    ui.global::<StepForm>().set_more_open(true);
    assert!(
        ElementHandle::find_by_accessible_label(&ui, "Original extension is “cr3”").next().is_some(),
        "the step's condition editor offers it"
    );
    conditions.invoke_use_like("when".into(), 0);
    preview_now(&app);
    assert_eq!(app.ctx.st.borrow().recipe.steps[0].when(), Some("orig.ext == 'cr3'"));
    let targets = ui.global::<Files>().get_rows().iter().map(|r| r.target.to_string()).collect::<Vec<_>>();
    assert_eq!(targets, ["A.cr3", "B.cr3", "c.jpg", "d.jpg", "e.jpg"]);

    // A selection nothing simple describes says so.
    ui.global::<Selection>().invoke_press(1, false, false);
    ui.global::<Selection>().invoke_press(2, false, true);
    assert_eq!(conditions.get_selected(), 2);
    assert_eq!(conditions.get_likes().row_count(), 0);

    // Inspect opens the first and pins the other; Esc-like clear empties it.
    selection.invoke_act("inspect".into());
    assert_eq!(ui.get_mode(), 1);
    assert_eq!(app.ctx.st.borrow().wb.focus.as_ref().and_then(|p| p.file_name()).unwrap(), "b.cr3");
    assert_eq!(app.ctx.st.borrow().wb.pins.len(), 1);
    app.ctx.set_mode(0);
    selection.invoke_act("clear".into());
    assert_eq!(selection.get_count(), 0);
    assert!(!bar(&ui));

    // Take off the list.
    ui.global::<Selection>().invoke_press(3, false, false);
    ui.global::<Selection>().invoke_press(4, true, false);
    selection.invoke_act("drop".into());
    preview_now(&app);
    assert_eq!(ui.global::<Files>().get_rows().row_count(), 3);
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

/// A file can be opened with its application or shown in its folder, from
/// the list and from File details; a file that is gone says so.
#[test]
fn a_file_can_be_opened_or_shown_in_its_folder() {
    let (dir, ui, app) = setup();
    let root = dir.path().join("in");
    std::fs::create_dir_all(&root).unwrap();
    for n in ["a.txt", "b.txt"] {
        std::fs::write(root.join(n), b"x").unwrap();
    }
    {
        let mut st = app.ctx.st.borrow_mut();
        st.replace_paths(std::slice::from_ref(&root));
        st.touch(true);
    }
    preview_now(&app);
    let opened = || crate::opener::OPENED.with(|o| o.borrow().clone());
    crate::opener::OPENED.with(|o| o.borrow_mut().clear());
    let selection = ui.global::<Selection>();
    let toast_before = ui.get_toast();
    // Nothing selected: Enter has no file to open.
    selection.invoke_open(-1, false);
    assert!(opened().is_empty());
    ui.global::<Selection>().invoke_press(1, false, false);
    selection.invoke_open(-1, false);
    selection.invoke_open(0, true);
    ui.global::<Details>().invoke_launch(true);
    assert_eq!(opened(), [(root.join("b.txt"), false), (root.join("a.txt"), true), (root.join("b.txt"), true)]);
    assert_eq!(ui.get_toast(), toast_before, "no complaint");
    // Nothing in the list changed.
    assert_eq!(ui.global::<Files>().get_rows().row_count(), 2);

    std::fs::remove_file(root.join("a.txt")).unwrap();
    selection.invoke_open(0, false);
    assert_eq!(opened().len(), 3);
    assert!(ui.get_toast().contains("a.txt"), "{}", ui.get_toast());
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

/// Rename by example reads the numbers of the old name: one typed name
/// gives the likeliest recipe first, and a second example settles what
/// one example leaves open.
#[test]
fn rename_by_example_reuses_numbers_and_learns_from_a_second_example() {
    let (dir, ui, app) = setup();
    let root = dir.path().join("in");
    std::fs::create_dir_all(&root).unwrap();
    for n in ["oldname-01.jpg", "oldname-02.jpg", "oldname-05.jpg"] {
        std::fs::write(root.join(n), b"x").unwrap();
    }
    {
        let mut st = app.ctx.st.borrow_mut();
        st.replace_paths(&[root]);
        st.touch(true);
    }
    preview_now(&app);
    ui.global::<Selection>().invoke_press(0, false, false);
    let panel = ui.global::<Example>();
    panel.invoke_changed("".into());
    assert_eq!(panel.get_second_original(), "oldname-02.jpg");
    let samples = |i: usize| {
        panel
            .get_proposals()
            .row_data(i)
            .unwrap()
            .samples
            .iter()
            .map(|s| format!("{} → {}", s.original, s.target))
            .collect::<Vec<_>>()
    };

    panel.invoke_changed("oldname-0001_S01E01.jpg".into());
    // First: the name's own number, written with four digits and again as
    // the episode; the season stays.
    assert_eq!(samples(0), ["oldname-02.jpg → oldname-0002_S01E02.jpg", "oldname-05.jpg → oldname-0005_S01E05.jpg"]);
    let lines: Vec<String> = panel.get_proposals().row_data(0).unwrap().lines.iter().map(|s| s.to_string()).collect();
    assert_eq!(
        lines[..3],
        ["0001: the number in the current name", "01: the same for every file", "01: the number in the current name"]
    );
    // Other readings follow, each with different names for the other files.
    let n = panel.get_proposals().row_count();
    assert!((3..=6).contains(&n), "{n}");
    let all: Vec<Vec<String>> = (0..n).map(samples).collect();
    // The episode counting instead (the third file is 05, but third in the list).
    assert_eq!(all[1][1], "oldname-05.jpg → oldname-0005_S01E03.jpg", "{all:#?}");
    let mut distinct = all.clone();
    distinct.dedup();
    assert_eq!(distinct.len(), n, "every proposal differs: {all:#?}");
    // The second file shows what the first proposal gives it.
    assert_eq!(panel.get_second_wanted(), "oldname-0002_S01E02.jpg");

    // Corrected: the season counts, the episode stays. Only that is left.
    panel.set_second_wanted("oldname-0002_S02E01.jpg".into());
    panel.set_second_edited(true);
    panel.invoke_second_changed();
    let n = panel.get_proposals().row_count();
    assert!(n >= 1);
    assert!((0..n).all(|i| samples(i)[0] == "oldname-02.jpg → oldname-0002_S02E01.jpg"));
    // Nothing explains a second name: said so; forgetting it brings the first answer back.
    panel.set_second_wanted("zzz.jpg".into());
    panel.invoke_second_changed();
    assert!(panel.get_tried() && panel.get_proposals().row_count() == 0);
    panel.set_second_edited(false);
    panel.invoke_second_changed();
    assert_eq!(panel.get_second_wanted(), "oldname-0002_S01E02.jpg");

    panel.invoke_use(0);
    preview_now(&app);
    let names: Vec<String> = ui.global::<Files>().get_rows().iter().map(|r| r.target.to_string()).collect();
    assert_eq!(names, ["oldname-0001_S01E01.jpg", "oldname-0002_S01E02.jpg", "oldname-0005_S01E05.jpg"]);
    let kinds: Vec<String> = ui.global::<CurrentRecipe>().get_steps().iter().map(|s| s.kind.to_string()).collect();
    assert_eq!(kinds, ["extract", "template"]);
}

/// Names that are ids (hashes): their digits are never taken for "the
/// number in the name", numbers typed after the name count, and what
/// gives every file a name is offered first.
#[test]
fn rename_by_example_leaves_ids_alone_and_counts() {
    let (dir, ui, app) = setup();
    let root = dir.path().join("in");
    std::fs::create_dir_all(&root).unwrap();
    let files = [
        "0a31cf50-6f01-421f-89ae-f491427766f3-0.jpg",
        "0acd8dd9-8a10-4b84-8423-a566b4661858.png",
        "0b57fa8f-4bda-4129-8922-8c58df233fda.jpeg",
    ];
    for n in files {
        std::fs::write(root.join(n), b"x").unwrap();
    }
    {
        let mut st = app.ctx.st.borrow_mut();
        st.replace_paths(&[root]);
        st.touch(true);
    }
    preview_now(&app);
    ui.global::<Selection>().invoke_press(0, false, false);
    let panel = ui.global::<Example>();
    panel.invoke_changed("".into());
    panel.invoke_changed("0a31cf50-6f01-421f-89ae-f491427766f3-0001_E01S01.jpg".into());
    let first = panel.get_proposals().row_data(0).expect("a proposal");
    let lines: Vec<String> = first.lines.iter().map(|s| s.to_string()).collect();
    // All three numbers count; no step list, no warning.
    assert_eq!(
        lines,
        ["001: counts up, starting at 1", "01: counts up, starting at 1", "01: counts up, starting at 1"]
    );
    assert!(!first.unfit);
    let targets: Vec<String> = first.samples.iter().map(|s| s.target.to_string()).collect();
    assert_eq!(
        targets,
        ["0acd8dd9-8a10-4b84-8423-a566b4661858002_E02S02.png", "0b57fa8f-4bda-4129-8922-8c58df233fda003_E03S03.jpeg"]
    );
    // The new part is what is marked in a sample.
    let marked: Vec<String> =
        first.samples.row_data(0).unwrap().parts.iter().filter(|p| p.kind == 3).map(|p| p.text.to_string()).collect();
    assert_eq!(marked, ["002_E02S02"]);
    // No proposal reads digits of the id as a number of the name.
    for p in panel.get_proposals().iter() {
        assert!(
            p.lines.iter().all(|l| !l.contains("the number in the current name")),
            "{:?}",
            p.lines.iter().collect::<Vec<_>>()
        );
    }
    // Readings that only fit names ending in a number come last, and say so.
    let n = panel.get_proposals().row_count();
    let unfit: Vec<bool> = panel.get_proposals().iter().map(|p| p.unfit).collect();
    assert!(unfit.windows(2).all(|w| !w[0] || w[1]), "fitting first: {unfit:?} of {n}");
}

/// The second example can say what the first leaves open: the number at
/// the end of a name is dropped where there is one, and a counter follows
/// a separator in every name.
#[test]
fn rename_by_example_drops_an_end_number_with_a_second_example() {
    let (dir, ui, app) = setup();
    let root = dir.path().join("in");
    std::fs::create_dir_all(&root).unwrap();
    for n in [
        "0a31cf50-6f01-421f-89ae-f491427766f3-0.jpg",
        "0acd8dd9-8a10-4b84-8423-a566b4661858.png",
        "0b57fa8f-4bda-4129-8922-8c58df233fda.jpeg",
        "1f255e84-1baa-4f8a-b417-99e89907ce96-0.jpg",
    ] {
        std::fs::write(root.join(n), b"x").unwrap();
    }
    {
        let mut st = app.ctx.st.borrow_mut();
        st.replace_paths(&[root]);
        st.touch(true);
    }
    preview_now(&app);
    ui.global::<Selection>().invoke_press(0, false, false);
    let panel = ui.global::<Example>();
    panel.invoke_changed("".into());
    panel.invoke_changed("0a31cf50-6f01-421f-89ae-f491427766f3-0001_S01E01.jpg".into());
    assert!(panel.get_proposals().row_count() > 0);
    // Already without a second example, that reading is among the proposals.
    let wanted_second = "0acd8dd9-8a10-4b84-8423-a566b4661858-0002_S01E02.png";
    let offered =
        panel.get_proposals().iter().any(|p| p.samples.row_data(0).is_some_and(|s| s.target == wanted_second));
    assert!(offered, "offered without help");

    panel.set_second_wanted(wanted_second.into());
    panel.set_second_edited(true);
    panel.invoke_second_changed();
    let first = panel.get_proposals().row_data(0).expect("a recipe gives both names");
    assert!(!first.unfit);
    let targets: Vec<String> = first.samples.iter().map(|s| s.target.to_string()).collect();
    assert_eq!(
        targets,
        [
            wanted_second,
            "0b57fa8f-4bda-4129-8922-8c58df233fda-0003_S01E03.jpeg",
            "1f255e84-1baa-4f8a-b417-99e89907ce96-0004_S01E04.jpg"
        ]
    );
    panel.invoke_use(0);
    preview_now(&app);
    assert_eq!(ui.global::<Files>().get_count_problems(), 0);
    assert_eq!(
        ui.global::<Files>().get_rows().row_data(3).unwrap().target,
        "1f255e84-1baa-4f8a-b417-99e89907ce96-0004_S01E04.jpg"
    );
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
    // Text the setting can't take gives way to the stored value.
    type_over(2, "letters, non_ascii", "letters,dig");
    leave();
    assert!(shows("letters"));
}

/// A folder with files, listed and previewed.
pub(super) fn listed(dir: &Path, app: &App, names: &[&str]) -> PathBuf {
    let files = dir.join("files");
    std::fs::create_dir_all(&files).unwrap();
    for n in names {
        std::fs::write(files.join(n), "x").unwrap();
    }
    app.ctx.add_paths(vec![files.clone()]);
    preview_now(app);
    files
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

/// The example can be any file of a long list, and its numbers count from
/// its place there. A dot in the typed name is part of the name, and the
/// extension may be left out.
#[test]
fn rename_by_example_works_far_down_the_list() {
    let (dir, ui, app) = setup();
    let root = dir.path().join("in");
    std::fs::create_dir_all(&root).unwrap();
    for i in 0..3010 {
        std::fs::write(root.join(format!("f{i:04}.mp3")), b"").unwrap();
    }
    app.ctx.add_paths(vec![root]);
    preview_now(&app);
    ui.global::<Selection>().invoke_press(3002, false, false);
    let panel = ui.global::<Example>();
    panel.invoke_changed("".into());
    assert_eq!(panel.get_original(), "f3002.mp3");
    // Only the last question is answered.
    panel.invoke_changed("Other".into());
    let old = app.ctx.example_question().unwrap();
    assert!(by_example::answer(&old, &AtomicBool::new(true)).is_none());
    panel.invoke_changed("Album v1.5 - 3003".into());
    assert_eq!(panel.get_second_wanted(), "Album v1.5 - 3004.mp3");
    panel.invoke_use(0);
    preview_now(&app);
    let target = |i: usize| ui.global::<Files>().get_rows().row_data(i).unwrap().target;
    assert_eq!(
        [target(0), target(3002), target(3009)],
        ["Album v1.5 - 0001.mp3", "Album v1.5 - 3003.mp3", "Album v1.5 - 3010.mp3"]
    );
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
