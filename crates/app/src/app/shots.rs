//! Screenshots rendered headless with Slint's software renderer, written as
//! PPM files (convert with `magick shot.ppm shot.png`).

use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType, Rgb565Pixel};
use slint::platform::{Platform, WindowAdapter};

use super::tests::*;
use super::*;
use crate::{GroupAction, SelectionAction, StepForm};

/// Makes every window of this test process a software window of this size.
pub(super) fn software_window(w: u32, h: u32) -> Rc<MinimalSoftwareWindow> {
    struct P(Rc<MinimalSoftwareWindow>);
    impl Platform for P {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
            Ok(self.0.clone())
        }
    }
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(P(window.clone()))).unwrap();
    window.set_size(slint::PhysicalSize::new(w, h));
    window
}

/// Renders the window once animations (button colours, slides) are done.
pub(super) fn write_ppm(window: &MinimalSoftwareWindow, path: &Path) {
    std::thread::sleep(Duration::from_millis(250));
    slint::platform::update_timers_and_animations();
    let size = window.size();
    let (w, h) = (size.width, size.height);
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
    std::fs::write(path, ppm).unwrap();
}

/// The README's screenshots: a photo folder tidied by a three-step recipe,
/// in both themes, the same files in Inspect, and the Problems panel.
/// `EDICT_SHOTS=folder cargo test -p edict-app readme_shots -- --ignored`
#[test]
#[ignore = "writes the README screenshots"]
fn readme_shots() {
    let Some(out) = std::env::var_os("EDICT_SHOTS").map(PathBuf::from) else { return };
    let window = software_window(1280, 800);
    let dir = tempfile::tempdir().unwrap();
    let dirs = Dirs { config: dir.path().join("config"), data: dir.path().join("data") };
    let ui = AppWindow::new().unwrap();
    let app = install(&ui, Vec::new(), Some(dirs)).unwrap();
    ui.show().unwrap();
    let shot = |name: &str| {
        ui.set_toast("".into());
        write_ppm(&window, &out.join(format!("{name}.ppm")));
    };

    let files = dir.path().join("Portugal 2024");
    std::fs::create_dir_all(&files).unwrap();
    // One photo a day from 2024-07-14, 10:00 UTC.
    let day = |n: u64| SystemTime::UNIX_EPOCH + Duration::from_secs(1_720_951_200 + n * 86_400);
    let photos = [
        "beach_party [HD].jpg",
        "kids_at_the_pool.jpg",
        "sunset over the harbour.jpg",
        "dinner_in_lisbon.jpg",
        "old_town_walk.jpg",
        "surfing lesson [edited].jpg",
        "train_to_porto.jpg",
        "family photo {final}.jpg",
    ];
    let write = |name: &str, n: u64| {
        let path = files.join(name);
        std::fs::write(&path, "x").unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(day(n)).unwrap();
    };
    for (n, name) in photos.iter().enumerate() {
        write(name, n as u64);
    }
    app.ctx.add_paths(vec![files.clone()]);
    {
        let mut st = app.ctx.st.borrow_mut();
        st.recipe.steps.clear();
        for s in ["type = \"clean\"", "type = \"case\"\nmode = \"title\"", "type = \"date\"\nsource = \"modified\""] {
            st.recipe.steps.push(toml::from_str(s).unwrap());
        }
        st.selected_step = 1;
    }
    app.ctx.refresh_recipe();
    preview_now(&app);
    shot("overview");
    ui.global::<Theme>().set_mode(2);
    shot("overview-dark");
    ui.global::<Theme>().set_mode(1);

    ui.invoke_mode_changed(1);
    preview_now(&app);
    ui.global::<Inspect>().invoke_search("beach".into());
    ui.global::<Inspect>().invoke_pick(0);
    preview_now(&app);
    shot("inspect");
    ui.invoke_mode_changed(0);

    // A second beach photo from the same day gets the same new name.
    write("Beach Party.jpg", 0);
    app.ctx.add_paths(vec![files.join("Beach Party.jpg")]);
    preview_now(&app);
    ui.global::<Problems>().set_open(true);
    shot("problems");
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
    ui.global::<Selection>().invoke_act(SelectionAction::Clear);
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
    groups.invoke_action(0, GroupAction::Group);
    ui.set_prompt_value("Tidy up".into());
    ui.invoke_prompt_done(true);
    groups.invoke_action(1, GroupAction::Join);
    ui.global::<CurrentRecipe>().invoke_select_step(1);
    preview_now(&_app);
    shot("20-group");
    groups.invoke_action(0, GroupAction::Fold);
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
