//! What the window suggests: goals, patterns, an example, and Inspect.

use i_slint_backend_testing::{ElementHandle, mock_elapsed_time};
use slint::platform::{Key, PointerEventButton};

use super::rows_tests::{row, sized, steps};
use super::run_tests::{dirs, rename_now, restart};
use super::shots::{software_window, write_ppm};
use super::tests::*;
use super::*;
use crate::SelectionAction;

fn labelled(ui: &AppWindow, label: &str) -> Option<ElementHandle> {
    ElementHandle::find_by_accessible_label(ui, label).next()
}

fn click(ui: &AppWindow, label: &str) {
    labelled(ui, label).unwrap_or_else(|| panic!("no {label}")).mock_single_click(PointerEventButton::Left);
    mock_elapsed_time(Duration::from_millis(50));
}

const PHOTOS: [&str; 4] = ["IMG_0042.jpg", "IMG_0043 (1).jpg", "holiday_photo.JPG", "beach_party_night.jpg"];

/// Goals and patterns share one line, whatever the window and the language,
/// and what has no room is in its menu.
#[test]
fn suggestions_take_one_line_and_cut_nothing() {
    let (dir, ui, app) = setup();
    listed(dir.path(), &app, &PHOTOS);
    ui.set_recipe_open(false);
    for (i, (code, _)) in language::LANGUAGES.iter().enumerate() {
        ui.invoke_language_changed(i as i32 + 1);
        for width in [640.0, 960.0, 1280.0, 1920.0] {
            sized(&ui, width, 700.0);
            let strips: Vec<ElementHandle> = ElementHandle::find_by_element_type_name(&ui, "Strip").collect();
            assert_eq!(strips.len(), 1, "{code} at {width}");
            let (left, right) =
                (strips[0].absolute_position().x, strips[0].absolute_position().x + strips[0].size().width);
            let y = strips[0].absolute_position().y;
            let mut buttons: Vec<ElementHandle> = ["Button", "DotsButton"]
                .iter()
                .flat_map(|t| ElementHandle::find_by_element_type_name(&ui, t))
                .filter(|b| (y..y + 40.0).contains(&b.absolute_position().y) && b.absolute_position().x < right)
                .collect();
            buttons.sort_by(|a, b| a.absolute_position().x.total_cmp(&b.absolute_position().x));
            assert!(buttons.len() >= 3, "{code} at {width}: {}", buttons.len());
            for two in buttons.windows(2) {
                let end = two[0].absolute_position().x + two[0].size().width;
                assert!(
                    end <= two[1].absolute_position().x + 0.5,
                    "{code} at {width}: {:?}",
                    two[1].accessible_label()
                );
            }
            let last = buttons.last().unwrap();
            assert!(
                buttons[0].absolute_position().x >= left && last.absolute_position().x + last.size().width <= right
            );
        }
    }
    ui.invoke_language_changed(1);
    sized(&ui, 640.0, 480.0);
    assert!(labelled(&ui, "Put the date in front").is_none(), "no room for it here");
    let strip = element(&ui, "Strip").absolute_position().y;
    ElementHandle::find_by_accessible_label(&ui, "More")
        .find(|e| e.absolute_position().y > strip)
        .expect("the menu")
        .mock_single_click(PointerEventButton::Left);
    mock_elapsed_time(Duration::from_millis(50));
    click(&ui, "Put the date in front");
    assert_eq!(ui.global::<CurrentRecipe>().get_steps().row_data(0).unwrap().kind, "date");
}

/// The menu's first row has the focus as soon as it opens, and Esc gives it
/// back.
#[test]
fn the_menu_of_suggestions_works_by_keyboard() {
    let (dir, ui, app) = setup();
    listed(dir.path(), &app, &PHOTOS);
    ui.set_recipe_open(false);
    sized(&ui, 640.0, 480.0);
    keyboard::tab_to(&ui, "More");
    // The first one is the top bar's.
    keyboard::tab_to(&ui, "More");
    keyboard::press(&ui, Key::Return);
    keyboard::settle();
    let first = ui.global::<Goals>().get_ideas().row_data(0).unwrap().text;
    assert_eq!(keyboard::focus(&ui), first.as_str());
    keyboard::press(&ui, Key::Escape);
    keyboard::settle();
    assert_eq!(keyboard::focus(&ui), "More");
    keyboard::press(&ui, Key::Return);
    keyboard::settle();
    keyboard::tab_to(&ui, "Put the date in front");
    keyboard::press(&ui, Key::Return);
    assert_eq!(ui.global::<CurrentRecipe>().get_steps().row_data(0).unwrap().kind, "date");
}

#[test]
fn closing_the_suggestions_closes_all_of_them() {
    let (dir, ui, app) = setup();
    sized(&ui, 1280.0, 800.0);
    listed(dir.path(), &app, &PHOTOS);
    assert!(labelled(&ui, "Show Edict one example…").is_some());
    click(&ui, "Hide the suggestions");
    assert!(ElementHandle::find_by_element_type_name(&ui, "Strip").next().is_none());
}

/// The bar for several files takes the place of the chips: the list stays
/// where it is.
#[test]
fn selecting_files_does_not_move_the_list() {
    let (dir, ui, app) = setup();
    ui.set_recipe_open(false);
    listed(dir.path(), &app, &PHOTOS);
    for width in [640.0, 960.0, 1280.0, 1920.0] {
        sized(&ui, width, 700.0);
        let top = || labelled(&ui, "Current name").unwrap().absolute_position().y;
        let before = top();
        ui.global::<Selection>().invoke_press(0, false, false);
        ui.global::<Selection>().invoke_press(2, true, false);
        assert!(labelled(&ui, "Leave out").is_some(), "{width}");
        assert_eq!(top(), before, "{width}");
        ui.global::<Selection>().invoke_act(SelectionAction::Clear);
    }
}

#[test]
fn the_empty_recipe_offers_to_learn_from_an_example() {
    let (dir, ui, app) = setup();
    sized(&ui, 1280.0, 800.0);
    listed(dir.path(), &app, &PHOTOS);
    let ways = || {
        let named = ElementHandle::find_by_accessible_label(&ui, "Show Edict one example…");
        named.filter_map(|e| e.type_name()).filter(|t| t == "Button" || t == "ExampleEntry").count()
    };
    assert_eq!(ways(), 2, "above the list and in the recipe");
    click(&ui, "Show Edict one example…");
    let example = ui.global::<Example>();
    assert!(example.get_open());
    assert_eq!(example.get_wanted(), example.get_original());
    example.set_open(false);
    steps(&app, &["type = \"clean\""]);
    assert_eq!(ways(), 0);
    assert!(labelled(&ui, "…or rename by example").is_some());
}

/// Waits for the proposals, which are worked out beside the UI thread.
fn proposals(ui: &AppWindow, app: &App) -> usize {
    let question = app.ctx.example_question().expect("a question");
    let answer = by_example::answer(&question, &AtomicBool::new(false)).expect("an answer");
    app.ctx.example_show(answer);
    ui.global::<Example>().get_proposals().row_count()
}

/// Typing one name by hand leads on to naming the others like it.
#[test]
fn a_name_typed_by_hand_can_be_the_example() {
    let (dir, ui, app) = setup();
    sized(&ui, 1280.0, 800.0);
    listed(dir.path(), &app, &["IMG_0042.jpg", "IMG_0043.jpg", "IMG_0044.jpg"]);
    ui.global::<Names>().invoke_typed(row(&ui, "IMG_0043.jpg"), "Holiday 0043.jpg".into());
    preview_now(&app);
    assert_eq!(ui.get_toast(), "Name the others like this?");
    click(&ui, "Show how");
    let example = ui.global::<Example>();
    assert!(example.get_open());
    assert_eq!((example.get_original(), example.get_wanted()), ("IMG_0043.jpg".into(), "Holiday 0043.jpg".into()));
    assert!(proposals(&ui, &app) > 0);
    example.invoke_use(0);
    preview_now(&app);
    let rows = ui.global::<Files>().get_rows();
    let names: Vec<(String, bool)> = rows.iter().map(|r| (r.target.into(), r.manual)).collect();
    let named = |n: &str| (n.to_owned(), false);
    assert_eq!(names, [named("Holiday 0042.jpg"), named("Holiday 0043.jpg"), named("Holiday 0044.jpg")]);

    ui.invoke_undo_edit();
    preview_now(&app);
    let back = ui.global::<Files>().get_rows().row_data(row(&ui, "IMG_0043.jpg") as usize).unwrap();
    assert!(back.manual && ui.global::<CurrentRecipe>().get_steps().row_count() == 0, "one undo takes all of it back");
}

#[test]
fn a_typed_name_is_no_example_where_it_can_not_be_one() {
    let (dir, ui, app) = setup();
    listed(dir.path(), &app, &["a.txt", "b.txt", "c.txt"]);
    let names = ui.global::<Names>();
    names.invoke_typed(0, "a.txt".into());
    assert_eq!(ui.get_toast(), "", "the name it has");
    names.invoke_reset(0);
    names.invoke_typed(0, "one.txt".into());
    assert_ne!(ui.get_toast(), "");
    ui.invoke_toast_dismiss();
    names.invoke_typed(1, "two.txt".into());
    assert_eq!(ui.get_toast(), "", "asked once");

    names.invoke_reset(0);
    names.invoke_reset(1);
    steps(&app, &["type = \"number\""]);
    ui.invoke_toast_dismiss();
    names.invoke_typed(0, "one.txt".into());
    assert_eq!(ui.get_toast(), "", "beside steps it is an exception");
}

/// The hint about Inspect waits for something to look at, and comes once.
#[test]
fn inspect_is_pointed_out_when_there_are_steps_to_follow() {
    const HINT: &str = "Double-click a file to see what each step does to its name.";
    let (dir, ui, app) = setup();
    assert_eq!(ui.get_toast(), "", "nothing in an empty window");
    listed(dir.path(), &app, &["a.txt", "b.txt"]);
    assert_eq!(ui.get_toast(), "", "no step yet");
    ui.set_toast("Something else".into());
    steps(&app, &["type = \"number\""]);
    assert_eq!(ui.get_toast(), "Something else", "another message goes first");
    ui.invoke_toast_dismiss();
    app.ctx.changed(false);
    preview_now(&app);
    assert_eq!(ui.get_toast(), HINT);
    ui.invoke_toast_dismiss();
    app.ctx.changed(false);
    preview_now(&app);
    assert_eq!(ui.get_toast(), "");
    let (ui, _app) = restart(dir.path(), &app);
    assert_eq!(ui.get_toast(), "", "not again after a restart");
}

/// `EDICT_SHOTS=folder cargo test -p edict-app suggestion_screenshots -- --ignored`
#[test]
#[ignore = "writes screenshots for a visual check"]
fn suggestion_screenshots() {
    let Some(out) = std::env::var_os("EDICT_SHOTS").map(PathBuf::from) else { return };
    let window = software_window(1280, 800);
    let dir = tempfile::tempdir().unwrap();
    let ui = AppWindow::new().unwrap();
    let app = install(&ui, Vec::new(), Some(dirs(dir.path()))).unwrap();
    ui.show().unwrap();
    let sizes = [(640, 480), (960, 640), (1280, 800), (1920, 1080)];
    let shot = |name: &str, (w, h): (u32, u32)| {
        window.set_size(slint::PhysicalSize::new(w, h));
        mock_elapsed_time(Duration::from_millis(50));
        write_ppm(&window, &out.join(format!("ideas-{name}-{w}.ppm")));
    };
    let tour = |name: &str| {
        for (theme, mode) in [("light", 1), ("dark", 2)] {
            ui.global::<Theme>().set_mode(mode);
            sizes.iter().for_each(|size| shot(&format!("{name}-{theme}"), *size));
        }
        ui.global::<Theme>().set_mode(1);
        for code in ["de", "ru", "ja"] {
            let i = language::LANGUAGES.iter().position(|(c, _)| *c == code).unwrap();
            ui.invoke_language_changed(i as i32 + 1);
            shot(&format!("{name}-{code}"), sizes[0]);
            shot(&format!("{name}-{code}"), sizes[2]);
        }
        ui.invoke_language_changed(1);
    };
    ui.set_recipe_open(false);
    listed(dir.path(), &app, &PHOTOS);
    tour("start");
    shot("menu", sizes[0]);
    let strip = element(&ui, "Strip").absolute_position().y;
    let more = ElementHandle::find_by_accessible_label(&ui, "More").find(|e| e.absolute_position().y > strip).unwrap();
    more.mock_single_click(PointerEventButton::Left);
    mock_elapsed_time(Duration::from_millis(50));
    shot("menu", sizes[0]);
    key(&ui, &SharedString::from(Key::Escape));
    ui.global::<Selection>().invoke_press(0, false, false);
    ui.global::<Selection>().invoke_press(2, true, false);
    tour("selection");
    ui.global::<Selection>().invoke_act(SelectionAction::Clear);
    ui.global::<Names>().invoke_typed(0, "Portugal 01.jpg".into());
    preview_now(&app);
    shot("typed", sizes[2]);
    ui.invoke_follow_example();
    proposals(&ui, &app);
    shot("example", sizes[2]);
    ui.global::<Example>().invoke_use(0);
    preview_now(&app);
    ui.set_toast("".into());
    shot("used", sizes[2]);
    rename_now(dir.path(), &app);
    preview_now(&app);
    shot("done", sizes[2]);
}
