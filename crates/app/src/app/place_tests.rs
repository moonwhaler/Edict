//! UI tests: an Insert step's place, picked in the example's name.

use i_slint_backend_testing::{AccessibleRole, ElementHandle, mock_elapsed_time};
use slint::Model;
use slint::platform::{Key, WindowEvent};

use super::shots::{software_window, write_ppm};
use super::tests::*;
use super::*;
use crate::StepForm;

const INSERT: &str = "type = \"insert\"\ntext = \"NEW\"\n";

/// Files with these names, and an Insert step with these settings selected.
fn inserting(names: &[&str], settings: &str) -> (tempfile::TempDir, AppWindow, App) {
    let (dir, ui, app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 900.0));
    ui.show().unwrap();
    listed(dir.path(), &app, names);
    select_step(&app, settings);
    (dir, ui, app)
}

fn select_step(app: &App, settings: &str) {
    {
        let mut st = app.ctx.st.borrow_mut();
        st.recipe.steps = vec![toml::from_str(&format!("{INSERT}{settings}")).unwrap()];
        st.selected_step = 0;
    }
    app.ctx.reset_history();
    app.ctx.refresh_recipe();
    preview_now(app);
}

/// The letters of the name; none when it isn't shown.
fn letters(ui: &AppWindow) -> Vec<ElementHandle> {
    let line = ElementHandle::find_by_element_type_name(ui, "PlaceLine").next();
    line.map_or_else(Vec::new, |l| l.query_descendants().match_type_name("Text").find_all())
}

/// Clicks on the left or right part of a letter.
fn click(ui: &AppWindow, letter: usize, right: bool) {
    let mut at = center(&letters(ui)[letter]);
    at.x += if right { 2.0 } else { -2.0 };
    press_release(ui, at);
    mock_elapsed_time(Duration::from_millis(20));
}

fn new_name(ui: &AppWindow, app: &App) -> String {
    preview_now(app);
    ui.global::<Files>().get_rows().row_data(0).unwrap().target.to_string()
}

/// The step's position and index as the recipe has them; the end is left out.
fn written(app: &App) -> String {
    let text = recipe::save("", &app.ctx.st.borrow().recipe).unwrap();
    text.lines().filter(|l| l.starts_with("position") || l.starts_with("index")).collect::<Vec<_>>().join(", ")
}

#[test]
fn a_click_between_two_letters_puts_the_text_there() {
    let (_dir, ui, app) = inserting(&["IMG_0042.jpg"], "");
    assert_eq!(new_name(&ui, &app), "IMG_0042NEW.jpg");
    click(&ui, 3, false);
    assert_eq!(new_name(&ui, &app), "IMGNEW_0042.jpg");
    assert_eq!(written(&app), "index = 3");
    click(&ui, 3, true);
    assert_eq!(new_name(&ui, &app), "IMG_NEW0042.jpg");
    click(&ui, 0, false);
    assert_eq!(new_name(&ui, &app), "NEWIMG_0042.jpg");
    assert_eq!(written(&app), "position = \"start\"");
    // The extension belongs to another part of the name: its letters are the end.
    click(&ui, 10, false);
    assert_eq!(new_name(&ui, &app), "IMG_0042NEW.jpg");
    assert_eq!(written(&app), "");
}

#[test]
fn the_room_behind_the_name_is_its_end() {
    let (_dir, ui, app) = inserting(&["IMG_0042.jpg"], "index = 2");
    let last = center(letters(&ui).last().unwrap());
    press_release(&ui, slint::LogicalPosition::new(last.x + 60.0, last.y));
    assert_eq!(new_name(&ui, &app), "IMG_0042NEW.jpg");
}

#[test]
fn a_step_that_counts_from_the_end_goes_on_doing_so() {
    let (_dir, ui, app) = inserting(&["IMG_0042.jpg"], "index = -1");
    click(&ui, 4, false);
    assert_eq!(new_name(&ui, &app), "IMG_NEW0042.jpg");
    assert_eq!(written(&app), "index = -4");
}

#[test]
fn one_click_is_one_undo_step() {
    let (_dir, ui, app) = inserting(&["IMG_0042.jpg"], "");
    click(&ui, 1, false);
    click(&ui, 2, false);
    // The place it already has is no edit.
    click(&ui, 2, false);
    ui.invoke_undo_edit();
    assert_eq!(new_name(&ui, &app), "INEWMG_0042.jpg");
    ui.invoke_undo_edit();
    assert_eq!(new_name(&ui, &app), "IMG_0042NEW.jpg");
    assert!(!app.ctx.st.borrow().history.can_undo());
}

/// A number the setting can't take gives way to the picked place.
#[test]
fn a_click_replaces_a_refused_number() {
    let (_dir, ui, app) = inserting(&["IMG_0042.jpg"], "index = 2");
    ui.global::<Fields>().invoke_edited("index".into(), "2x".into());
    assert!(!app.ctx.st.borrow().refused.is_empty());
    click(&ui, 2, false);
    assert!(app.ctx.st.borrow().refused.is_empty());
    assert_eq!(ui.global::<CurrentRecipe>().get_issues().row_count(), 0);
}

#[test]
fn the_keys_move_the_place() {
    let (_dir, ui, app) = inserting(&["IMG_0042.jpg"], "index = 2");
    let line = || element(&ui, "PlaceLine");
    let value = || line().accessible_value().unwrap().to_string();
    assert_eq!(line().accessible_role(), Some(AccessibleRole::Slider));
    assert_eq!(line().accessible_label().as_deref(), Some("Place of the text"));
    assert_eq!(line().accessible_description().as_deref(), Some("IMG_0042.jpg"));
    assert_eq!((value(), line().accessible_value_maximum()), ("2".into(), Some(8.0)));

    // A click leaves the keys with the name.
    click(&ui, 3, false);
    for (pressed, place, name) in [
        (Key::RightArrow, "4", "IMG_NEW0042.jpg"),
        (Key::LeftArrow, "3", "IMGNEW_0042.jpg"),
        (Key::End, "8", "IMG_0042NEW.jpg"),
        (Key::RightArrow, "8", "IMG_0042NEW.jpg"),
        (Key::Home, "0", "NEWIMG_0042.jpg"),
        (Key::LeftArrow, "0", "NEWIMG_0042.jpg"),
        (Key::RightArrow, "1", "INEWMG_0042.jpg"),
    ] {
        key(&ui, &SharedString::from(pressed));
        assert_eq!((value().as_str(), new_name(&ui, &app).as_str()), (place, name));
    }
    line().invoke_accessible_increment_action();
    assert_eq!(value(), "2");
}

/// A key there and back again leaves the step as it was, also over the end.
#[test]
fn the_keys_go_on_counting_from_the_end() {
    let (_dir, ui, app) = inserting(&["IMG_0042.jpg"], "index = -1");
    click(&ui, 6, false);
    for (pressed, place) in [
        (Key::RightArrow, "index = -1"),
        (Key::RightArrow, ""),
        (Key::LeftArrow, "index = -1"),
        (Key::LeftArrow, "index = -2"),
    ] {
        key(&ui, &SharedString::from(pressed));
        assert_eq!(written(&app), place);
    }
}

/// Presses Tab until the arrow keys move the text.
fn tab_to_the_name(ui: &AppWindow, app: &App) {
    let before = written(app);
    for _ in 0..60 {
        key(ui, &SharedString::from(Key::Tab));
        key(ui, &SharedString::from(Key::RightArrow));
        if written(app) != before {
            return;
        }
    }
    panic!("Tab never reached the name");
}

#[test]
fn tab_reaches_the_name() {
    let (_dir, ui, app) = inserting(&["IMG_0042.jpg"], "index = 2");
    tab_to_the_name(&ui, &app);
    assert_eq!(written(&app), "index = 3");
}

#[test]
fn letters_are_what_people_see_as_one() {
    let (_dir, ui, app) = inserting(&["千と👨‍👩‍👧‍👦 e\u{301}й.txt"], "");
    assert_eq!(letters(&ui).len(), 10);
    for (letter, name) in [
        (1, "千NEWと👨‍👩‍👧‍👦 e\u{301}й.txt"),
        (2, "千とNEW👨‍👩‍👧‍👦 e\u{301}й.txt"),
        (3, "千と👨‍👩‍👧‍👦NEW e\u{301}й.txt"),
        (5, "千と👨‍👩‍👧‍👦 e\u{301}NEWй.txt"),
    ] {
        click(&ui, letter, false);
        assert_eq!(new_name(&ui, &app), name);
    }
}

/// A long name goes on in the next line, and every letter can be clicked.
#[test]
fn a_long_name_wraps() {
    let long = "Summer holiday in Portugal with the whole family at Praia da Marinha, original export 0042.jpg";
    let (_dir, ui, app) = inserting(&[long], "");
    let line = element(&ui, "PlaceLine");
    let (left, right) = (line.absolute_position().x, line.absolute_position().x + line.size().width);
    let all = letters(&ui);
    assert_eq!(all.len(), long.len());
    assert!(all.iter().all(|l| l.absolute_position().x >= left && l.absolute_position().x + l.size().width <= right));
    assert!(all[80].absolute_position().y > all[0].absolute_position().y);
    click(&ui, 82, false);
    assert_eq!(new_name(&ui, &app), format!("{}NEW{}", &long[..82], &long[82..]));
}

#[test]
fn there_is_no_line_without_a_name_to_pick_in() {
    let (dir, ui, app) = setup();
    let shown = || !letters(&ui).is_empty();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 900.0));
    ui.show().unwrap();
    select_step(&app, "");
    assert!(!shown(), "no files");
    listed(dir.path(), &app, &["a.txt"]);
    assert!(shown());
    ui.global::<Library>().invoke_add_step("case".into());
    preview_now(&app);
    assert!(!shown(), "another step");
    ui.global::<CurrentRecipe>().invoke_select_step(0);
    assert!(shown());
    ui.global::<Files>().invoke_clear();
    preview_now(&app);
    assert!(!shown(), "the files are gone");
    let hebrew = dir.path().join("rtl");
    std::fs::create_dir(&hebrew).unwrap();
    std::fs::write(hebrew.join("חופשה 1.jpg"), "x").unwrap();
    app.ctx.add_paths(vec![hebrew]);
    preview_now(&app);
    assert!(!shown(), "read from right to left");
    assert_eq!(ui.global::<StepForm>().get_result_before(), "חופשה 1.jpg");
}

/// The selected file leaves the list with an edit: the first one takes over.
#[test]
fn the_name_is_one_of_the_listed_files() {
    let (_dir, ui, app) = inserting(&["a.jpg", "b.png"], "");
    app.ctx.press_row(1, false, false);
    preview_now(&app);
    assert_eq!(ui.global::<Place>().get_name(), "b.png");
    ui.global::<Fields>().invoke_edited("filter.extensions".into(), "jpg".into());
    preview_now(&app);
    assert_eq!(ui.global::<Place>().get_name(), "a.jpg");
}

#[test]
fn inspect_has_the_name_too() {
    let (_dir, ui, app) = inserting(&["IMG_0042.jpg"], "");
    ui.invoke_mode_changed(1);
    preview_now(&app);
    click(&ui, 3, false);
    assert_eq!(new_name(&ui, &app), "IMGNEW_0042.jpg");
    // The arrow keys of the page (another example) leave the place alone.
    key(&ui, &SharedString::from(Key::RightArrow));
    assert_eq!(new_name(&ui, &app), "IMG_NEW0042.jpg");
}

/// Pictures of the name in the recipe panel and in Inspect.
/// `EDICT_SHOTS=folder cargo test -p edict-app place_shots -- --ignored`
#[test]
#[ignore = "writes pictures for a visual check"]
fn place_shots() {
    let Some(out) = std::env::var_os("EDICT_SHOTS").map(PathBuf::from) else { return };
    let window = software_window(1280, 800);
    let dir = tempfile::tempdir().unwrap();
    let dirs = Dirs { config: dir.path().join("config"), data: dir.path().join("data") };
    let ui = AppWindow::new().unwrap();
    let app = install(&ui, Vec::new(), Some(dirs)).unwrap();
    ui.show().unwrap();
    let names = [
        ("short", "IMG_0042.jpg"),
        (
            "long",
            "Summer holiday in Portugal with the whole family - beach day at Praia da Marinha (original export, full resolution) 0042.jpg",
        ),
        ("wide", "千と千尋の神隠し 👨‍👩‍👧‍👦 cafe\u{301} Лето.mkv"),
        ("rtl", "חופשה 1.jpg"),
    ];
    for (what, name) in names {
        ui.global::<Files>().invoke_clear();
        let folder = dir.path().join(what);
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join(name), "x").unwrap();
        app.ctx.add_paths(vec![folder]);
        select_step(&app, if what == "long" { "index = 70" } else { "index = 3" });
        for (theme, mode) in [("light", 1), ("dark", 2)] {
            ui.global::<Theme>().set_mode(mode);
            for width in [640, 1280] {
                window.set_size(slint::PhysicalSize::new(width, 800));
                for (page, mode) in [("recipe", 0), ("inspect", 1)] {
                    ui.invoke_mode_changed(mode);
                    ui.set_recipe_open(mode == 0);
                    ui.set_toast("".into());
                    preview_now(&app);
                    slint::platform::update_timers_and_animations();
                    if let Some(l) = letters(&ui).get(6) {
                        let position = center(l);
                        ui.window().dispatch_event(WindowEvent::PointerMoved { position });
                    }
                    write_ppm(&window, &out.join(format!("{what}-{page}-{width}-{theme}.ppm")));
                }
            }
        }
        if what == "short" {
            ui.invoke_mode_changed(0);
            preview_now(&app);
            tab_to_the_name(&ui, &app);
            preview_now(&app);
            write_ppm(&window, &out.join("short-recipe-keyboard.ppm"));
            select_step(&app, "scope = \"ext\"\nenabled = false");
            write_ppm(&window, &out.join("short-recipe-extension-off.ppm"));
        }
    }
}
