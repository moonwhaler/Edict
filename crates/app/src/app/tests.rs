use slint::Model;

use super::*;

fn setup() -> (tempfile::TempDir, AppWindow, App) {
    i_slint_backend_testing::init_no_event_loop();
    let dir = tempfile::tempdir().unwrap();
    let dirs = Dirs { config: dir.path().join("config"), data: dir.path().join("data") };
    let ui = AppWindow::new().unwrap();
    let app = install(&ui, Vec::new(), Some(dirs)).unwrap();
    (dir, ui, app)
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
    use std::rc::Rc;

    use i_slint_backend_testing::ElementHandle;
    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType, Rgb565Pixel};
    use slint::platform::{Platform, PointerEventButton, WindowAdapter, WindowEvent};

    struct P(Rc<MinimalSoftwareWindow>);
    impl Platform for P {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
            Ok(self.0.clone())
        }
    }
    let Some(out) = std::env::var_os("EDICT_SHOTS").map(PathBuf::from) else { return };
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(P(window.clone()))).unwrap();
    let (w, h) = (1280u32, 860u32);
    window.set_size(slint::PhysicalSize::new(w, h));
    let dir = tempfile::tempdir().unwrap();
    let dirs = Dirs { config: dir.path().join("config"), data: dir.path().join("data") };
    let ui = AppWindow::new().unwrap();
    let _app = install(&ui, Vec::new(), Some(dirs)).unwrap();
    ui.show().unwrap();
    let shot = |name: &str| {
        // Let animations (button colours, slides) finish first.
        std::thread::sleep(Duration::from_millis(250));
        slint::platform::update_timers_and_animations();
        let mut buf = vec![Rgb565Pixel(0); (w * h) as usize];
        window.request_redraw();
        window.draw_if_needed(|r| {
            r.render(&mut buf, w as usize);
        });
        let mut ppm = format!("P6 {w} {h} 255\n").into_bytes();
        for p in &buf {
            let v = p.0;
            ppm.extend([((v >> 11) << 3) as u8, (((v >> 5) & 0x3f) << 2) as u8, ((v & 0x1f) << 3) as u8]);
        }
        std::fs::write(out.join(format!("{name}.ppm")), ppm).unwrap();
    };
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
    ui.invoke_add_step("date".into());
    ui.invoke_add_step("number".into());
    for (sw, sh) in [(1600u32, 1000u32), (1024, 700), (700, 520)] {
        window.set_size(slint::PhysicalSize::new(sw, sh));
        let mut buf = vec![Rgb565Pixel(0); (sw * sh) as usize];
        window.request_redraw();
        window.draw_if_needed(|r| {
            r.render(&mut buf, sw as usize);
        });
        let mut ppm = format!("P6 {sw} {sh} 255\n").into_bytes();
        for p in &buf {
            let v = p.0;
            ppm.extend([((v >> 11) << 3) as u8, (((v >> 5) & 0x3f) << 2) as u8, ((v & 0x1f) << 3) as u8]);
        }
        std::fs::write(out.join(format!("0-size-{sw}x{sh}.ppm")), ppm).unwrap();
    }
    window.set_size(slint::PhysicalSize::new(w, h));
    ui.set_result_state(1);
    ui.set_result_before("2024-07-15 IMG_0042.jpg".into());
    ui.set_result_after("001 2024-07-15 IMG_0042.jpg".into());
    shot("1-number-step");
    // Off-screen elements aren't found: close the editor so the button shows.
    ui.invoke_select_step(-1);
    click("Add step");
    shot("2-library");
    ui.invoke_library_search("date".into());
    shot("2b-library-search");
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: slint::platform::Key::Escape.into() });
    // A long dropdown with its search box, filtered.
    ui.invoke_add_step("info".into());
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
    ui.invoke_add_step("template".into());
    let sample = dir.path().join("IMG_0042.jpg");
    std::fs::write(&sample, "x").unwrap();
    let meta = edict_meta::MetaCache::new(Arc::new(edict_engine::fs::RealFs));
    ui.set_tokens(ModelRc::new(VecModel::from(token_chips(&sample, &meta))));
    ui.set_result_state(1);
    ui.set_result_before("IMG_0042.jpg".into());
    ui.set_result_after("IMG_0042 2024-07-15.jpg".into());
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
    ui.invoke_wb_search("beach".into());
    ui.invoke_wb_pick(0);
    ui.invoke_wb_pin();
    ui.invoke_wb_search("0043".into());
    ui.invoke_wb_pick(0);
    ui.invoke_wb_pin();
    ui.invoke_wb_search("0042".into());
    ui.invoke_wb_pick(0);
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
    ui.invoke_wb_stop(2);
    preview_now(&_app);
    shot("6-workbench-stop");
    window.set_size(slint::PhysicalSize::new(760, 560));
    let mut buf = vec![Rgb565Pixel(0); 760 * 560];
    window.request_redraw();
    window.draw_if_needed(|r| {
        r.render(&mut buf, 760);
    });
    let mut ppm = b"P6 760 560 255\n".to_vec();
    for p in &buf {
        let v = p.0;
        ppm.extend([((v >> 11) << 3) as u8, (((v >> 5) & 0x3f) << 2) as u8, ((v & 0x1f) << 3) as u8]);
    }
    std::fs::write(out.join("7-workbench-narrow.ppm"), ppm).unwrap();

    // Long names and a step that creates folders.
    window.set_size(slint::PhysicalSize::new(w, h));
    ui.invoke_wb_clear_stop();
    let long = "Summer holiday in Portugal with the whole family - beach day at Praia da Marinha (original export, full resolution).jpg";
    std::fs::write(files.join(long), "x").unwrap();
    {
        let mut st = _app.ctx.st.borrow_mut();
        st.rescan = true;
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
    ui.invoke_wb_search("Portugal".into());
    ui.invoke_wb_pick(0);
    ui.invoke_wb_pin();
    preview_now(&_app);
    shot("8-workbench-long");
    ui.invoke_mode_changed(0);
    ui.invoke_select_step(1);
    shot("9-simple-long");
    for d in 0..3 {
        ui.invoke_density_changed(d);
        shot(&format!("10-density-{d}"));
    }
    // The recipe's settings, opened from the summary line.
    ui.invoke_density_changed(1);
    ui.invoke_select_step(-1);
    ui.invoke_toggle_options();
    shot("11-options");
    ui.invoke_toggle_options();
    // Problems and their fixes: every file gets the same name, one has no artist.
    ui.invoke_new_recipe();
    ui.invoke_confirm_done(true);
    ui.invoke_add_step("set".into());
    ui.invoke_field_edited("text".into(), "holiday: best".into());
    ui.invoke_add_step("info".into());
    preview_now(&_app);
    ui.global::<Problems>().set_open(true);
    shot("12-problems");
    ui.global::<Problems>().set_open(false);
    // Taking a name apart.
    ui.invoke_new_recipe();
    ui.invoke_confirm_done(true);
    ui.invoke_add_step("extract".into());
    ui.invoke_add_step("set".into());
    ui.invoke_field_edited("text".into(), "Show - S{part.season:02}E{part.episode:03}".into());
    ui.invoke_select_step(0);
    preview_now(&_app);
    shot("13-extract");
    // The condition builder: a step's "only for files where…".
    ui.global::<crate::Conditions>().invoke_add("when".into());
    ui.global::<crate::Conditions>().invoke_set_op("when".into(), 0, "one_of".into());
    ui.global::<crate::Conditions>().invoke_set_value("when".into(), 0, "jpg, png".into());
    ui.global::<crate::Conditions>().invoke_add("when".into());
    ui.global::<StepForm>().set_more_open(true);
    preview_now(&_app);
    shot("15-condition");
    ui.invoke_language_changed(2);
    shot("16-german");
    ui.global::<Problems>().set_open(true);
    shot("17-german-problems");
    ui.global::<Problems>().set_open(false);
    ui.invoke_language_changed(1);
    ui.global::<StepForm>().set_more_open(false);
    ui.invoke_row_pressed(0, false, false);
    ui.global::<crate::Details>().set_open(true);
    shot("14-details");
    ui.global::<crate::Details>().set_open(false);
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

fn center(e: &i_slint_backend_testing::ElementHandle) -> slint::LogicalPosition {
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
    let saved = || persist::load_settings(&Dirs { config: dir.path().join("config"), data: dir.path().join("data") });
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
fn preview_now(app: &App) {
    let job = app.ctx.job();
    let (tx, rx) = std::sync::mpsc::channel();
    let w = Worker::spawn(move |p| {
        let _ = tx.send(p);
    });
    w.submit(job);
    let p = rx.recv_timeout(Duration::from_secs(10)).expect("preview");
    PREVIEW_SINK.with(|s| (s.borrow().as_ref().expect("sink"))(p));
}

fn key(ui: &AppWindow, text: &str) {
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
    ui.invoke_add_step("case".into());
    ui.invoke_field_chosen("mode".into(), 3); // UPPER
    ui.invoke_add_step("number".into());
    app.ctx.st.borrow_mut().wb = crate::workbench::Workbench::with_seed(7);

    ui.invoke_mode_changed(1);
    assert_eq!(ui.get_mode(), 1);
    let saved = persist::load_settings(&Dirs { config: dir.path().join("config"), data: dir.path().join("data") });
    assert_eq!(saved.layout.mode, 1, "the mode is remembered");
    preview_now(&app);
    assert!(ui.get_wb_has_example());
    assert_eq!(ui.get_wb_original(), "a_1.txt");
    let flow = ui.get_wb_flow();
    assert_eq!(flow.row_count(), 2);
    let row1 = flow.row_data(1).unwrap();
    assert_eq!(row1.state, 1, "applied");
    let name: String = row1.name.iter().map(|p| p.text.to_string()).collect();
    assert_eq!(name, "+ 1␣", "only what the step changed");
    assert!(row1.name.iter().any(|p| p.kind == crate::workbench::INSERTED));

    // Random: another file.
    ui.invoke_wb_random();
    assert_ne!(ui.get_wb_original(), "a_1.txt");
    ui.invoke_wb_back();
    assert_eq!(ui.get_wb_original(), "a_1.txt");

    // Search and pick.
    ui.invoke_wb_search("C_".into());
    assert_eq!(ui.get_wb_search_results().row_count(), 1);
    ui.invoke_wb_pick(0);
    assert_eq!(ui.get_wb_original(), "c_3.txt");

    // Pin by key.
    key(&ui, "p");
    assert_eq!(ui.get_wb_pins().row_count(), 1);
    key(&ui, "P");
    assert_eq!(ui.get_wb_pins().row_count(), 0);

    // Stop after step 1: later steps dim, renaming is off until a full preview.
    preview_now(&app);
    assert!(ui.get_can_rename());
    ui.invoke_wb_stop(0);
    assert_eq!(ui.get_stop_at(), 0);
    preview_now(&app);
    assert!(!ui.get_can_rename());
    assert_eq!(ui.get_wb_flow().row_data(1).unwrap().state, 6);
    ui.invoke_wb_clear_stop();
    assert!(!ui.get_can_rename(), "still the partial preview");
    preview_now(&app);
    assert!(ui.get_can_rename());

    // The recipe item shows the recipe settings.
    ui.invoke_select_step(-1);
    assert!(ui.get_options().row_count() > 0);

    // Text view: valid text applies after the pause, invalid text reports.
    ui.set_wb_text_view(true);
    assert!(ui.get_recipe_text().contains("type = \"number\""));
    ui.invoke_wb_text_edited("schema = 1\nname = \"t\"\n# mine\n[[step]]\ntype = \"case\"\nmode = \"lower\"\n".into());
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(400));
    assert_eq!(ui.get_steps().row_count(), 1);
    assert!(app.ctx.st.borrow().original.as_deref().is_some_and(|o| o.contains("# mine")));
    ui.invoke_wb_text_edited("schema = 1\nname = [".into());
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(400));
    assert!(!ui.get_text_error().is_empty());
    assert_eq!(ui.get_steps().row_count(), 1, "the last valid recipe stays");

    // Back to Simple: the stop is gone, the page too.
    ui.invoke_wb_stop(0);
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
    assert!(ui.get_recipe_name().contains("Photo"), "{}", ui.get_recipe_name());

    // The steps library: typing narrows it, Enter adds the first match.
    ui.invoke_new_recipe();
    ui.invoke_add_step("case".into());
    ui.invoke_select_step(-1);
    let add = i_slint_backend_testing::ElementHandle::find_by_accessible_label(&ui, "Add step")
        .find(|e| e.type_name().is_some_and(|t| t == "Button"))
        .expect("add step button");
    press_release(&ui, center(&add));
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
    for ch in "counter".chars() {
        key(&ui, &ch.to_string());
    }
    assert_eq!(ui.get_library().row_count(), 1);
    key(&ui, &SharedString::from(slint::platform::Key::Return));
    let kinds: Vec<String> = ui.get_steps().iter().map(|s| s.kind.to_string()).collect();
    assert_eq!(kinds.last().map(String::as_str), Some("number"), "{kinds:?}");
}

#[test]
fn density_is_applied_and_remembered() {
    let (dir, ui, _app) = setup();
    assert_eq!(ui.global::<Theme>().get_density(), 1, "comfortable by default");
    ui.invoke_density_changed(2);
    assert_eq!(ui.global::<Theme>().get_density(), 2);
    assert!(ui.global::<Theme>().get_row_h() > 40.0);
    let saved = persist::load_settings(&Dirs { config: dir.path().join("config"), data: dir.path().join("data") });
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
    ui.invoke_add_step("case".into()); // the add button shows below the steps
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
    assert_eq!(ui.get_steps().row_count(), 2);
    assert_eq!(ui.get_steps().row_data(1).unwrap().kind, "number");
    assert_eq!(ui.get_selected_step(), 1);
    let keys: Vec<String> = ui.get_fields().iter().map(|f| f.key.to_string()).collect();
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
        ui.invoke_add_step(k.into());
    }
    ui.invoke_select_step(-1);
    let kinds = || ui.get_steps().iter().map(|s| s.kind.to_string()).collect::<Vec<_>>();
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
    assert_eq!(ui.get_selected_step(), -1, "a drag doesn't select");

    // A plain click still selects.
    cards()[1].mock_single_click(PointerEventButton::Left);
    assert_eq!(ui.get_selected_step(), 1);
}

#[test]
fn editing_steps_through_the_ui() {
    let (_dir, ui, _app) = setup();
    assert_eq!(ui.get_steps().row_count(), 0);
    assert!(!ui.get_can_rename());

    ui.invoke_quick_action("clean".into());
    assert_eq!(ui.get_steps().row_count(), 2);
    assert!(ui.get_dirty());
    assert_eq!(ui.get_selected_step(), 0);
    assert!(ui.get_fields().row_count() > 0);

    ui.invoke_add_step("replace".into());
    assert_eq!(ui.get_steps().row_count(), 3);
    assert_eq!(ui.get_selected_step(), 2);
    ui.invoke_field_toggled("regex".into(), true);
    ui.invoke_field_edited("find".into(), "(".into());
    let find = ui.get_fields().iter().find(|f| f.key == "find").unwrap();
    assert_eq!(find.value, "(");
    assert!(!find.error.is_empty(), "invalid regex is reported on the field");
    assert!(ui.get_issues().row_count() > 0, "and blocks the recipe");

    ui.invoke_move_step(2, -1);
    assert_eq!(ui.get_selected_step(), 1);
    assert_eq!(ui.get_steps().row_data(1).unwrap().kind, "replace");
    ui.invoke_delete_step(1);
    assert_eq!(ui.get_steps().row_count(), 2);
    assert_eq!(ui.get_issues().row_count(), 0);
    ui.invoke_toggle_step(0, false);
    assert!(!ui.get_steps().row_data(0).unwrap().enabled);
}

#[test]
fn starters_open_as_editable_copies() {
    let (dir, ui, _app) = setup();
    assert!(ui.get_library_names().row_count() >= 7);
    ui.invoke_library_selected(0);
    assert!(!ui.get_readonly(), "a starter can be changed at once");
    assert!(!ui.get_dirty());
    assert_eq!(ui.get_library_current(), -1, "it is a copy, not the starter itself");

    ui.invoke_save_recipe_as();
    assert!(!ui.get_prompt_title().is_empty());
    ui.set_prompt_value("My numbering".into());
    ui.invoke_prompt_done(true);
    assert!(ui.get_prompt_title().is_empty());
    assert!(!ui.get_readonly());
    assert!(!ui.get_dirty());
    assert_eq!(ui.get_recipe_name(), "My numbering");
    let saved = dir.path().join("config/recipes/my-numbering.toml");
    let text = std::fs::read_to_string(&saved).unwrap();
    assert!(text.contains("name = \"My numbering\""), "{text}");
    assert!(text.contains("# Puts a running number"), "starter comments survive: {text}");
    // The library now lists it and selects it.
    assert_eq!(ui.get_library_names().row_data(ui.get_library_current() as usize).unwrap(), "My numbering");
}

#[test]
fn presets_and_settings_persist() {
    let (dir, ui, _app) = setup();
    ui.invoke_add_step("case".into());
    ui.invoke_save_preset(0);
    ui.set_prompt_value("Title it".into());
    ui.invoke_prompt_done(true);
    assert_eq!(ui.get_preset_names().row_count(), 1);
    ui.invoke_add_preset(0);
    assert_eq!(ui.get_steps().row_count(), 2);

    ui.invoke_theme_changed(2);
    ui.invoke_policy_changed(2);
    let dirs = Dirs { config: dir.path().join("config"), data: dir.path().join("data") };
    let s = persist::load_settings(&dirs);
    assert_eq!((s.theme, s.policy), (2, 2));
}

#[test]
fn unsaved_edits_need_confirmation() {
    let (_dir, ui, _app) = setup();
    ui.invoke_add_step("case".into());
    assert!(ui.get_dirty());
    ui.invoke_library_selected(0);
    assert!(!ui.get_confirm_text().is_empty(), "asks before discarding");
    ui.invoke_confirm_done(false);
    assert!(ui.get_confirm_text().is_empty());
    assert_eq!(ui.get_steps().row_count(), 1, "edits kept");
    ui.invoke_library_selected(0);
    ui.invoke_confirm_done(true);
    assert!(!ui.get_dirty());
    assert!(ui.get_steps().row_count() >= 1 && ui.get_recipe_name() != "Untitled recipe", "starter loaded");
}

#[test]
fn options_change_the_recipe() {
    let (_dir, ui, _app) = setup();
    assert!(ui.get_options().row_count() >= 7);
    ui.invoke_option_edited("counter.start".into(), "5".into());
    assert!(ui.get_dirty());
    let start = ui.get_options().iter().find(|f| f.key == "counter.start").unwrap();
    assert_eq!(start.value, "5");
}

#[test]
fn inputs_follow_renames() {
    let moves = vec![(PathBuf::from("/a/x"), PathBuf::from("/a/y")), (PathBuf::from("/a"), PathBuf::from("/b"))];
    assert_eq!(follow(Path::new("/a/x"), &moves), PathBuf::from("/b/y"));
    assert_eq!(follow(Path::new("/a/z"), &moves), PathBuf::from("/b/z"));
    assert_eq!(follow(Path::new("/c"), &moves), PathBuf::from("/c"));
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
        st.inputs.paths = vec![root.clone()];
        st.inputs.recursive = true;
        st.recipe = recipe::parse(
            "schema = 1\nname = \"t\"\n[[step]]\ntype = \"case\"\nmode = \"title\"\n[[step]]\ntype = \"number\"\n",
        )
        .unwrap()
        .recipe;
        st.rescan = true;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let w = Worker::spawn(move |p| {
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
        PREVIEW_SINK.with(|s| (s.borrow().as_ref().expect("sink"))(p));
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
    ui.invoke_filter_changed(1);
    eprintln!("filter change: {:?}", t.elapsed());
    let t = Instant::now();
    app.ctx.set_mode(1);
    eprintln!("switch to Inspect: {:?}", t.elapsed());
    round("warm, Inspect mode");
    let t = Instant::now();
    app.ctx.refresh_recipe();
    eprintln!("refresh_recipe: {:?}", t.elapsed());
    eprintln!("rows: {}", ui.get_rows().row_count());
}

/// Every step in the library has a sentence that names only fields the step
/// really has (otherwise the editor falls back to the stacked form).
#[test]
fn every_step_type_reads_as_a_sentence() {
    let (_dir, ui, _app) = setup();
    for (_, kind) in recipe_edit::LIBRARY {
        ui.invoke_new_recipe();
        ui.invoke_add_step((*kind).into());
        let form = ui.global::<StepForm>();
        assert!(form.get_sentence().row_count() > 0, "{kind} has no usable sentence");
        let shown = form.get_sentence().iter().filter(|p| p.is_field).count()
            + form.get_blocks().row_count()
            + form.get_more().row_count();
        assert_eq!(shown, ui.get_fields().row_count(), "{kind}: every visible field is offered exactly once");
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
    ui.invoke_add_step("number".into());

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
    let start = field(&ui, "Start at", "TextField");
    press_release(&ui, center(&start));
    for ch in "25".chars() {
        key(&ui, &ch.to_string());
    }
    let text = recipe::save("", &app.ctx.st.borrow().recipe).unwrap();
    assert!(text.contains("start = 125"), "every key reaches the field: {text}");

    // Undo reaches the field that was typed in: it shows the old value again.
    assert_eq!(field(&ui, "Start at", "TextField").accessible_value().as_deref(), Some("125"));
    ui.invoke_undo_edit();
    // The field catches up when the UI next processes its changes.
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(20));
    assert_eq!(field(&ui, "Start at", "TextField").accessible_value().as_deref(), Some("1"));
    ui.invoke_redo_edit();

    // The rest is one click away.
    assert!(ElementHandle::find_by_accessible_label(&ui, "Count up by").next().is_none());
    let more = ElementHandle::find_by_accessible_label(&ui, "More settings").next().expect("more settings");
    press_release(&ui, center(&more));
    assert!(ElementHandle::find_by_accessible_label(&ui, "Count up by").next().is_some());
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
    assert_eq!(ui.get_steps().row_data(0).unwrap().kind, "number");
    assert!(!ui.get_readonly(), "a picked goal can be edited at once");
    assert!(ui.get_dirty());

    // Pictures and no steps: the photo starters are offered.
    let root = dir.path().join("in");
    std::fs::create_dir_all(&root).unwrap();
    for n in ["a.jpg", "b.JPG", "c.png", "d.cr3", "notes.txt"] {
        std::fs::write(root.join(n), b"x").unwrap();
    }
    app.ctx.st.borrow_mut().dirty = false;
    ui.invoke_new_recipe();
    {
        let mut st = app.ctx.st.borrow_mut();
        st.inputs.paths = vec![root];
        st.rescan = true;
    }
    preview_now(&app);
    let ids: Vec<String> = goals.get_fitting().iter().map(|g| g.id.to_string()).collect();
    assert_eq!(ids, ["photos-by-day", "date-prefix", "number"]);
    assert!(goals.get_fitting_title().contains("4 of 5"), "{}", goals.get_fitting_title());

    // Picking one fills the recipe; the offer goes away.
    goals.invoke_picked("date-prefix".into());
    assert_eq!(ui.get_steps().row_data(0).unwrap().kind, "date");
    assert_eq!(goals.get_fitting().row_count(), 0);
}

/// Ctrl+Z takes back edits one by one: a recipe change, an exclusion, a
/// setting. Redo brings them back; typing in one field is one step.
#[test]
fn edits_can_be_undone_and_redone() {
    let (_dir, ui, app) = setup();
    let kinds = |ui: &AppWindow| ui.get_steps().iter().map(|s| s.kind.to_string()).collect::<Vec<_>>();
    let pause = || std::thread::sleep(Duration::from_millis(750));
    ui.invoke_add_step("case".into());
    pause();
    ui.invoke_add_step("number".into());
    pause();
    // Three quick edits of one field are a single step.
    for v in ["2", "25", "250"] {
        ui.invoke_field_edited("start".into(), v.into());
    }
    pause();
    ui.invoke_policy_changed(2);
    assert_eq!(kinds(&ui), ["case", "number"]);
    assert!(app.ctx.st.borrow().history.can_undo());

    ui.invoke_undo_edit();
    assert_eq!(ui.get_policy(), 0, "the setting is back");
    ui.invoke_undo_edit();
    let start = |ui: &AppWindow| ui.get_fields().iter().find(|f| f.key == "start").map(|f| f.value.to_string());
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
    assert_eq!(ui.get_policy(), 2);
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
        st.inputs.paths = vec![root];
        st.rescan = true;
    }
    // Every file gets the same new name.
    ui.invoke_add_step("set".into());
    ui.invoke_field_edited("text".into(), "same".into());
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
        let w = Worker::spawn(move |p| {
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
    assert_eq!(ui.get_policy(), 2);
    preview_now(&app);
    assert!(groups().is_empty(), "the clash is solved");
    assert!(ui.get_can_rename());
    assert!(ui.get_toast_edit(), "the toast offers Undo for the fix");

    ui.invoke_undo_edit();
    assert_eq!(ui.get_policy(), 0);
    preview_now(&app);
    assert_eq!(groups().len(), 1, "the problem is back");

    // "Show these files" narrows the list to the group; "Show all" undoes it.
    std::fs::write(dir.path().join("in/other.md"), b"x").unwrap();
    app.ctx.st.borrow_mut().rescan = true;
    ui.global::<crate::Conditions>().invoke_add("when".into());
    ui.global::<crate::Conditions>().invoke_set_value("when".into(), 0, "txt".into());
    preview_now(&app);
    assert_eq!(ui.get_rows().row_count(), 4);
    problems.invoke_show(0);
    assert_eq!(ui.get_rows().row_count(), 3);
    assert_eq!(problems.get_showing(), "New name is already taken");
    problems.invoke_show_all();
    assert_eq!(ui.get_rows().row_count(), 4);

    // A value that tells the files apart goes into every name.
    problems.invoke_fix(0, 1);
    preview_now(&app);
    assert!(groups().is_empty(), "the original names tell them apart");
    assert_eq!(ui.get_rows().row_data(0).unwrap().target, "same a.txt");
    ui.invoke_undo_edit();
    preview_now(&app);

    // Leaving the files out is always possible.
    problems.invoke_fix(0, 2);
    preview_now(&app);
    assert!(groups().is_empty());
    assert_eq!(app.ctx.st.borrow().excluded.len(), 3);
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
        st.inputs.paths = vec![root];
        st.rescan = true;
    }
    ui.invoke_add_step("case".into());
    ui.invoke_field_chosen("mode".into(), 3); // UPPER
    preview_now(&app);
    let rows =
        |ui: &AppWindow| ui.get_rows().iter().map(|r| (r.target.to_string(), r.manual, r.status)).collect::<Vec<_>>();
    assert_eq!(rows(&ui)[0].0, "A.txt");

    let names = ui.global::<Names>();
    names.invoke_typed(0, "  special one.txt ".into());
    preview_now(&app);
    assert_eq!(rows(&ui)[0], ("special one.txt".to_owned(), true, 1));
    assert_eq!(rows(&ui)[1], ("B.txt".to_owned(), false, 1), "other files follow the recipe");

    // It stays when the recipe changes, and is still checked.
    ui.invoke_field_chosen("mode".into(), 2);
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

/// Double-clicking a row opens a field in place; Enter applies what was typed.
#[test]
fn a_double_click_edits_a_name_in_place() {
    use i_slint_backend_testing::ElementHandle;
    let (dir, ui, app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.show().unwrap();
    let root = dir.path().join("in");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.txt"), b"x").unwrap();
    {
        let mut st = app.ctx.st.borrow_mut();
        st.inputs.paths = vec![root];
        st.rescan = true;
    }
    ui.invoke_add_step("case".into());
    ui.invoke_field_chosen("mode".into(), 3);
    preview_now(&app);
    let label = "New name, typed by hand";
    assert!(ElementHandle::find_by_accessible_label(&ui, label).next().is_none());
    let name = ElementHandle::find_by_accessible_label(&ui, "a.txt").next().expect("the row shows the file");
    press_release(&ui, center(&name));
    // Selecting rebuilds the row, so the second press finds it anew.
    let name = ElementHandle::find_by_accessible_label(&ui, "a.txt").next().expect("row again");
    press_release(&ui, center(&name));
    assert!(ElementHandle::find_by_accessible_label(&ui, label).next().is_some(), "the field opens in the row");
    // The name is selected, so typing replaces it.
    for ch in "new.txt".chars() {
        key(&ui, &ch.to_string());
    }
    key(&ui, &SharedString::from(slint::platform::Key::Return));
    assert_eq!(app.ctx.st.borrow().manual.values().next().map(String::as_str), Some("new.txt"));
    assert!(ElementHandle::find_by_accessible_label(&ui, label).next().is_none(), "Enter closes the field");
}

/// The "…" on a step card opens its actions, also for a recipe that came
/// from a built-in starter; Duplicate clones the step, and so does Ctrl+D.
#[test]
fn step_actions_open_from_the_card_and_clone_steps() {
    use i_slint_backend_testing::ElementHandle;
    let (_dir, ui, _app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.show().unwrap();
    ui.invoke_library_selected(0);
    let before = ui.get_steps().row_count();
    assert!(before >= 1);
    let actions = ElementHandle::find_by_accessible_label(&ui, "Step actions").next().expect("the … button");
    press_release(&ui, center(&actions));
    let duplicate =
        ElementHandle::find_by_accessible_label(&ui, "Duplicate   Ctrl+D").next().expect("the menu is open");
    duplicate.mock_single_click(slint::platform::PointerEventButton::Left);
    assert_eq!(ui.get_steps().row_count(), before + 1);
    let kinds: Vec<String> = ui.get_steps().iter().map(|s| s.kind.to_string()).collect();
    assert_eq!(kinds[0], kinds[1], "the clone sits next to its original");

    ui.invoke_select_step(0);
    ui.invoke_duplicate_step(ui.get_selected_step());
    assert_eq!(ui.get_steps().row_count(), before + 2);
}

/// The switch on a step card turns the step off and on by mouse, and
/// follows changes made elsewhere (the menu, undo).
#[test]
fn step_switches_work_by_mouse_and_follow_the_recipe() {
    use i_slint_backend_testing::ElementHandle;
    let (_dir, ui, _app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.show().unwrap();
    ui.invoke_library_selected(0);
    let enabled = |ui: &AppWindow| ui.get_steps().row_data(0).unwrap().enabled;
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
    ui.invoke_toggle_step(0, false);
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
        st.inputs.paths = vec![root];
        st.rescan = true;
    }
    preview_now(&app);
    ui.invoke_row_pressed(0, false, false);
    let details = ui.global::<crate::Details>();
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
        let stop = std::sync::atomic::AtomicBool::new(false);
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
    assert_eq!(ui.get_rows().row_data(0).unwrap().target, "a Trip.txt");

    // A template is selected: the value goes into it; dates get a format.
    details.invoke_use("modified".into());
    let text = recipe::save("", &app.ctx.st.borrow().recipe).unwrap();
    assert!(text.contains("text = \" {parent}{modified:%Y-%m-%d}\""), "{text}");
    assert_eq!(ui.get_steps().row_count(), 1);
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
        recipe_source: Some(starter.id.clone()),
        ..Workspace::default()
    };
    persist::save_workspace(&dirs, &ws).unwrap();
    let ui = AppWindow::new().unwrap();
    let _app = install(&ui, Vec::new(), Some(dirs)).unwrap();
    assert!(ui.get_steps().row_count() >= 2, "the session's recipe is back");
    assert!(!ui.get_readonly());
    ui.invoke_toggle_step(0, false);
    assert!(!ui.get_steps().row_data(0).unwrap().enabled);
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
        st.inputs.paths = vec![root];
        st.rescan = true;
    }
    ui.invoke_add_step("case".into());
    ui.invoke_field_chosen("mode".into(), 3);
    preview_now(&app);
    ui.invoke_row_pressed(2, false, false);
    let conditions = ui.global::<crate::Conditions>();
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
    assert_eq!(ui.global::<crate::Conditions>().get_tokens().row_data(row.token_index as usize).unwrap(), "ext");
    preview_now(&app);
    assert_eq!(conditions.get_step_note(), "Applies to 2 of 3 files.");
    assert_eq!(ui.get_rows().row_data(2).unwrap().status, 0, "the text file is left alone");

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
    ui.invoke_field_edited("when".into(), "not (ext in ['txt'])".into());
    assert!(!field(&ui).cond_simple);
    assert!(field(&ui).error.is_empty());

    // The recipe's filter uses the same editor.
    conditions.invoke_add("filter.when".into());
    conditions.invoke_set_value("filter.when".into(), 0, "jpg".into());
    assert_eq!(app.ctx.st.borrow().recipe.filter.when.as_deref(), Some("ext == 'jpg'"));
    preview_now(&app);
    assert_eq!(ui.get_rows().row_count(), 2);
    assert_eq!(conditions.get_filter_note(), "Applies to 2 of 3 files.");
}

/// In German, every step still reads as a sentence whose slots are real
/// fields, and switching the language in Settings changes the texts at once.
#[test]
fn german_sentences_fit_their_fields_and_the_language_switches_live() {
    let (dir, ui, _app) = setup();
    let strings = ui.global::<Strings>();
    assert_eq!(strings.invoke_step_title("number".into()), "Number");
    ui.invoke_language_changed(2);
    assert_eq!(strings.invoke_step_title("number".into()), "Nummer");
    for (_, kind) in recipe_edit::LIBRARY {
        ui.invoke_new_recipe();
        ui.invoke_confirm_done(true);
        ui.invoke_add_step((*kind).into());
        let form = ui.global::<StepForm>();
        assert!(form.get_sentence().row_count() > 0, "{kind}: the German sentence names a field the step lacks");
        let shown = form.get_sentence().iter().filter(|p| p.is_field).count()
            + form.get_blocks().row_count()
            + form.get_more().row_count();
        assert_eq!(shown, ui.get_fields().row_count(), "{kind}");
    }
    // The choice is remembered.
    let saved = std::fs::read_to_string(dir.path().join("config/settings.toml")).unwrap();
    assert!(saved.contains("language = \"de\""), "{saved}");
    // Back to English, for the tests that share this thread's texts.
    ui.invoke_language_changed(1);
    assert_eq!(strings.invoke_step_title("number".into()), "Number");
}
