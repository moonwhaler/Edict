//! The bar at the bottom: why "Rename" is off, what it leaves out, what is done.

use i_slint_backend_testing::{AccessibleLiveness, ElementHandle, mock_elapsed_time};
use slint::platform::PointerEventButton;

use super::rows_tests::{row, sized, steps};
use super::run_tests::{dirs, rename_now};
use super::shots::{software_window, write_ppm};
use super::tests::*;
use super::*;

/// A name no file can have.
fn too_long() -> SharedString {
    "x".repeat(300).into()
}

/// The texts in the bar.
fn said(ui: &AppWindow) -> Vec<String> {
    let bar = element(ui, "RenameBar");
    let within = |e: &ElementHandle| e.absolute_position().y >= bar.absolute_position().y;
    let texts = ElementHandle::find_by_element_type_name(ui, "Text").filter(within);
    texts.filter_map(|e| e.accessible_label()).map(Into::into).filter(|t: &String| t != "!").collect()
}

#[test]
fn the_bar_says_why_nothing_can_be_renamed() {
    let (dir, ui, app) = setup();
    sized(&ui, 1280.0, 800.0);
    assert_eq!(said(&ui)[0], "Add files to begin.");
    listed(dir.path(), &app, &["a.txt", "b.txt"]);
    assert_eq!(said(&ui)[0], "Add a step to give the files new names.");
    steps(&app, &["type = \"case\"\nmode = \"lower\""]);
    assert_eq!(said(&ui)[0], "All names stay as they are.");
    steps(&app, &["type = \"set\"\ntext = \"same\""]);
    assert_eq!(said(&ui)[0], "Fix the problems first, then you can rename.");
    assert!(!ui.get_can_rename());
    steps(&app, &["type = \"case\"\nmode = \"upper\""]);
    assert_eq!(said(&ui)[0], "You can undo this afterwards.");
    assert!(ui.get_can_rename());
}

/// The chips above the list count; the bar doesn't repeat them.
#[test]
fn the_bar_counts_only_what_is_left_out() {
    let (dir, ui, app) = setup();
    sized(&ui, 1280.0, 800.0);
    listed(dir.path(), &app, &["a.txt", "b.txt", "c.txt"]);
    steps(&app, &["type = \"case\"\nmode = \"upper\""]);
    ui.global::<Names>().invoke_typed(row(&ui, "c.txt"), too_long());
    preview_now(&app);
    assert_eq!(said(&ui)[0], "1 file has a problem and is left out.");
    assert!(ElementHandle::find_by_accessible_label(&ui, "Rename 2, leave out 1").next().is_some());
    ElementHandle::find_by_accessible_label(&ui, "Problems")
        .find(|e| e.absolute_position().y > 700.0)
        .expect("the line opens the fixes")
        .mock_single_click(PointerEventButton::Left);
    assert!(ui.global::<Problems>().get_open());
}

/// The bar tells it, so no message lies over the list with the same words.
#[test]
fn a_finished_rename_is_told_once() {
    let (dir, ui, app) = setup();
    sized(&ui, 1280.0, 800.0);
    listed(dir.path(), &app, &["a.txt", "b.txt"]);
    steps(&app, &["type = \"case\"\nmode = \"upper\""]);
    ui.set_toast("Added the step “Change case”".into());
    rename_now(dir.path(), &app);
    preview_now(&app);
    assert_eq!(said(&ui)[0], "2 files renamed");
    assert_eq!(ui.get_toast(), "");
    let line = ElementHandle::find_by_accessible_label(&ui, "2 files renamed").next().unwrap();
    assert_eq!(line.accessible_live_region(), Some(AccessibleLiveness::Polite));
    assert!(ElementHandle::find_by_accessible_label(&ui, "Undo").next().is_some());
}

/// Nothing in the bar is cut or pushed out, in the smallest window and in
/// every language.
#[test]
fn the_bar_fits_the_smallest_window_in_every_language() {
    let (dir, ui, app) = setup();
    sized(&ui, 640.0, 480.0);
    listed(dir.path(), &app, &["a.txt", "b.txt", "c.txt"]);
    steps(&app, &["type = \"case\"\nmode = \"upper\""]);
    ui.global::<Names>().invoke_typed(2, too_long());
    preview_now(&app);
    let fits = |when: &str| {
        for (i, (code, _)) in language::LANGUAGES.iter().enumerate() {
            ui.invoke_language_changed(i as i32 + 1);
            let line = ElementHandle::find_by_element_id(&ui, "RenameBar::message").next().expect("the line");
            assert!(line.size().width > 150.0, "{when} in {code}: {}", line.size().width);
            let buttons = ElementHandle::find_by_element_type_name(&ui, "Button");
            for b in buttons.filter(|b| b.absolute_position().y > 424.0) {
                assert!(b.absolute_position().x + b.size().width <= 625.0, "{when} in {code}");
            }
        }
        ui.invoke_language_changed(1);
    };
    fits("ready");
    rename_now(dir.path(), &app);
    preview_now(&app);
    fits("finished");
}

/// `EDICT_SHOTS=folder cargo test -p edict-app bar_screenshots -- --ignored`
#[test]
#[ignore = "writes screenshots for a visual check"]
fn bar_screenshots() {
    let Some(out) = std::env::var_os("EDICT_SHOTS").map(PathBuf::from) else { return };
    let window = software_window(1280, 800);
    let dir = tempfile::tempdir().unwrap();
    let ui = AppWindow::new().unwrap();
    let app = install(&ui, Vec::new(), Some(dirs(dir.path()))).unwrap();
    ui.show().unwrap();
    let shot = |name: &str, w: u32, h: u32| {
        window.set_size(slint::PhysicalSize::new(w, h));
        mock_elapsed_time(Duration::from_millis(50));
        write_ppm(&window, &out.join(format!("bar-{name}-{w}.ppm")));
    };
    ui.set_recipe_open(false);
    listed(dir.path(), &app, &["IMG_0042.jpg", "IMG_0043.jpg", "beach_party [HD].jpg", "notes_2.txt"]);
    ui.set_toast("".into());
    shot("no-steps", 640, 480);
    steps(&app, &["type = \"clean\""]);
    ui.global::<Names>().invoke_typed(3, too_long());
    preview_now(&app);
    ui.set_toast("".into());
    shot("left-out", 640, 480);
    rename_now(dir.path(), &app);
    preview_now(&app);
    for (theme, mode) in [("light", 1), ("dark", 2)] {
        ui.global::<Theme>().set_mode(mode);
        for (w, h) in [(640, 480), (960, 640), (1280, 800), (1920, 1080)] {
            shot(&format!("finished-{theme}"), w, h);
        }
    }
    ui.global::<Theme>().set_mode(1);
    for code in ["de", "fr", "ru", "ja"] {
        let i = language::LANGUAGES.iter().position(|(c, _)| *c == code).unwrap();
        ui.invoke_language_changed(i as i32 + 1);
        shot(&format!("finished-{code}"), 640, 480);
        app.ctx.leave_finished();
        shot(&format!("ready-{code}"), 640, 480);
        app.ctx.st.borrow_mut().finished = true;
        ui.set_finished_count(3);
    }
    ui.invoke_language_changed(1);
}
