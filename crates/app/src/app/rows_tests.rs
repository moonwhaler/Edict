//! The rows of the file list: marked names, columns, signs and buttons.

use i_slint_backend_testing::{AccessibleRole, ElementHandle, mock_elapsed_time};
use slint::platform::WindowEvent;

use super::shots::{software_window, write_ppm};
use super::tests::*;
use super::*;
use crate::PreviewRow;

pub(super) fn sized(ui: &AppWindow, w: f32, h: f32) {
    ui.window().set_size(slint::LogicalSize::new(w, h));
    ui.show().unwrap();
}

/// Adds steps written as in a recipe file.
pub(super) fn steps(app: &App, steps: &[&str]) {
    app.ctx.st.borrow_mut().recipe.steps = steps.iter().map(|s| toml::from_str(s).unwrap()).collect();
    app.ctx.edited(Change::Recipe);
    preview_now(app);
}

pub(super) fn row(ui: &AppWindow, name: &str) -> i32 {
    let rows = ui.global::<Files>().get_rows();
    rows.iter().position(|r| r.original == name).unwrap_or_else(|| panic!("no {name}")) as i32
}

fn pieces(parts: &ModelRc<DiffPart>) -> Vec<(String, i32)> {
    parts.iter().map(|p| (p.text.to_string(), p.kind)).collect()
}

fn rows_shown(ui: &AppWindow) -> Vec<ElementHandle> {
    ElementHandle::find_by_element_type_name(ui, "FileRow").collect()
}

#[test]
fn both_names_show_what_changes() {
    let (dir, ui, app) = setup();
    listed(dir.path(), &app, &["beach_party.jpg", "Notes.txt"]);
    steps(&app, &["type = \"clean\"", "type = \"insert\"\ntext = \"2026-12-26 \"\nposition = \"start\""]);
    let names = ui.global::<Names>();
    let data: PreviewRow = ui.global::<Files>().get_rows().row_data(row(&ui, "beach_party.jpg") as usize).unwrap();
    let text = |s: &str| s.to_owned();
    assert_eq!(
        pieces(&names.invoke_old_parts(data.clone(), 60)),
        [(text("beach"), 0), (text("_"), 4), (text("party.jpg"), 0)]
    );
    assert_eq!(
        pieces(&names.invoke_new_parts(data, 60)),
        [(text("2026-12-26 "), 3), (text("beach"), 0), (text(" "), 3), (text("party.jpg"), 0)]
    );
}

/// The names are compared for the rows on screen only.
#[test]
fn a_long_list_compares_only_what_it_shows() {
    let (dir, ui, app) = setup();
    sized(&ui, 1280.0, 800.0);
    let names: Vec<String> = (0..1500).map(|i| format!("IMG_{i:04}.jpg")).collect();
    listed(dir.path(), &app, &names.iter().map(String::as_str).collect::<Vec<_>>());
    steps(&app, &["type = \"case\"\nmode = \"title\""]);
    let asked = Rc::new(std::cell::Cell::new(0));
    let count = asked.clone();
    ui.global::<Names>().on_new_parts(move |_, _| {
        count.set(count.get() + 1);
        ModelRc::default()
    });
    app.ctx.changed(true);
    preview_now(&app);
    steps(&app, &["type = \"case\"\nmode = \"upper\"", "type = \"number\""]);
    assert!(!rows_shown(&ui).is_empty());
    assert!((1..200).contains(&asked.get()), "{}", asked.get());
}

/// The header stands over the names, whatever the window's size.
#[test]
fn the_header_is_in_line_with_the_names() {
    let (dir, ui, app) = setup();
    listed(dir.path(), &app, &["IMG_1.jpg", "IMG_2.jpg"]);
    steps(&app, &["type = \"case\"\nmode = \"lower\""]);
    ui.set_recipe_open(false);
    for width in [640.0, 960.0, 1280.0, 1920.0] {
        sized(&ui, width, 700.0);
        let x = |label: &str| {
            let found = ElementHandle::find_by_accessible_label(&ui, label).next();
            found.unwrap_or_else(|| panic!("no {label} at {width}")).absolute_position().x
        };
        assert!((x("Current name") - x("IMG_1.jpg")).abs() < 0.5, "{width}");
        assert!((x("New name") - x("img_1.jpg")).abs() < 0.5, "{width}");
    }
}

/// The buttons take no room from the new name until they show.
#[test]
fn a_new_name_has_the_whole_column() {
    let (dir, ui, app) = setup();
    listed(dir.path(), &app, &["IMG_1.jpg"]);
    steps(&app, &["type = \"case\"\nmode = \"lower\""]);
    sized(&ui, 1280.0, 800.0);
    let right = |e: &ElementHandle| e.absolute_position().x + e.size().width;
    let name = ElementHandle::find_by_accessible_label(&ui, "img_1.jpg").next().expect("the new name");
    assert!(right(&rows_shown(&ui)[0]) - right(&name) < 14.0, "{} {}", right(&name), right(&rows_shown(&ui)[0]));
}

#[test]
fn a_row_is_read_out_with_its_new_name_and_its_state() {
    let (dir, ui, app) = setup();
    sized(&ui, 1280.0, 800.0);
    listed(dir.path(), &app, &["A.txt", "b.txt", "C.txt", "D.txt", "E.txt"]);
    ui.global::<Files>().invoke_toggle_exclude(row(&ui, "C.txt"));
    steps(&app, &["type = \"case\"\nmode = \"lower\""]);
    ui.global::<Names>().invoke_typed(row(&ui, "D.txt"), "other.txt".into());
    ui.global::<Names>().invoke_typed(row(&ui, "E.txt"), "x".repeat(300).into());
    preview_now(&app);
    let labels: Vec<String> =
        rows_shown(&ui).iter().map(|r| r.accessible_label().unwrap_or_default().to_string()).collect();
    assert_eq!(
        labels[..4],
        ["A.txt, new name: a.txt", "b.txt, unchanged", "C.txt, left out", "D.txt, new name: other.txt, by hand"]
    );
    assert!(labels[4].starts_with("E.txt, problem: "), "{}", labels[4]);
    assert!(rows_shown(&ui).iter().all(|r| r.accessible_role() == Some(AccessibleRole::ListItem)));
}

/// Photos with typical names, and names in other scripts.
const NAMES: [&str; 13] = [
    "IMG_0042.jpg",
    "IMG_0043 (1).jpg",
    "Café_crème_à_Paris [HD].JPG",
    "Copy of holiday__photo.jpg",
    "Летний_отпуск_в_Португалии.jpg",
    "千と千尋の神隠し_完全版 [1080p].mkv",
    "Summer holiday in Portugal with the whole family - beach day at Praia da Marinha (original).jpg",
    "already fine.txt",
    "left_out.txt",
    "typed_by_hand.txt",
    "track_01.mp3",
    "track_02.mp3",
    "חופשה_בקיץ.jpg",
];

/// `EDICT_SHOTS=folder cargo test -p edict-app rows_screenshots -- --ignored`
#[test]
#[ignore = "writes screenshots for a visual check"]
fn rows_screenshots() {
    let Some(out) = std::env::var_os("EDICT_SHOTS").map(PathBuf::from) else { return };
    let window = software_window(1280, 800);
    let dir = tempfile::tempdir().unwrap();
    let ui = AppWindow::new().unwrap();
    let app = install(&ui, Vec::new(), Some(run_tests::dirs(dir.path()))).unwrap();
    ui.show().unwrap();
    let tour = |name: &str| {
        for (theme, mode) in [("light", 1), ("dark", 2)] {
            ui.global::<Theme>().set_mode(mode);
            for (w, h) in [(640, 480), (960, 640), (1280, 800), (1920, 1080)] {
                window.set_size(slint::PhysicalSize::new(w, h));
                mock_elapsed_time(Duration::from_millis(50));
                write_ppm(&window, &out.join(format!("rows-{name}-{theme}-{w}.ppm")));
            }
        }
    };
    listed(dir.path(), &app, &NAMES);
    ui.set_recipe_open(false);
    ui.global::<Files>().invoke_toggle_exclude(row(&ui, "left_out.txt"));
    steps(&app, &["type = \"clean\""]);
    ui.global::<Names>().invoke_typed(row(&ui, "typed_by_hand.txt"), "my own name.txt".into());
    ui.global::<Names>().invoke_typed(row(&ui, "track_02.mp3"), "track 01.mp3".into());
    preview_now(&app);
    ui.global::<Selection>().invoke_press(1, false, false);
    ui.set_toast("".into());
    tour("clean");
    let place = |row: usize| {
        let e = &rows_shown(&ui)[row];
        slint::LogicalPosition::new(e.absolute_position().x + 200.0, e.absolute_position().y + 10.0)
    };
    ui.window().dispatch_event(WindowEvent::PointerMoved { position: place(6) });
    mock_elapsed_time(Duration::from_millis(300));
    write_ppm(&window, &out.join("rows-hover-dark-1920.ppm"));
    steps(
        &app,
        &[
            "type = \"insert\"\ntext = \"2026-12-26 \"\nposition = \"start\"",
            "type = \"folders\"\nby = \"year_slash_day\"\nsource = \"modified\"",
        ],
    );
    tour("date");
    ui.global::<Theme>().set_mode(1);
    window.set_size(slint::PhysicalSize::new(1280, 800));
    ui.window().dispatch_event(WindowEvent::PointerMoved { position: place(6) });
    mock_elapsed_time(Duration::from_millis(300));
    write_ppm(&window, &out.join("rows-hover-light-1280.ppm"));
    ui.global::<Names>().invoke_start(2);
    mock_elapsed_time(Duration::from_millis(50));
    write_ppm(&window, &out.join("rows-typing-light-1280.ppm"));
    ui.global::<Names>().invoke_stop();
    let many: Vec<String> = (0..1500).map(|i| format!("DSC_{i:04}_edited.jpg")).collect();
    app.ctx.st.borrow_mut().clear_files();
    let folder = dir.path().join("many");
    std::fs::create_dir(&folder).unwrap();
    listed(&folder, &app, &many.iter().map(String::as_str).collect::<Vec<_>>());
    steps(&app, &["type = \"clean\"", "type = \"number\"\nposition = \"end\""]);
    ui.set_toast("".into());
    tour("many");
}
