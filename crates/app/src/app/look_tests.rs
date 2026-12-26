//! UI tests: how things look and where they are, from the smallest window to
//! a large one, in both themes and every language.

use std::time::Duration;

use i_slint_backend_testing::{AccessibleLiveness, AccessibleRole, ElementHandle, mock_elapsed_time};
use slint::Color;
use slint::platform::{Key, PointerEventButton, WindowEvent};

use super::run_tests::restart;
use super::shots::{software_window, write_ppm};
use super::tests::*;
use super::*;
use crate::{StepForm, Tip};

fn resize(ui: &AppWindow, w: f32, h: f32) {
    ui.window().set_size(slint::LogicalSize::new(w, h));
    ui.show().unwrap();
}

fn labelled(ui: &AppWindow, label: &str) -> Option<ElementHandle> {
    ElementHandle::find_by_accessible_label(ui, label).next()
}

fn hover(ui: &AppWindow, e: &ElementHandle) {
    ui.window().dispatch_event(WindowEvent::PointerMoved { position: center(e) });
    mock_elapsed_time(Duration::from_millis(10));
}

fn bottom(e: &ElementHandle) -> f32 {
    e.absolute_position().y + e.size().height
}

fn right(e: &ElementHandle) -> f32 {
    e.absolute_position().x + e.size().width
}

/// WCAG's contrast of `front` on the opaque `back`.
fn contrast(front: Color, back: Color) -> f32 {
    let luminance = |c: Color| {
        let line = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * line(c.red()) + 0.7152 * line(c.green()) + 0.0722 * line(c.blue())
    };
    let (a, b) = (luminance(front), luminance(back));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// What `tint` looks like laid over the opaque `under`.
fn over(tint: Color, under: Color) -> Color {
    let a = f32::from(tint.alpha()) / 255.0;
    let mix = |t: u8, u: u8| (f32::from(t) * a + f32::from(u) * (1.0 - a)).round() as u8;
    Color::from_rgb_u8(mix(tint.red(), under.red()), mix(tint.green(), under.green()), mix(tint.blue(), under.blue()))
}

#[test]
fn texts_and_outlines_have_enough_contrast_in_both_themes() {
    let (_dir, ui, _app) = setup();
    let t = ui.global::<Theme>();
    for (mode, name) in [(1, "light"), (2, "dark")] {
        t.set_mode(mode);
        let (bg, surface, raised) = (t.get_bg(), t.get_surface(), t.get_surface_2());
        let tinted = [over(t.get_accent_soft(), surface), over(t.get_accent_soft(), bg)];
        let alarmed = [over(t.get_danger_soft(), surface), over(t.get_danger_soft(), bg)];
        let plain = [bg, surface, raised];
        let marked =
            [t.get_added(), t.get_removed()].map(|c| [over(c, surface), over(c, raised), over(c, t.get_selected())]);
        let pairs: [(&str, Color, f32, &[Color]); 17] = [
            ("text", t.get_text(), 4.5, &plain),
            ("text on a tint", t.get_text(), 4.5, &tinted),
            ("muted text", t.get_text_muted(), 4.5, &plain),
            ("muted text on a tint", t.get_text_muted(), 4.5, &tinted),
            ("faint text", t.get_text_faint(), 4.5, &plain),
            ("faint text on a selected row", t.get_text_faint(), 4.5, &[t.get_selected()]),
            ("text on a selected row", t.get_text(), 4.5, &[t.get_selected()]),
            ("a problem on a selected row", t.get_danger(), 4.5, &[t.get_selected()]),
            ("an added part", t.get_text(), 4.5, &marked[0]),
            ("a removed part", t.get_removed_text(), 4.5, &marked[1]),
            ("accent text", t.get_accent_text(), 4.5, &plain),
            ("accent text on its tint", t.get_accent_text(), 4.5, &tinted),
            ("danger", t.get_danger(), 4.5, &plain),
            ("danger on its tint", t.get_danger(), 4.5, &alarmed),
            ("warning", t.get_warning(), 4.5, &plain),
            ("ok", t.get_ok(), 4.5, &plain),
            ("outlines of fields", t.get_field_border(), 3.0, &plain),
        ];
        for (what, front, least, backs) in pairs {
            for back in backs {
                let got = contrast(front, *back);
                assert!(got >= least, "{name}: {what} has {got:.2} on {back:?}, needs {least}");
            }
        }
        assert!(contrast(t.get_on_accent(), t.get_accent()) >= 4.5, "{name}: the Rename button");
        assert!(contrast(t.get_inverse_text(), t.get_inverse_bg()) >= 4.5, "{name}: toasts");
    }
}

/// Nothing at the top is pushed out of the window or under its neighbour,
/// whatever the language: what has no room is in the menu.
#[test]
fn the_top_bar_fits_every_window_in_every_language() {
    let (dir, ui, app) = setup();
    listed(dir.path(), &app, &["a.txt"]);
    for _ in 0..10 {
        ui.global::<Library>().invoke_add_step("case".into());
    }
    for (i, (code, _)) in language::LANGUAGES.iter().enumerate() {
        ui.invoke_language_changed(i as i32 + 1);
        for width in [640.0, 700.0, 760.0, 820.0, 899.0, 900.0, 960.0, 1040.0, 1120.0, 1200.0, 1280.0] {
            resize(&ui, width, 600.0);
            let mut bar: Vec<ElementHandle> = ["Segmented", "Button", "DotsButton", "Toggle"]
                .iter()
                .flat_map(|t| ElementHandle::find_by_element_type_name(&ui, t))
                .filter(|e| bottom(e) <= 52.0)
                .collect();
            bar.sort_by(|a, b| a.absolute_position().x.total_cmp(&b.absolute_position().x));
            assert!(bar.len() >= 4, "{code} at {width}");
            assert!(right(bar.last().unwrap()) <= width - 15.0, "{code} at {width}: out of the window");
            for two in bar.windows(2) {
                let label = |e: &ElementHandle| e.accessible_label().unwrap_or_default();
                assert!(
                    right(&two[0]) <= two[1].absolute_position().x + 0.5,
                    "{code} at {width}: {} is under {}",
                    label(&two[0]),
                    label(&two[1])
                );
            }
        }
    }
    ui.invoke_language_changed(1);
}

#[test]
fn the_smallest_window_has_the_rarer_actions_in_a_menu() {
    let (dir, ui, app) = setup();
    listed(dir.path(), &app, &["a.txt"]);
    resize(&ui, 640.0, 480.0);
    let pick = |label: &str| {
        labelled(&ui, "More").expect("the menu").mock_single_click(PointerEventButton::Left);
        mock_elapsed_time(Duration::from_millis(50));
        labelled(&ui, label).unwrap_or_else(|| panic!("no {label}")).mock_single_click(PointerEventButton::Left);
        mock_elapsed_time(Duration::from_millis(50));
    };
    pick("Include subfolders");
    assert!(ui.global::<Files>().get_recursive());
    pick("Settings");
    assert!(ui.get_settings_open());
    ui.invoke_close_settings();
    pick("History");
    assert!(ui.get_history_open());
    ui.invoke_close_history();
    pick("Commands  Ctrl+K");
    assert!(ui.global::<Palette>().get_open());
    ui.global::<Palette>().set_open(false);
    pick("Clear the file list");
    assert!(app.ctx.st.borrow().inputs().paths.is_empty());
}

#[test]
fn an_empty_narrow_window_shows_how_to_start() {
    let (dir, ui, app) = setup();
    resize(&ui, 640.0, 480.0);
    assert!(!ui.get_recipe_open(), "the panel would cover the start page");
    // With something to show, the panel is as it was left.
    listed(dir.path(), &app, &["a.txt"]);
    let (ui, _app) = restart(dir.path(), &app);
    assert!(ui.get_recipe_open());
}

/// Messages lie over the list, clear of the steps, and stay while the
/// pointer or the focus is on them.
#[test]
fn toasts_leave_the_settings_free_and_wait_for_the_reader() {
    let (dir, ui, app) = setup();
    listed(dir.path(), &app, &["a.txt"]);
    resize(&ui, 1280.0, 800.0);
    app.ctx.toast_with("Added the step “Number”".into(), ToastAction::UndoEdit);
    mock_elapsed_time(Duration::from_millis(10));
    let toast = element(&ui, "Toast");
    assert!(right(&toast) <= element(&ui, "RecipePanel").absolute_position().x, "over the steps");
    let spoken = labelled(&ui, "Added the step “Number”").expect("the message");
    assert_eq!(spoken.accessible_live_region(), Some(AccessibleLiveness::Polite));

    hover(&ui, &labelled(&ui, "Dismiss").expect("the close button"));
    mock_elapsed_time(Duration::from_secs(20));
    assert_ne!(ui.get_toast(), "", "the pointer is on it");
    ui.window().dispatch_event(WindowEvent::PointerMoved { position: slint::LogicalPosition::new(5.0, 300.0) });
    mock_elapsed_time(Duration::from_secs(5));
    assert_ne!(ui.get_toast(), "", "the time starts over");
    mock_elapsed_time(Duration::from_secs(4));
    assert_eq!(ui.get_toast(), "");

    app.ctx.toast("Next".into());
    mock_elapsed_time(Duration::from_secs(9));
    assert_eq!(ui.get_toast(), "", "untouched, it goes away");
}

#[test]
fn a_long_toast_stays_inside_a_small_window() {
    let (_dir, ui, app) = setup();
    resize(&ui, 640.0, 480.0);
    app.ctx.toast_with("word ".repeat(60).into(), ToastAction::UndoRun);
    mock_elapsed_time(Duration::from_millis(10));
    let toast = element(&ui, "Toast");
    assert!(toast.absolute_position().x >= 0.0 && right(&toast) <= 640.0, "{:?}", toast.size());
    assert!(toast.size().height > 60.0, "it wraps");
    assert!(right(&labelled(&ui, "Dismiss").unwrap()) <= right(&toast));
}

/// With several pins in a small window, the page scrolls instead of growing
/// over the bar below it.
#[test]
fn inspect_never_covers_the_bottom_bar() {
    let (dir, ui, app) = setup();
    listed(dir.path(), &app, &["a1.txt", "a2.txt", "a3.txt", "a4.txt"]);
    ui.global::<Library>().invoke_add_step("case".into());
    resize(&ui, 760.0, 560.0);
    ui.invoke_mode_changed(1);
    ui.set_mode(1);
    preview_now(&app);
    for name in ["a1", "a2", "a3", "a4"] {
        ui.global::<Inspect>().invoke_search(name.into());
        ui.global::<Inspect>().invoke_pick(0);
        ui.global::<Inspect>().invoke_pin();
    }
    for (w, h) in [(760.0, 560.0), (640.0, 480.0), (1000.0, 480.0), (1280.0, 800.0)] {
        resize(&ui, w, h);
        let settings = element(&ui, "Inspector");
        assert!(bottom(&settings) <= h - 56.0 + 0.5, "{w}x{h}: {}", bottom(&settings));
        assert!(settings.size().height >= 120.0, "{w}x{h}: {}", settings.size().height);
    }
}

#[test]
fn controls_without_a_visible_name_show_it_as_a_hint() {
    let (_dir, ui, _app) = setup();
    let tip = || ui.global::<Tip>().get_text();
    resize(&ui, 800.0, 600.0);
    hover(&ui, &labelled(&ui, "Add folder…").unwrap());
    assert_eq!(tip(), "Add folder…");
    ui.window().dispatch_event(WindowEvent::PointerMoved { position: slint::LogicalPosition::new(5.0, 300.0) });
    assert_eq!(tip(), "");
    // A name that can be read needs no hint.
    resize(&ui, 1280.0, 800.0);
    hover(&ui, &labelled(&ui, "Settings").unwrap());
    assert_eq!(tip(), "");
    // Tab shows it too; pressing the control takes it away.
    resize(&ui, 800.0, 600.0);
    ui.window().dispatch_event(WindowEvent::PointerMoved { position: slint::LogicalPosition::new(5.0, 300.0) });
    for _ in 0..40 {
        if tip() == "Add folder…" {
            return;
        }
        key(&ui, &SharedString::from(Key::Tab));
        mock_elapsed_time(Duration::from_millis(10));
    }
    panic!("Tab never showed the hint");
}

/// A search in a dropdown leaves a list as high as what it found.
#[test]
fn a_searched_dropdown_shrinks_to_its_matches() {
    let (_dir, ui, _app) = setup();
    resize(&ui, 1280.0, 800.0);
    let select = ElementHandle::find_by_element_type_name(&ui, "Select")
        .find(|s| s.absolute_position().y < 200.0)
        .expect("recipe chooser");
    press_release(&ui, center(&select));
    mock_elapsed_time(Duration::from_millis(50));
    let list = || {
        ElementHandle::find_by_element_type_name(&ui, "KeyList")
            .find(|e| e.accessible_label().as_deref() == Some("Saved recipes"))
            .expect("the open list")
            .size()
            .height
    };
    assert!(list() > 200.0, "{}", list());
    for ch in "photo".chars() {
        key(&ui, &ch.to_string());
    }
    assert!((30.0..=90.0).contains(&list()), "{}", list());
}

/// What folds out says whether it is open, and the chosen command is
/// marked for screen readers.
#[test]
fn screen_readers_hear_what_is_open_and_chosen() {
    let (_dir, ui, _app) = setup();
    resize(&ui, 1280.0, 1000.0);
    ui.global::<Library>().invoke_add_step("number".into());
    let expanded = |label: &str| labelled(&ui, label).unwrap_or_else(|| panic!("no {label}")).accessible_expanded();
    assert_eq!(expanded("More settings"), Some(false));
    labelled(&ui, "More settings").unwrap().mock_single_click(PointerEventButton::Left);
    assert_eq!(expanded("Fewer settings"), Some(true));
    assert_eq!(expanded("Recipe settings"), Some(false));

    ui.global::<Palette>().invoke_search("add".into());
    ui.global::<Palette>().set_open(true);
    mock_elapsed_time(Duration::from_millis(50));
    let chosen = || {
        ElementHandle::find_by_element_type_name(&ui, "Pressable")
            .filter(|e| e.accessible_role() == Some(AccessibleRole::ListItem))
            .filter(|e| e.accessible_item_selected() == Some(true))
            .filter_map(|e| e.accessible_label())
            .collect::<Vec<_>>()
    };
    chosen();
    mock_elapsed_time(Duration::from_millis(50));
    let first = chosen();
    key(&ui, &SharedString::from(Key::DownArrow));
    let second = chosen();
    assert!(first.len() == 1 && second.len() == 1 && first != second, "{first:?}, {second:?}");
    let spoken = ElementHandle::find_by_element_type_name(&ui, "Spoken").next().expect("the spoken line");
    assert_eq!(spoken.accessible_label().as_deref(), Some(second[0].as_str()));
}

/// The settings of a step are the lower part of its card, and its texts
/// stay clear of the card's edges at every density.
#[test]
fn a_step_and_its_settings_are_one_card() {
    let (_dir, ui, _app) = setup();
    resize(&ui, 1280.0, 900.0);
    ui.global::<Library>().invoke_add_step("clean".into());
    for density in 0..3 {
        ui.invoke_density_changed(density);
        let card = element(&ui, "StepCardView");
        let editor = element(&ui, "StepEditor");
        assert!((editor.absolute_position().x - card.absolute_position().x - 12.0).abs() < 1.0);
        assert!((editor.size().width + 24.0 - card.size().width).abs() < 1.0, "as wide as the card");
        let (mut above, mut below) = (f32::MAX, f32::MAX);
        card.visit_descendants(|e| {
            if e.type_name().as_deref() == Some("Text") && e.size().height > 0.0 {
                above = above.min(e.absolute_position().y - card.absolute_position().y);
                below = below.min(bottom(&card) - bottom(&e));
            }
            std::ops::ControlFlow::<()>::Continue(())
        });
        assert!(above >= 4.0 && (above - below).abs() <= 2.0, "density {density}: {above} above, {below} below");
    }
}

/// On a large window the recipe panel keeps to a readable width, and
/// dragging its divider goes on from there without a jump.
#[test]
fn the_recipe_panel_does_not_sprawl() {
    let (_dir, ui, _app) = setup();
    resize(&ui, 1920.0, 1080.0);
    let width = || element(&ui, "RecipePanel").size().width;
    assert!((width() - 520.0).abs() < 1.0, "{}", width());
    let c = center(&element(&ui, "Splitter"));
    let to = slint::LogicalPosition::new(c.x - 100.0, c.y);
    element(&ui, "Splitter").mock_drag(to, PointerEventButton::Left);
    assert!((width() - 620.0).abs() < 3.0, "{}", width());
}

#[test]
fn chips_for_nothing_are_not_shown() {
    let (dir, ui, app) = setup();
    resize(&ui, 1280.0, 800.0);
    assert!(labelled(&ui, "All").is_none(), "nothing to narrow in an empty window");
    listed(dir.path(), &app, &["a.txt"]);
    assert!(labelled(&ui, "Unchanged").is_some());
    assert!(labelled(&ui, "Problems").is_none());
    // The chosen one stays, so the list can always be widened again.
    ui.global::<Files>().invoke_filter_changed(2);
    assert!(labelled(&ui, "Problems").is_some());
}

#[test]
fn the_result_line_says_which_file_it_is_about() {
    let (dir, ui, app) = setup();
    resize(&ui, 1280.0, 800.0);
    listed(dir.path(), &app, &["a.txt", "b.txt"]);
    ui.global::<Library>().invoke_add_step("number".into());
    ui.global::<StepForm>().set_result_state(1);
    assert!(labelled(&ui, "Example: first file").is_some());
    ui.global::<Selection>().invoke_press(1, false, false);
    ui.global::<StepForm>().set_result_state(1);
    assert!(labelled(&ui, "For the selected file").is_some());
}

/// The pages in many sizes, both themes and four languages, as pictures.
/// `EDICT_SHOTS=folder cargo test -p edict-app look_screenshots -- --ignored`
#[test]
#[ignore = "writes screenshots"]
fn look_screenshots() {
    let Some(out) = std::env::var_os("EDICT_SHOTS").map(PathBuf::from) else { return };
    let window = software_window(1280, 800);
    let dir = tempfile::tempdir().unwrap();
    let dirs = Dirs { config: dir.path().join("config"), data: dir.path().join("data") };
    let ui = AppWindow::new().unwrap();
    let app = install(&ui, Vec::new(), Some(dirs)).unwrap();
    ui.show().unwrap();
    let sizes = [(640, 480), (800, 600), (1280, 800), (1920, 1080)];
    let tour = |name: &str| {
        let shot = |view: &str, (w, h): (u32, u32)| {
            window.set_size(slint::PhysicalSize::new(w, h));
            mock_elapsed_time(Duration::from_millis(50));
            write_ppm(&window, &out.join(format!("{name}-{view}-{w}.ppm")));
        };
        for (theme, mode) in [("light", 1), ("dark", 2)] {
            ui.global::<Theme>().set_mode(mode);
            for size in sizes {
                shot(theme, size);
            }
        }
        ui.global::<Theme>().set_mode(1);
        for code in ["de", "fr", "ru", "ja"] {
            let i = language::LANGUAGES.iter().position(|(c, _)| *c == code).unwrap();
            ui.invoke_language_changed(i as i32 + 1);
            shot(code, sizes[0]);
            shot(code, sizes[2]);
        }
        ui.invoke_language_changed(1);
    };
    tour("empty");
    ui.set_toast("".into());

    let names = [
        "a very long file name that keeps going and going so that the column cuts it.txt",
        "IMG_0042.jpg",
        "IMG_0043 (1).jpg",
        "holiday__photo [HD].JPG",
        "notes.txt",
        "track 1.mp3",
    ];
    listed(dir.path(), &app, &names);
    for kind in ["clean", "number"] {
        ui.global::<Library>().invoke_add_step(kind.into());
    }
    preview_now(&app);
    ui.set_toast("Added the step “Number”".into());
    ui.set_toast_action(ToastAction::UndoEdit);
    tour("rename");
    ui.set_recipe_open(true);
    ui.set_toast("".into());
    tour("recipe");
    ui.set_recipe_open(false);
    ui.invoke_mode_changed(1);
    ui.set_mode(1);
    preview_now(&app);
    for file in ["0042", "0043", "notes"] {
        ui.global::<Inspect>().invoke_search(file.into());
        ui.global::<Inspect>().invoke_pick(0);
        ui.global::<Inspect>().invoke_pin();
    }
    preview_now(&app);
    tour("inspect");
    ui.set_mode(0);
    ui.invoke_mode_changed(0);
    ui.global::<Library>().invoke_add_step("set".into());
    ui.global::<Fields>().invoke_edited("text".into(), "same".into());
    ui.global::<CurrentRecipe>().invoke_toggle_step(0, false);
    preview_now(&app);
    tour("problems");
    ui.global::<Problems>().set_open(true);
    tour("fixes");
}
