//! Recipe text typed on the Inspect page, and recipes that can't run.

use super::run_tests::end;
use super::tests::{listed, preview_now, setup};
use super::*;

const BROKEN: &str = "schema = 1\nname = \"long work\"\n[[step]\ntype = \"clean\"\n";

#[test]
fn saving_right_after_typing_saves_what_was_typed() {
    let (_dir, ui, app) = setup();
    ui.global::<CurrentRecipe>().invoke_save_as();
    ui.set_prompt_value("Mine".into());
    ui.invoke_prompt_done(true);
    let file = app.ctx.st.borrow().source().unwrap().to_path_buf();
    ui.invoke_mode_changed(1);
    let typed = format!("{}\n[[step]]\ntype = \"clean\"\n", std::fs::read_to_string(&file).unwrap());
    ui.global::<Inspect>().invoke_text_edited(typed.into());
    ui.global::<CurrentRecipe>().invoke_save();
    assert!(std::fs::read_to_string(&file).unwrap().contains("clean"));
}

#[test]
fn recipe_text_with_an_error_is_not_thrown_away_unasked() {
    let (_dir, ui, app) = setup();
    ui.invoke_mode_changed(1);
    ui.global::<Inspect>().invoke_text_edited(BROKEN.into());
    app.ctx.apply_text();
    assert!(!ui.global::<Inspect>().get_text_error().is_empty());
    ui.global::<CurrentRecipe>().invoke_new();
    assert!(!ui.get_confirm_text().is_empty(), "asks first");
    assert!(app.ctx.st.borrow().pending_text.is_some());
}

#[test]
fn text_with_an_error_is_not_saved_silently() {
    let (_dir, ui, app) = setup();
    ui.global::<CurrentRecipe>().invoke_save_as();
    ui.set_prompt_value("Mine".into());
    ui.invoke_prompt_done(true);
    let file = app.ctx.st.borrow().source().unwrap().to_path_buf();
    let before = std::fs::read_to_string(&file).unwrap();
    ui.invoke_mode_changed(1);
    ui.global::<Inspect>().invoke_text_edited(BROKEN.into());
    ui.global::<CurrentRecipe>().invoke_save();
    assert_eq!(ui.get_toast(), "The recipe text has an error. Nothing was saved.");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
    ui.set_prompt_title(SharedString::new());
    ui.global::<CurrentRecipe>().invoke_save_as();
    assert!(ui.get_prompt_title().is_empty());
}

#[test]
fn leaving_text_with_an_error_asks_first() {
    let (_dir, ui, app) = setup();
    ui.invoke_mode_changed(1);
    ui.global::<Inspect>().invoke_text_edited(BROKEN.into());
    ui.set_mode(0);
    ui.invoke_mode_changed(0);
    assert_eq!(ui.get_mode(), 1);
    assert!(ui.get_confirm_text().contains("has an error"));
    ui.invoke_confirm_done(false);
    assert_eq!(ui.global::<Inspect>().get_text(), BROKEN);

    ui.show().unwrap();
    ui.window().dispatch_event(slint::platform::WindowEvent::CloseRequested);
    assert!(ui.window().is_visible() && !ui.get_confirm_text().is_empty());
    ui.invoke_confirm_done(false);

    ui.invoke_mode_changed(0);
    ui.invoke_confirm_done(true);
    assert_eq!((ui.get_mode(), app.ctx.st.borrow().pending_text.as_deref()), (0, None));
}

#[test]
fn closing_during_a_run_stops_it_also_with_text_that_has_an_error() {
    let (_dir, ui, app) = setup();
    let (choices, chosen) = std::sync::mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    app.ctx.st.borrow_mut().run = Some(runner::Handle { cancel: cancel.clone(), choices });
    ui.invoke_mode_changed(1);
    ui.global::<Inspect>().invoke_text_edited(BROKEN.into());
    ui.show().unwrap();
    ui.window().dispatch_event(slint::platform::WindowEvent::CloseRequested);
    assert!(!cancel.load(Ordering::SeqCst), "asks first");
    ui.invoke_confirm_done(true);
    assert!(cancel.load(Ordering::SeqCst) && app.ctx.st.borrow().close_after_run);
    assert_eq!(chosen.try_recv(), Ok(Choice::Rollback));
}

#[test]
fn typed_recipe_text_blocks_renaming_until_it_is_applied() {
    let (dir, ui, app) = setup();
    ui.global::<Library>().invoke_add_step("number".into());
    listed(dir.path(), &app, &["a.txt"]);
    ui.invoke_mode_changed(1);
    assert!(ui.get_can_rename());
    ui.global::<Inspect>().invoke_text_edited("schema = 1\nname = [".into());
    assert!(!ui.get_can_rename(), "typed, waiting for the pause");
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(400));
    assert!(!ui.global::<Inspect>().get_text_error().is_empty());
    preview_now(&app);
    ui.global::<CurrentRecipe>().invoke_select_step(0);
    assert!(!ui.get_can_rename(), "the text on screen is no recipe");
    assert_eq!(ui.global::<Inspect>().get_text(), "schema = 1\nname = [", "selecting a step keeps the text");

    ui.global::<Inspect>().invoke_text_edited("schema = 1\nname = \"t\"\n[[step]]\ntype = \"number\"\n".into());
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(400));
    preview_now(&app);
    assert!(ui.get_can_rename());

    // Another edit of the recipe replaces text that can't be read.
    ui.global::<Inspect>().invoke_text_edited("schema = [".into());
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(400));
    ui.global::<CurrentRecipe>().invoke_toggle_step(0, true);
    assert!(ui.global::<Inspect>().get_text_error().is_empty());
    preview_now(&app);
    assert!(ui.get_can_rename());

    // So does leaving the page, after a question.
    ui.global::<Inspect>().invoke_text_edited("schema = [".into());
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(400));
    ui.invoke_mode_changed(0);
    ui.invoke_confirm_done(true);
    assert!(ui.global::<Inspect>().get_text_error().is_empty());
    assert!(ui.get_can_rename());
}

const UNKNOWN_SETTING: &str =
    "schema = 1\nname = \"Later\"\n[[step]]\ntype = \"clean\"\n[[step]]\ntype = \"number\"\nmystery = true\n";

fn issues(ui: &AppWindow) -> Vec<String> {
    ui.global::<CurrentRecipe>().get_issues().iter().map(Into::into).collect()
}

#[test]
fn unknown_settings_block_a_recipe_from_the_library_until_resolved() {
    let (dir, ui, app) = setup();
    let recipes = dir.path().join("config/recipes");
    std::fs::create_dir_all(&recipes).unwrap();
    std::fs::write(recipes.join("later.toml"), UNKNOWN_SETTING).unwrap();
    app.ctx.reload_library();
    let i = app.ctx.st.borrow().library.iter().position(|e| e.name() == "Later").unwrap();
    ui.global::<CurrentRecipe>().invoke_open(i as i32);
    listed(dir.path(), &app, &["a_b.txt"]);
    assert_eq!(issues(&ui), ["Step 2, Number, mystery: This setting is not known to this version."]);
    assert!(!ui.get_can_rename());
    ui.invoke_rename();
    assert!(app.ctx.st.borrow().run.is_none());

    // Saving keeps the setting in the file, so the recipe stays blocked.
    ui.global::<CurrentRecipe>().invoke_toggle_step(0, false);
    ui.global::<CurrentRecipe>().invoke_save();
    assert!(std::fs::read_to_string(recipes.join("later.toml")).unwrap().contains("mystery"));
    preview_now(&app);
    assert!(!ui.get_can_rename());

    // Without the step that has it, the recipe runs; undo brings it back.
    ui.global::<CurrentRecipe>().invoke_delete_step(1);
    ui.global::<CurrentRecipe>().invoke_toggle_step(0, true);
    preview_now(&app);
    assert!(issues(&ui).is_empty(), "{:?}", issues(&ui));
    assert!(ui.get_can_rename());
    ui.invoke_undo_edit();
    ui.invoke_undo_edit();
    preview_now(&app);
    assert_eq!(issues(&ui).len(), 1);
    assert!(!ui.get_can_rename());
}

#[test]
fn unknown_settings_block_a_restored_session_and_typed_text() {
    i_slint_backend_testing::init_no_event_loop();
    let dir = tempfile::tempdir().unwrap();
    let dirs = || Dirs { config: dir.path().join("config"), data: dir.path().join("data") };
    let ui = AppWindow::new().unwrap();
    let app = install(&ui, Vec::new(), Some(dirs())).unwrap();
    ui.invoke_mode_changed(1);
    let type_text = |ui: &AppWindow, text: &str| {
        ui.global::<Inspect>().invoke_text_edited(text.into());
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(400));
    };
    type_text(&ui, UNKNOWN_SETTING);
    listed(dir.path(), &app, &["a_b.txt"]);
    assert_eq!(issues(&ui).len(), 1);
    assert!(!ui.get_can_rename());
    end(&app);

    let ui = AppWindow::new().unwrap();
    let app = install(&ui, Vec::new(), Some(dirs())).unwrap();
    preview_now(&app);
    assert_eq!(issues(&ui).len(), 1, "the session comes back blocked");
    assert!(!ui.get_can_rename());
    type_text(&ui, &UNKNOWN_SETTING.replace("mystery = true\n", ""));
    preview_now(&app);
    assert!(issues(&ui).is_empty());
    assert!(ui.get_can_rename());
    ui.invoke_undo_edit();
    preview_now(&app);
    assert!(!ui.get_can_rename(), "undo restores the blocked recipe");
}

#[test]
fn built_in_starters_have_no_issues_in_the_editor() {
    let (_dir, ui, app) = setup();
    let library = app.ctx.st.borrow().library.clone();
    for entry in library {
        app.ctx.load_entry(entry);
        assert!(issues(&ui).is_empty(), "{}: {:?}", ui.global::<CurrentRecipe>().get_name(), issues(&ui));
    }
}

#[test]
fn a_recipe_file_that_cannot_be_read_says_why() {
    let (dir, ui, app) = setup();
    let recipes = dir.path().join("config/recipes");
    std::fs::create_dir_all(&recipes).unwrap();
    std::fs::write(recipes.join("broken.toml"), "schema = [").unwrap();
    app.ctx.reload_library();
    let i = app.ctx.st.borrow().library.iter().position(|e| e.loaded.is_err()).unwrap();
    ui.global::<CurrentRecipe>().invoke_open(i as i32);
    assert!(ui.get_toast().contains("not a valid TOML file"), "{}", ui.get_toast());
}
