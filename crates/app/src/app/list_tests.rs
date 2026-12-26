//! UI tests: the file list, its problems and goals.

use slint::Model;

use super::tests::*;
use super::*;
use crate::{SelectionAction, StepForm};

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
    assert_eq!(ids, ["new-name", "photos-by-day", "date-prefix"]);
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
    assert_eq!(ui.get_toast_action(), ToastAction::UndoEdit, "the toast offers Undo for the fix");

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

/// The small buttons on a row stay visible while the pointer is on any of
/// them.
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
    selection.invoke_act(SelectionAction::Exclude);
    preview_now(&app);
    assert_eq!(status(&ui), [3, 3, 1, 1, 1]);
    assert!(selection.get_all_out());
    key(&ui, "x");
    preview_now(&app);
    assert_eq!(status(&ui), [1, 1, 1, 1, 1]);
    selection.invoke_act(SelectionAction::Only);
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
    selection.invoke_act(SelectionAction::Inspect);
    assert_eq!(ui.get_mode(), 1);
    assert_eq!(app.ctx.st.borrow().wb.focus.as_ref().and_then(|p| p.file_name()).unwrap(), "b.cr3");
    assert_eq!(app.ctx.st.borrow().wb.pins.len(), 1);
    app.ctx.set_mode(0);
    selection.invoke_act(SelectionAction::Clear);
    assert_eq!(selection.get_count(), 0);
    assert!(!bar(&ui));

    // Take off the list.
    ui.global::<Selection>().invoke_press(3, false, false);
    ui.global::<Selection>().invoke_press(4, true, false);
    selection.invoke_act(SelectionAction::Drop);
    preview_now(&app);
    assert_eq!(ui.global::<Files>().get_rows().row_count(), 3);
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
