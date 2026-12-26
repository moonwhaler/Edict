//! Edits: what is one undo step, what a field says, and the name editor.

use slint::Model;

use super::run_tests::{names, open_text};
use super::tests::{fields, key, listed, preview_now, setup, visible_fields};
use super::*;
use crate::{Field, StepForm};

fn field(ui: &AppWindow, key: &str) -> Field {
    fields(ui).into_iter().chain(option_fields(ui)).find(|f| f.key == key).unwrap_or_else(|| panic!("no {key}"))
}

fn option_fields(ui: &AppWindow) -> Vec<Field> {
    let form = ui.global::<OptionsForm>();
    let of = |s: crate::OptionSection| {
        let sentence: Vec<Field> = s.sentence.iter().filter(|p| p.is_field).map(|p| p.field).collect();
        sentence.into_iter().chain(s.blocks.iter()).chain(s.more.iter()).collect::<Vec<_>>()
    };
    form.get_sections().iter().flat_map(of).collect()
}

fn type_into(ui: &AppWindow, key: &str, text: &str) {
    for end in 1..=text.len() {
        ui.global::<Fields>().invoke_edited(key.into(), text[..end].into());
    }
}

#[test]
fn typing_in_a_recipe_setting_is_one_undo_step() {
    let (_dir, ui, app) = setup();
    ui.global::<Library>().invoke_add_step("number".into());
    ui.global::<Fields>().invoke_chosen("output.mode".into(), 1);
    type_into(&ui, "output.to", "/a/destination/folder/of/more/than/fifty/letters/in/all");
    ui.invoke_undo_edit();
    assert_eq!(field(&ui, "output.to").value, "");
    assert_eq!(app.ctx.st.borrow().recipe.steps.len(), 1);
    ui.invoke_undo_edit();
    ui.invoke_undo_edit();
    assert!(app.ctx.st.borrow().recipe.steps.is_empty());
}

#[test]
fn a_refused_setting_says_why_and_blocks_renaming() {
    let (dir, ui, app) = setup();
    ui.global::<Library>().invoke_add_step("number".into());
    listed(dir.path(), &app, &["a.txt"]);
    assert!(ui.get_can_rename());
    for (key, bad, good) in
        [("start", "1x", "2"), ("counter.start", "1x", "2"), ("counter.step", "0", "3"), ("lookup.map", "jpg", "a = b")]
    {
        ui.global::<Fields>().invoke_edited(key.into(), bad.into());
        let shown = field(&ui, key);
        assert_eq!(shown.value, bad, "{key}");
        assert_ne!(shown.error, "", "{key}");
        assert!(!ui.get_can_rename(), "{key}");
        assert_eq!(ui.global::<CurrentRecipe>().get_issues().row_count(), 1, "{key}");
        ui.global::<Fields>().invoke_edited(key.into(), good.into());
        assert_eq!((field(&ui, key).value.as_str(), field(&ui, key).error.as_str()), (good, ""), "{key}");
        assert_eq!(ui.global::<CurrentRecipe>().get_issues().row_count(), 0, "{key}");
        preview_now(&app);
        assert!(ui.get_can_rename(), "{key}");
    }

    // Another edit leaves it, undo and another recipe forget it.
    ui.global::<Fields>().invoke_edited("start".into(), "x".into());
    ui.global::<Fields>().invoke_edited("counter.start".into(), "5".into());
    assert_eq!(field(&ui, "start").value, "x");
    ui.invoke_undo_edit();
    assert_eq!(field(&ui, "start").error, "");
    ui.global::<Fields>().invoke_edited("start".into(), "x".into());
    open_text(&app, "schema = 1\nname = \"x\"\n");
    assert_eq!(ui.global::<CurrentRecipe>().get_issues().row_count(), 0);
}

#[test]
fn undo_takes_back_a_refused_setting_before_older_edits() {
    let (_dir, ui, _app) = setup();
    ui.global::<Library>().invoke_add_step("number".into());
    ui.global::<Fields>().invoke_edited("start".into(), "7".into());
    std::thread::sleep(Duration::from_millis(750));
    ui.global::<Fields>().invoke_edited("start".into(), "7x".into());
    ui.invoke_undo_edit();
    assert_eq!((field(&ui, "start").value.as_str(), field(&ui, "start").error.as_str()), ("7", ""));
    ui.invoke_undo_edit();
    assert_eq!(field(&ui, "start").value, "1");
}

/// The insert step's sentence with its controls: "Insert this text [after character] [3]:".
fn insert_sentence(ui: &AppWindow) -> String {
    let strings = ui.global::<Strings>();
    let shown = |p: crate::SentencePart| match p.field.key.as_str() {
        "" => p.text.to_string(),
        "position" => {
            let place = p.field.choices.row_data(p.field.current as usize).unwrap();
            format!("[{}]{}", strings.invoke_choice_inline("position".into(), place), p.tail)
        }
        _ => format!("[{}]{}", p.field.value, p.tail),
    };
    ui.global::<StepForm>().get_sentence().iter().map(shown).collect::<Vec<_>>().join(" ")
}

fn pick_place(ui: &AppWindow, place: &str) {
    let at = field(ui, "position").choices.iter().position(|c| c == place).unwrap();
    ui.global::<Fields>().invoke_chosen("position".into(), at as i32);
}

#[test]
fn the_insert_step_reads_well_for_every_place() {
    let (_dir, ui, app) = setup();
    ui.global::<Library>().invoke_add_step("insert".into());
    ui.global::<Fields>().invoke_edited("text".into(), "-".into());
    let card = || ui.global::<CurrentRecipe>().get_steps().row_data(0).unwrap().summary;
    let expect = |place: &str, sentence: &str, summary: &str| {
        pick_place(&ui, place);
        assert_eq!(insert_sentence(&ui), format!("Insert this text {sentence}:"));
        assert_eq!(card(), format!("+ “-” · {summary}"));
        assert_eq!(fields(&ui).len(), visible_fields(&app));
    };
    expect("start", "[before the name]", "Before the name");
    expect("end", "[after the name]", "After the name");
    expect("after_character", "[after character] [1]", "After character 1");
    expect("from_end", "[from the end, before character] [1]", "Before character 1 from the end");
    expect("after_text", "[after the text] []", "After “”");
    ui.global::<Fields>().invoke_edited("anchor".into(), "IMG".into());
    expect("after_text", "[after the text] [IMG]", "After “IMG”");
    expect("before_text", "[before the text] [IMG]", "Before “IMG”");
}

#[test]
fn the_number_of_a_place_can_be_emptied_and_typed_again() {
    let (dir, ui, app) = setup();
    listed(dir.path(), &app, &["abcdef.txt"]);
    ui.global::<Library>().invoke_add_step("insert".into());
    ui.global::<Fields>().invoke_edited("text".into(), "-".into());
    pick_place(&ui, "from_end");
    for bad in ["", "0"] {
        ui.global::<Fields>().invoke_edited("index".into(), bad.into());
        assert_eq!(insert_sentence(&ui), format!("Insert this text [from the end, before character] [{bad}]:"));
        assert_ne!(field(&ui, "index").error, "");
        assert!(!ui.get_can_rename());
    }
    ui.global::<Fields>().invoke_edited("index".into(), "2".into());
    assert_eq!(field(&ui, "index").error, "");
    preview_now(&app);
    assert_eq!(ui.global::<Files>().get_rows().row_data(0).unwrap().target_name, "abcd-ef.txt");
    assert!(ui.get_can_rename());
}

#[test]
fn another_place_drops_a_refused_number() {
    let (dir, ui, app) = setup();
    listed(dir.path(), &app, &["abcdef.txt"]);
    ui.global::<Library>().invoke_add_step("insert".into());
    ui.global::<Fields>().invoke_edited("text".into(), "-".into());
    for place in ["from_end", "end"] {
        pick_place(&ui, "after_character");
        ui.global::<Fields>().invoke_edited("index".into(), "x".into());
        assert_eq!(ui.global::<CurrentRecipe>().get_issues().row_count(), 1);
        pick_place(&ui, place);
        assert_eq!(ui.global::<CurrentRecipe>().get_issues().row_count(), 0, "{place}");
        preview_now(&app);
        assert!(ui.get_can_rename(), "{place}");
    }
}

#[test]
fn undo_and_redo_restore_the_place() {
    let (_dir, ui, _app) = setup();
    ui.global::<Library>().invoke_add_step("insert".into());
    pick_place(&ui, "after_character");
    ui.global::<Fields>().invoke_edited("index".into(), "3".into());
    pick_place(&ui, "start");
    let step = |back: bool| {
        if back {
            ui.invoke_undo_edit()
        } else {
            ui.invoke_redo_edit()
        }
        insert_sentence(&ui)
    };
    assert_eq!(step(true), "Insert this text [after character] [3]:");
    assert_eq!(step(true), "Insert this text [after character] [1]:");
    assert_eq!(step(true), "Insert this text [after the name]:");
    assert_eq!(step(false), "Insert this text [after character] [1]:");
    assert_eq!(step(false), "Insert this text [after character] [3]:");
    assert_eq!(step(false), "Insert this text [before the name]:");
}

#[test]
fn a_refused_setting_belongs_to_its_step() {
    let (_dir, ui, _app) = setup();
    let library = ui.global::<Library>();
    library.invoke_add_step("number".into());
    library.invoke_add_step("number".into());
    ui.global::<Fields>().invoke_edited("start".into(), "x".into());
    ui.global::<CurrentRecipe>().invoke_select_step(0);
    assert_eq!(field(&ui, "start").error, "");
    ui.global::<CurrentRecipe>().invoke_select_step(1);
    assert_eq!(field(&ui, "start").value, "x");
    assert_eq!(ui.global::<StepForm>().get_errors().row_count(), 1);
    ui.global::<CurrentRecipe>().invoke_delete_step(1);
    assert_eq!(ui.global::<CurrentRecipe>().get_issues().row_count(), 0);
}

#[test]
fn the_name_editor_stays_with_its_file() {
    let (dir, ui, app) = setup();
    let files = listed(dir.path(), &app, &["b.txt", "c.txt"]);
    ui.global::<Names>().invoke_start(0);
    std::fs::write(files.join("a.txt"), "x").unwrap();
    app.ctx.changed(true);
    assert_eq!(names(&app), ["a.txt", "b.txt", "c.txt"]);
    assert_eq!(ui.global::<Names>().get_editing(), 1);
    // Its file is no longer listed: nothing is being typed.
    ui.global::<Files>().invoke_filter_changed(1);
    assert_eq!(ui.global::<Names>().get_editing(), -1);
}

#[test]
fn a_half_typed_name_survives_new_rows() {
    use i_slint_backend_testing::ElementHandle;
    let (dir, ui, app) = setup();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 860.0));
    ui.show().unwrap();
    let files = listed(dir.path(), &app, &["b.txt", "c.txt"]);
    ui.global::<Names>().invoke_start(0);
    let editor = || ElementHandle::find_by_accessible_label(&ui, "New name, typed by hand").next();
    assert!(editor().is_some());
    key(&ui, "n");
    key(&ui, "e");
    std::fs::write(files.join("a.txt"), "x").unwrap();
    app.ctx.changed(true);
    preview_now(&app);
    assert_eq!(editor().unwrap().accessible_value().as_deref(), Some("ne"));
    key(&ui, "w");
    key(&ui, "\n");
    let root = edict_engine::scan::canonicalize(&files).unwrap();
    assert_eq!(*app.ctx.st.borrow().typed_names(), HashMap::from([(root.join("b.txt"), "new".to_owned())]));

    ui.global::<Names>().invoke_start(1);
    assert_eq!(editor().unwrap().accessible_value().as_deref(), Some("b.txt"), "a new edit starts afresh");
}

#[test]
fn clear_leaves_nothing_of_the_old_list_on_show() {
    let (dir, ui, app) = setup();
    listed(dir.path(), &app, &[".hidden", "a.txt"]);
    let shown = ui.global::<Files>();
    assert_ne!(shown.get_note(), "");
    shown.set_progress("Reading metadata 5 / 5000…".into());
    ui.global::<Problems>().set_showing("Name taken".into());
    app.ctx.model.show_only(Some(HashSet::new()));
    shown.invoke_clear();
    assert_eq!((shown.get_note(), shown.get_progress()), Default::default());
    assert_eq!(ui.global::<Problems>().get_showing(), "");
    assert!(app.ctx.st.borrow().trace.is_none());
    app.ctx.add_paths(vec![dir.path().join("files")]);
    assert_eq!(names(&app), ["a.txt"]);
}

#[test]
fn files_dropped_together_are_one_undo_step() {
    let (dir, ui, app) = setup();
    let files = listed(dir.path(), &app, &["a.txt"]);
    ui.global::<Files>().invoke_clear();
    for n in ["b.txt", "c.txt", "d.txt"] {
        std::fs::write(files.join(n), "x").unwrap();
        app.ctx.drop_path(files.join(n));
    }
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
    assert_eq!(names(&app), ["b.txt", "c.txt", "d.txt"]);
    ui.invoke_undo_edit();
    assert!(app.ctx.st.borrow().inputs().paths.is_empty());
}

#[test]
fn pasting_and_opening_what_is_not_there_says_so() {
    let (dir, ui, app) = setup();
    let files = listed(dir.path(), &app, &["a b.txt"]);
    ui.global::<Files>().invoke_clear();
    app.ctx.paste_text("just words");
    assert_eq!(ui.get_toast(), "There is no file or folder in the clipboard.");
    let address = format!("file://{}", files.join("a b.txt").display()).replace(' ', "%20");
    app.ctx.paste_text(&format!("{address}\n/gone/x"));
    assert_eq!(ui.get_toast(), "1 pasted path does not exist");
    assert_eq!(names(&app), ["a b.txt"]);

    app.ctx.st.borrow_mut().settings.recent = vec!["/gone/folder".into()];
    ui.global::<Files>().invoke_open_recent(0);
    assert!(ui.get_toast().contains("/gone/folder"), "{}", ui.get_toast());
}

/// The reason a picked table is refused is shown; the setting stays.
#[test]
fn a_picked_table_that_can_not_be_read_is_named() {
    let (dir, ui, app) = setup();
    let table = dir.path().join("legacy.csv");
    std::fs::write(&table, b"caf\xe9,x\n").unwrap();
    wire_recipe::edit_field(&app.ctx, "lookup.file", Edit::Text(table.display().to_string()), false);
    assert!(ui.get_toast().contains("legacy.csv” is not saved as UTF-8"), "{}", ui.get_toast());
    assert_eq!(ui.global::<CurrentRecipe>().get_issues().row_count(), 0);
}

#[test]
fn undo_does_not_read_the_disk_again() {
    let (dir, ui, app) = setup();
    listed(dir.path(), &app, &["a.txt"]);
    ui.global::<Library>().invoke_add_step("number".into());
    let scan = || app.ctx.job().scan_epoch;
    let before = scan();
    ui.global::<Fields>().invoke_edited("filter.extensions".into(), "txt".into());
    ui.invoke_undo_edit();
    ui.invoke_undo_edit();
    ui.invoke_redo_edit();
    assert_eq!(scan(), before);
    assert_eq!(names(&app), ["a.txt"]);
}
