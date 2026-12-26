//! The app worked by keyboard alone: everything that can be clicked is
//! reached with Tab, shows the focus ring and does its work on Enter or Space.

use i_slint_backend_testing::{AccessibleRole, ElementHandle, ElementQuery, mock_elapsed_time};
use slint::Model;
use slint::platform::Key;

use super::tests::{center, fields, key, preview_now, setup};
use super::*;
use crate::StepForm;

pub(super) fn press(ui: &AppWindow, k: Key) {
    key(ui, &SharedString::from(k));
}

pub(super) fn with(ui: &AppWindow, modifier: Key, k: &str) {
    use slint::platform::WindowEvent;
    let modifier = SharedString::from(modifier);
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: modifier.clone() });
    key(ui, k);
    ui.window().dispatch_event(WindowEvent::KeyReleased { text: modifier });
}

/// Lets a popup or panel finish opening.
pub(super) fn settle() {
    mock_elapsed_time(Duration::from_millis(50));
}

fn elements(ui: &AppWindow) -> Vec<ElementHandle> {
    ElementQuery::from_root(ui).match_descendants().find_all()
}

/// What the focus ring is drawn around.
fn ringed(ui: &AppWindow) -> Option<ElementHandle> {
    let ring = ElementHandle::find_by_element_type_name(ui, "FocusRing").last()?;
    let (at, size) = (center(&ring), ring.size());
    let off = |e: &ElementHandle| {
        let c = center(e);
        (c.x - at.x).abs()
            + (c.y - at.y).abs()
            + (size.width - e.size().width).abs()
            + (size.height - e.size().height).abs()
    };
    elements(ui)
        .into_iter()
        .filter(|e| {
            e.accessible_label().is_some_and(|l| !l.is_empty()) && e.accessible_role() != Some(AccessibleRole::Text)
        })
        .min_by(|a, b| off(a).total_cmp(&off(b)))
        .filter(|e| off(e) < 13.0)
}

pub(super) fn focus(ui: &AppWindow) -> String {
    ringed(ui).and_then(|e| e.accessible_label()).unwrap_or_default().into()
}

/// Presses Tab until `label` has the ring.
pub(super) fn tab_to(ui: &AppWindow, label: &str) {
    let mut seen = Vec::new();
    for _ in 0..120 {
        key(ui, "\t");
        let now = focus(ui);
        if now == label {
            return;
        }
        seen.push(now);
    }
    panic!("Tab never reaches {label:?}: {seen:?}");
}

fn shown(ui: &AppWindow, label: &str) -> bool {
    ElementHandle::find_by_accessible_label(ui, label).next().is_some()
}

fn window(names: &[&str]) -> (tempfile::TempDir, AppWindow, App) {
    let (dir, ui, app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1400.0, 1000.0));
    ui.show().unwrap();
    if !names.is_empty() {
        let root = dir.path().join("in");
        std::fs::create_dir_all(&root).unwrap();
        for n in names {
            std::fs::write(root.join(n), b"x").unwrap();
        }
        app.ctx.add_paths(vec![root]);
        preview_now(&app);
    }
    (dir, ui, app)
}

fn kinds(ui: &AppWindow) -> Vec<String> {
    ui.global::<CurrentRecipe>().get_steps().iter().map(|s| s.kind.to_string()).collect()
}

fn selected(ui: &AppWindow) -> Vec<usize> {
    ui.global::<Files>().get_rows().iter().enumerate().filter(|(_, r)| r.selected).map(|(i, _)| i).collect()
}

#[test]
fn tab_goes_round_the_whole_window_and_back() {
    let (_dir, ui, _app) = window(&[]);
    let mut there = Vec::new();
    for _ in 0..80 {
        key(&ui, "\t");
        there.push(focus(&ui));
    }
    let again = there.iter().skip(1).position(|l| *l == there[0]).expect("Tab comes round") + 1;
    for label in ["Rename", "Inspect", "Include subfolders", "Settings", "Number files", "Add step", "New"] {
        assert!(there[..again].iter().any(|l| l == label), "{label} in {there:?}");
    }
    let here = there.len() - 1;
    let mut back = vec![there[here].clone()];
    for _ in 0..again {
        press(&ui, Key::Backtab);
        back.push(focus(&ui));
    }
    back.reverse();
    assert_eq!(back, there[here - again..=here], "Shift+Tab takes the same way back");
}

#[test]
fn goal_cards_tabs_and_chips_work_by_keyboard() {
    let (_dir, ui, app) = window(&["a.jpg", "b.txt"]);
    tab_to(&ui, "Unchanged");
    press(&ui, Key::Return);
    assert_eq!(ui.global::<Files>().get_filter(), 3);
    tab_to(&ui, "All");
    key(&ui, " ");
    assert_eq!(ui.global::<Files>().get_filter(), 0);
    tab_to(&ui, "Inspect");
    press(&ui, Key::Return);
    assert_eq!(ui.get_mode(), 1);
    key(&ui, "t");
    assert!(ui.global::<Inspect>().get_text_view(), "the page has the keys");
    tab_to(&ui, "Rename");
    key(&ui, " ");
    assert_eq!(ui.get_mode(), 0);

    tab_to(&ui, "Clear");
    press(&ui, Key::Return);
    preview_now(&app);
    assert!(!ui.global::<Files>().get_has_items());
    tab_to(&ui, "Number files");
    key(&ui, " ");
    assert_eq!(kinds(&ui), ["number"]);
}

#[test]
fn recent_folders_open_by_keyboard() {
    let (dir, ui, app) = window(&[]);
    let folder = dir.path().join("Holiday");
    std::fs::create_dir_all(&folder).unwrap();
    app.ctx.st.borrow_mut().settings.recent = vec![folder.clone()];
    ui.global::<Files>().set_recent(ModelRc::new(VecModel::from(vec![SharedString::from("Holiday")])));
    tab_to(&ui, "Holiday");
    press(&ui, Key::Return);
    assert_eq!(app.ctx.st.borrow().inputs().paths, [folder]);
}

#[test]
fn the_file_list_is_one_tab_stop_with_arrow_keys() {
    let names: Vec<String> = (0..60).map(|i| format!("f{i:02}.txt")).collect();
    let (_dir, ui, app) = window(&names.iter().map(String::as_str).collect::<Vec<_>>());
    tab_to(&ui, "Files");
    press(&ui, Key::DownArrow);
    assert_eq!(selected(&ui), [0]);
    press(&ui, Key::DownArrow);
    with(&ui, Key::Shift, &SharedString::from(Key::DownArrow));
    assert_eq!(selected(&ui), [1, 2]);
    with(&ui, Key::Shift, &SharedString::from(Key::UpArrow));
    assert_eq!(selected(&ui), [1], "Shift+Up takes the last one off again");
    press(&ui, Key::End);
    assert_eq!(selected(&ui), [59]);
    assert!(shown(&ui, "f59.txt"), "the list scrolls along");
    press(&ui, Key::Home);
    assert!(shown(&ui, "f00.txt"));

    // The buttons of the selected row come next, and only that row's.
    tab_to(&ui, "Type this name by hand (F2)");
    key(&ui, "\t");
    assert_eq!(focus(&ui), "File details");
    key(&ui, "\t");
    assert_eq!(focus(&ui), "Leave this file out");
    press(&ui, Key::Return);
    preview_now(&app);
    assert_eq!(ui.global::<Files>().get_rows().row_data(0).unwrap().status, 3);
    assert_eq!(focus(&ui), "", "a new list, its focus unmarked");
    // The list still has the keys: X puts the file back, arrows go on.
    key(&ui, "x");
    preview_now(&app);
    assert_eq!(ui.global::<Files>().get_rows().row_data(0).unwrap().status, 0);
    press(&ui, Key::DownArrow);
    assert_eq!(selected(&ui), [1]);

    // F2, Esc, and the list goes on.
    press(&ui, Key::F2);
    press(&ui, Key::Escape);
    press(&ui, Key::DownArrow);
    assert_eq!(selected(&ui), [2]);

    // The row's menu.
    press(&ui, Key::Menu);
    settle();
    assert!(focus(&ui).starts_with("Leave out"), "{}", focus(&ui));
    press(&ui, Key::Return);
    preview_now(&app);
    assert_eq!(ui.global::<Files>().get_rows().row_data(2).unwrap().status, 3);
    press(&ui, Key::Escape);
    assert_eq!(selected(&ui), [0usize; 0], "Esc clears the selection");
}

#[test]
fn a_row_button_keeps_the_focus_when_the_preview_is_refreshed() {
    let (_dir, ui, app) = window(&["a.jpg", "b.jpg"]);
    tab_to(&ui, "Files");
    press(&ui, Key::DownArrow);
    tab_to(&ui, "Leave this file out");
    ui.global::<Library>().invoke_add_step("number".into());
    preview_now(&app);
    let rows = ui.global::<Files>().get_rows();
    assert_eq!(rows.row_data(0).unwrap().status, 1, "the rows show the new preview");
    assert_eq!(focus(&ui), "Leave this file out");
    press(&ui, Key::Return);
    preview_now(&app);
    assert_eq!(rows.iter().map(|r| r.status).collect::<Vec<_>>(), [3, 1]);
}

#[test]
fn a_problem_is_fixed_by_keyboard() {
    let (_dir, ui, app) = window(&["a1.txt", "a2.txt"]);
    ui.global::<Library>().invoke_add_step("set".into());
    ui.global::<Fields>().invoke_edited("text".into(), "same".into());
    preview_now(&app);
    assert_eq!(ui.global::<Files>().get_count_problems(), 2);
    tab_to(&ui, "Files");
    press(&ui, Key::DownArrow);
    tab_to(&ui, "Fix");
    press(&ui, Key::Return);
    settle();
    let problems = ui.global::<Problems>();
    assert!(problems.get_open());
    // The panel has the keys: its first Tab stop is its own Close button.
    key(&ui, "\t");
    assert_eq!(focus(&ui), "Close");
    tab_to(&ui, "Show these files");
    press(&ui, Key::Escape);
    assert!(!problems.get_open());
    press(&ui, Key::DownArrow);
    assert_eq!(selected(&ui), [1], "the page has the keys again");
    // The bottom bar's summary opens it too.
    tab_to(&ui, "Problems");
    press(&ui, Key::Return);
    assert!(problems.get_open());
}

#[test]
fn step_cards_menus_and_switches_work_by_keyboard() {
    let (_dir, ui, _app) = window(&[]);
    ui.global::<Library>().invoke_add_step("case".into());
    ui.global::<Library>().invoke_add_step("number".into());
    ui.global::<CurrentRecipe>().invoke_select_step(-1);
    let case: String = ui.global::<Strings>().invoke_step_title("case".into()).into();
    tab_to(&ui, &case);
    press(&ui, Key::Return);
    assert_eq!(ui.global::<CurrentRecipe>().get_selected(), 0);
    assert_eq!(focus(&ui), case, "the card keeps the focus");
    key(&ui, " ");
    assert!(!ui.global::<CurrentRecipe>().get_steps().row_data(0).unwrap().enabled);
    key(&ui, " ");
    assert!(ui.global::<CurrentRecipe>().get_steps().row_data(0).unwrap().enabled);
    with(&ui, Key::Alt, &SharedString::from(Key::DownArrow));
    assert_eq!(kinds(&ui), ["number", "case"], "shortcuts work from the card");
    with(&ui, Key::Alt, &SharedString::from(Key::UpArrow));
    assert_eq!(kinds(&ui), ["case", "number"], "also after the cards were replaced");

    tab_to(&ui, &case);
    // Its switch comes next, then its menu.
    key(&ui, "\t");
    assert_eq!(ringed(&ui).unwrap().accessible_role(), Some(AccessibleRole::Switch));
    key(&ui, " ");
    assert!(!ui.global::<CurrentRecipe>().get_steps().row_data(0).unwrap().enabled);
    key(&ui, "\t");
    assert_eq!(focus(&ui), "Step actions");
    press(&ui, Key::Return);
    settle();
    press(&ui, Key::Escape);
    assert!(!shown(&ui, "Duplicate   Ctrl+D"), "Esc closes the menu");
    assert_eq!(focus(&ui), "Step actions");
    press(&ui, Key::Return);
    settle();
    tab_to(&ui, "Duplicate   Ctrl+D");
    press(&ui, Key::Return);
    assert_eq!(kinds(&ui), ["case", "case", "number"]);
    assert!(!shown(&ui, "Duplicate   Ctrl+D"));
}

#[test]
fn the_steps_library_and_more_settings_work_by_keyboard() {
    let (_dir, ui, _app) = window(&[]);
    tab_to(&ui, "Add step");
    press(&ui, Key::Return);
    settle();
    tab_to(&ui, "Number");
    key(&ui, " ");
    assert_eq!(kinds(&ui), ["number"]);
    assert!(!ui.global::<StepForm>().get_more_open());
    tab_to(&ui, "More settings");
    press(&ui, Key::Return);
    assert!(ui.global::<StepForm>().get_more_open());
    assert_eq!(focus(&ui), "Fewer settings");

    // Esc in the search box closes the library.
    tab_to(&ui, "Add step");
    press(&ui, Key::Return);
    settle();
    assert!(shown(&ui, "Take apart the name"));
    press(&ui, Key::Escape);
    assert!(!shown(&ui, "Take apart the name"));
}

#[test]
fn dropdowns_are_picked_with_the_arrow_keys() {
    let (_dir, ui, _app) = window(&[]);
    // With a search box the arrows go through the matches.
    tab_to(&ui, "Saved recipes");
    press(&ui, Key::Return);
    settle();
    for c in "s".chars() {
        key(&ui, &c.to_string());
    }
    let matches: Vec<String> = ui
        .global::<CurrentRecipe>()
        .get_saved()
        .iter()
        .map(Into::into)
        .filter(|n: &String| matches_words(n, "s"))
        .collect();
    assert!(matches.len() > 1, "{matches:?}");
    press(&ui, Key::DownArrow);
    press(&ui, Key::Return);
    assert_eq!(ui.global::<CurrentRecipe>().get_name(), matches[1]);

    ui.global::<Library>().invoke_add_step("case".into());
    let mode = |ui: &AppWindow| fields(ui).into_iter().find(|f| f.key == "mode").unwrap().current;
    let label: String = ui.global::<Strings>().invoke_field_label("mode".into()).into();
    let before = mode(&ui);
    assert_eq!(before, 0);
    tab_to(&ui, &label);
    // Closed, the arrows change the value at once.
    press(&ui, Key::DownArrow);
    assert_eq!(mode(&ui), 1);
    press(&ui, Key::UpArrow);
    press(&ui, Key::UpArrow);
    assert_eq!(mode(&ui), 0);
    // Open, they move a mark; Enter picks it and Esc leaves things alone.
    press(&ui, Key::Return);
    settle();
    press(&ui, Key::DownArrow);
    press(&ui, Key::DownArrow);
    assert_eq!(ringed(&ui).unwrap().accessible_role(), Some(AccessibleRole::ListItem));
    press(&ui, Key::Escape);
    assert_eq!((mode(&ui), focus(&ui)), (0, label.clone()));
    press(&ui, Key::Return);
    settle();
    press(&ui, Key::DownArrow);
    press(&ui, Key::DownArrow);
    press(&ui, Key::Return);
    assert_eq!((mode(&ui), focus(&ui)), (2, label));
}

#[test]
fn the_calendar_works_by_keyboard() {
    let (_dir, ui, app) = window(&[]);
    ui.global::<Library>().invoke_add_step("case".into());
    ui.global::<StepForm>().set_more_open(true);
    let conditions = ui.global::<Conditions>();
    conditions.invoke_add("when".into());
    conditions.invoke_set_token("when".into(), 0, "modified".into());
    conditions.invoke_set_value("when".into(), 0, "2024-03-30".into());
    let when = || app.ctx.st.borrow().recipe.steps[0].when().unwrap_or_default().to_owned();
    tab_to(&ui, "Pick a date");
    press(&ui, Key::Return);
    settle();
    // Past the days is the switch for a time of day; Shift+Tab goes back to them.
    tab_to(&ui, "At a time of day");
    press(&ui, Key::Backtab);
    press(&ui, Key::RightArrow);
    press(&ui, Key::RightArrow);
    assert_eq!(focus(&ui), "2024-04-01", "on into the next month");
    press(&ui, Key::LeftArrow);
    assert_eq!(focus(&ui), "2024-03-31", "and back");
    press(&ui, Key::PageUp);
    assert_eq!(focus(&ui), "2024-02-29", "February has no 31st");
    press(&ui, Key::UpArrow);
    press(&ui, Key::Return);
    assert!(when().contains("2024-02-22"), "{}", when());
    assert_eq!(focus(&ui), "Pick a date", "picking closes the calendar");

    press(&ui, Key::Return);
    settle();
    tab_to(&ui, "Month");
    key(&ui, " ");
    tab_to(&ui, "May");
    press(&ui, Key::Return);
    assert!(when().contains("2024-05"), "{}", when());

    // Esc closes it without a change.
    press(&ui, Key::Return);
    settle();
    key(&ui, "\t");
    press(&ui, Key::Escape);
    assert_eq!(focus(&ui), "Pick a date");
}

#[test]
fn inspect_works_by_keyboard() {
    let (_dir, ui, _app) = window(&["a.txt", "b.txt"]);
    ui.global::<Library>().invoke_add_step("case".into());
    ui.global::<Library>().invoke_add_step("number".into());
    ui.global::<Library>().invoke_add_step("date".into());
    tab_to(&ui, "Inspect");
    press(&ui, Key::Return);
    let flow = |i: usize| ui.global::<Inspect>().get_flow().row_data(i).unwrap().enabled;
    let number: String = ui.global::<Strings>().invoke_step_title("number".into()).into();
    tab_to(&ui, "Recipe");
    press(&ui, Key::Return);
    assert_eq!(ui.global::<CurrentRecipe>().get_selected(), -1);
    tab_to(&ui, &number);
    press(&ui, Key::Return);
    assert_eq!(ui.global::<CurrentRecipe>().get_selected(), 1);
    key(&ui, " ");
    assert!(!flow(1));
    assert_eq!(focus(&ui), number, "the step keeps the focus");
    key(&ui, " ");
    assert!(flow(1));
    key(&ui, "\t");
    assert_eq!(focus(&ui), "Stop here");
    press(&ui, Key::Return);
    assert_eq!(ui.global::<Inspect>().get_stop_at(), 1);
    key(&ui, "s");
    assert_eq!(ui.global::<Inspect>().get_stop_at(), -1, "single-key shortcuts work from a button");

    // Pin, show and unpin.
    tab_to(&ui, "Pin");
    press(&ui, Key::Return);
    let pinned = ui.global::<Inspect>().get_original();
    assert_eq!(ui.global::<Inspect>().get_pins().row_count(), 1);
    tab_to(&ui, "Unpin");
    press(&ui, Key::Return);
    assert_eq!(ui.global::<Inspect>().get_pins().row_count(), 0);

    // Search, and Esc out of it.
    tab_to(&ui, "Search for a file");
    press(&ui, Key::Return);
    let other = if pinned == "a.txt" { "b.txt" } else { "a.txt" };
    tab_to(&ui, &format!("{other}  ·  in"));
    press(&ui, Key::Return);
    assert_eq!(ui.global::<Inspect>().get_original(), other);
    key(&ui, "/");
    press(&ui, Key::Escape);
    assert!(!shown(&ui, "Type part of a file name, Enter picks the first match"));
    key(&ui, "t");
    assert!(ui.global::<Inspect>().get_text_view(), "the page has the keys");
}

#[test]
fn shortcuts_work_wherever_the_focus_is() {
    let (_dir, ui, _app) = window(&["a.txt"]);
    ui.global::<Library>().invoke_add_step("case".into());
    let palette = ui.global::<Palette>();
    for label in ["History", "All", "Step actions", "Add step"] {
        tab_to(&ui, label);
        with(&ui, Key::Control, "k");
        settle();
        assert!(palette.get_open(), "Ctrl+K from {label}");
        press(&ui, Key::Escape);
        assert!(!palette.get_open());
    }
    // Ctrl+Z takes an edit back from inside a panel.
    ui.invoke_open_history();
    settle();
    key(&ui, "\t");
    with(&ui, Key::Control, "z");
    assert!(kinds(&ui).is_empty());
    press(&ui, Key::Escape);
    assert!(!ui.get_history_open());
    // The message at the bottom goes away under the focus; the keys go on.
    ui.set_toast("Done".into());
    tab_to(&ui, "Dismiss");
    press(&ui, Key::Return);
    assert_eq!(ui.get_toast(), "");
    press(&ui, Key::DownArrow);
    assert_eq!(selected(&ui), [0]);
}

/// Everything a screen reader can act on has a name.
#[test]
fn every_control_has_a_label() {
    let (_dir, ui, app) = window(&["a1.txt", "a2.txt"]);
    let check = |place: &str| {
        for e in elements(&ui) {
            let Some(role) = e.accessible_role() else { continue };
            let acts = matches!(
                role,
                AccessibleRole::Button
                    | AccessibleRole::Switch
                    | AccessibleRole::Combobox
                    | AccessibleRole::Tab
                    | AccessibleRole::TextInput
                    | AccessibleRole::List
                    | AccessibleRole::ListItem
            );
            let label = e.accessible_label().unwrap_or_default();
            assert!(
                !acts || !label.trim_matches(['✕', '◀', '▶', '…', ' ']).is_empty(),
                "{place}: a {role:?} ({:?}, {:?}) without a name",
                e.type_name(),
                e.absolute_position()
            );
        }
    };
    check("files");
    ui.global::<Selection>().invoke_press(0, false, false);
    ui.global::<Selection>().invoke_press(1, true, false);
    check("two selected");
    ui.invoke_mode_changed(1);
    ui.global::<Inspect>().invoke_pin();
    ui.invoke_mode_changed(0);
    ui.set_toast("Done".into());
    ui.set_toast_action(ToastAction::UndoRun);
    let all: Vec<String> = ui.global::<Library>().get_items().iter().map(|i| i.kind.to_string()).collect();
    for kind in &all {
        ui.global::<Library>().invoke_add_step(kind.as_str().into());
        ui.global::<StepForm>().set_more_open(true);
        ui.global::<Conditions>().invoke_add("when".into());
        ui.global::<Conditions>().invoke_add("when".into());
        for mode in [0, 1] {
            ui.invoke_mode_changed(mode);
            check(&format!("{kind} in mode {mode}"));
        }
        ui.invoke_mode_changed(0);
        ui.global::<CurrentRecipe>().invoke_delete_step(0);
    }
    ui.global::<OptionsForm>().invoke_toggle();
    check("recipe settings");
    ui.global::<OptionsForm>().invoke_toggle();
    ui.global::<Library>().invoke_add_step("set".into());
    ui.global::<Fields>().invoke_edited("text".into(), "same".into());
    preview_now(&app);
    ui.global::<Problems>().set_open(true);
    check("problems");
    ui.global::<Problems>().set_open(false);
    ui.global::<Details>().set_open(true);
    ui.global::<Details>().invoke_opened();
    check("details");
    ui.global::<Details>().set_open(false);
    ui.global::<Example>().set_open(true);
    check("example");
    ui.global::<Example>().set_open(false);
    ui.global::<Palette>().set_open(true);
    ui.global::<Palette>().invoke_search("".into());
    check("palette");
    ui.global::<Palette>().set_open(false);
    ui.invoke_open_settings();
    check("settings");
    ui.invoke_close_settings();
    ui.set_prompt_title("Save as".into());
    check("name prompt");
    ui.set_prompt_title("".into());
    for label in ["Add step", "Pick a date", "Insert value…"] {
        let button = ElementHandle::find_by_accessible_label(&ui, label).next();
        if let Some(b) = button {
            b.invoke_accessible_default_action();
            settle();
            check(label);
            press(&ui, Key::Escape);
        }
    }
    ui.global::<Files>().invoke_clear();
    preview_now(&app);
    check("empty");
}

/// A click target outside Pressable would be out of the keyboard's reach.
#[test]
fn click_targets_are_built_on_pressable() {
    for entry in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/ui")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "slint") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        for (i, line) in text.lines().enumerate() {
            // Clicks beside a panel close it, as Esc does.
            let backdrop = line.contains("closed()") || line.contains("pen = false") || line.contains("help = false");
            assert!(
                !line.contains("TouchArea {") || !line.contains("clicked") || backdrop,
                "{}:{}: {line}",
                path.display(),
                i + 1
            );
        }
    }
}

#[test]
fn dialogs_keep_the_keyboard_to_themselves() {
    use slint::platform::WindowEvent;
    let (_dir, ui, _app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1200.0, 800.0));
    ui.show().unwrap();
    // Two frames: one builds the dialog, the next runs its timer.
    let settle = || (0..2).for_each(|_| mock_elapsed_time(Duration::from_millis(50)));
    ui.global::<Library>().invoke_add_step("case".into());
    ui.invoke_open_settings();
    with(&ui, Key::Control, "z");
    assert_eq!(ui.global::<CurrentRecipe>().get_steps().row_count(), 1, "before the dialog has the focus");
    settle();
    with(&ui, Key::Control, "z");
    with(&ui, Key::Control, "k");
    assert_eq!(ui.global::<CurrentRecipe>().get_steps().row_count(), 1);
    assert!(!ui.global::<Palette>().get_open());
    // The one shortcut the dialog names works in it.
    let density = ui.global::<Theme>().get_density();
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: Key::Alt.into() });
    with(&ui, Key::Control, &SharedString::from(Key::UpArrow));
    ui.window().dispatch_event(WindowEvent::KeyReleased { text: Key::Alt.into() });
    assert_eq!(ui.global::<Theme>().get_density(), density + 1);
    ui.invoke_close_settings();
    settle();
    with(&ui, Key::Control, "z");
    assert_eq!(ui.global::<CurrentRecipe>().get_steps().row_count(), 0, "the shortcuts are back");

    // A dialog with a field is ready for typing.
    ui.global::<CurrentRecipe>().invoke_save_as();
    ui.set_prompt_value("".into());
    settle();
    key(&ui, "x");
    assert_eq!(ui.get_prompt_value(), "x");
    ui.invoke_prompt_done(false);

    // Inspect gets its own keys back.
    ui.invoke_mode_changed(1);
    settle();
    ui.invoke_open_settings();
    settle();
    key(&ui, "t");
    assert!(!ui.global::<Inspect>().get_text_view());
    ui.invoke_close_settings();
    settle();
    key(&ui, "t");
    assert!(ui.global::<Inspect>().get_text_view());
}
