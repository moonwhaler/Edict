//! The session and the recipe files, with other windows and programs around.

use slint::Model;
use slint::platform::WindowEvent;

use super::run_tests::*;
use super::tests::{listed, preview_now, setup};
use super::*;

/// Saves the recipe with a number step as "Mine". Gives its file.
fn saved_recipe(ui: &AppWindow, app: &App) -> PathBuf {
    ui.global::<Library>().invoke_add_step("number".into());
    ui.global::<CurrentRecipe>().invoke_save_as();
    ui.set_prompt_value("Mine".into());
    ui.invoke_prompt_done(true);
    app.ctx.st.borrow().source().unwrap().to_path_buf()
}

/// Adds a step to the recipe file, as an editor does.
fn edit_outside(file: &Path) {
    let text = std::fs::read_to_string(file).unwrap() + "\n[[step]]\ntype = \"clean\"\n";
    std::fs::write(file, text).unwrap();
}

fn kinds(ui: &AppWindow) -> Vec<String> {
    ui.global::<CurrentRecipe>().get_steps().iter().map(|s| s.kind.to_string()).collect()
}

fn open_saved(ui: &AppWindow, name: &str) {
    let recipe = ui.global::<CurrentRecipe>();
    let row = recipe.get_saved().iter().position(|n| n == name).expect("in the library");
    recipe.invoke_open(row as i32);
}

fn saved_files(dir: &Path) -> Vec<PathBuf> {
    persist::load_workspace(&dirs(dir)).value.inputs.paths
}

#[test]
fn a_second_window_leaves_the_saved_session_alone() {
    let (dir, _ui, app) = setup();
    let files = listed(dir.path(), &app, &["a.txt"]);
    app.ctx.save_all();
    let first = saved_files(dir.path());

    let (_ui, second) = start(dir.path());
    assert!(second.ctx.st.borrow().inputs().paths.is_empty(), "a list of its own");
    second.ctx.add_paths(vec![files.join("a.txt")]);
    second.ctx.save_all();
    assert_eq!(saved_files(dir.path()), first);
}

#[test]
fn a_second_window_asks_before_a_changed_recipe_is_lost() {
    let (dir, ui, app) = setup();
    ui.global::<Library>().invoke_add_step("number".into());
    ui.window().dispatch_event(WindowEvent::CloseRequested);
    assert_eq!(ui.get_confirm_text(), "", "the session keeps the change");

    let (second_ui, _second) = start(dir.path());
    second_ui.global::<Library>().invoke_add_step("number".into());
    second_ui.window().dispatch_event(WindowEvent::CloseRequested);
    assert_eq!(second_ui.get_confirm_text(), "Discard the unsaved changes to this recipe?");
    drop(app);
}

#[test]
fn opening_files_with_the_app_can_be_taken_back() {
    let (dir, _ui, app) = setup();
    let files = listed(dir.path(), &app, &["a.txt", "b.txt"]);
    app.ctx.save_all();
    end(&app);
    let ui = AppWindow::new().unwrap();
    let app = install(&ui, vec![files.join("b.txt")], Some(dirs(dir.path()))).unwrap();
    assert_eq!(names(&app), ["b.txt"]);
    assert_eq!(ui.get_toast_action(), ToastAction::UndoEdit, "{}", ui.get_toast());
    ui.invoke_undo_edit();
    assert_eq!(names(&app), ["a.txt", "b.txt"]);
}

#[test]
fn each_damaged_file_is_named() {
    let (dir, _ui, app) = setup();
    end(&app);
    let d = dirs(dir.path());
    std::fs::create_dir_all(&d.config).unwrap();
    std::fs::create_dir_all(&d.data).unwrap();
    std::fs::write(d.settings(), "theme = ").unwrap();
    std::fs::write(d.workspace(), "{").unwrap();
    let (ui, _app) = start(dir.path());
    let toast = ui.get_toast();
    assert!(toast.contains("settings.toml.bad") && toast.contains("workspace.json.bad"), "{toast}");
}

#[test]
fn a_recipe_changed_outside_opens_as_it_is_now() {
    let (_dir, ui, app) = setup();
    let file = saved_recipe(&ui, &app);
    ui.global::<CurrentRecipe>().invoke_new();
    edit_outside(&file);
    open_saved(&ui, "Mine");
    assert_eq!(kinds(&ui), ["number", "clean"]);

    // Gone: the open recipe stays, and the message says why.
    ui.global::<CurrentRecipe>().invoke_new();
    std::fs::remove_file(&file).unwrap();
    open_saved(&ui, "Mine");
    assert!(kinds(&ui).is_empty() && !ui.get_toast().is_empty());
}

#[test]
fn saving_asks_before_it_overwrites_a_change_made_outside() {
    let (dir, ui, app) = setup();
    let file = saved_recipe(&ui, &app);
    edit_outside(&file);
    let outside = std::fs::read_to_string(&file).unwrap();
    ui.global::<Library>().invoke_add_step("case".into());
    let recipe = ui.global::<CurrentRecipe>();
    recipe.invoke_save();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), outside);
    assert!(ui.get_confirm_text().contains("mine.toml"), "{}", ui.get_confirm_text());
    ui.invoke_confirm_done(false);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), outside);
    assert!(recipe.get_dirty());

    // Known after a restart too.
    let (ui, _app) = restart(dir.path(), &app);
    let recipe = ui.global::<CurrentRecipe>();
    recipe.invoke_save();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), outside);
    ui.invoke_confirm_done(true);
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(saved.contains("case") && !saved.contains("clean"), "{saved}");
    assert!(!recipe.get_dirty());

    // Its own save is no change from outside, and a deleted file comes back.
    ui.global::<Library>().invoke_add_step("clean".into());
    recipe.invoke_save();
    assert!(ui.get_confirm_text().is_empty() && !recipe.get_dirty());
    std::fs::remove_file(&file).unwrap();
    recipe.invoke_save();
    assert!(ui.get_confirm_text().is_empty() && file.exists());
}

#[test]
fn trying_another_goal_needs_no_confirmation() {
    let (_dir, ui, _app) = setup();
    ui.global::<Goals>().invoke_picked("number".into());
    ui.global::<Goals>().invoke_picked("music".into());
    assert_eq!(ui.get_confirm_text(), "");
    ui.global::<CurrentRecipe>().invoke_toggle_step(0, false);
    ui.global::<CurrentRecipe>().invoke_new();
    assert_ne!(ui.get_confirm_text(), "", "an edited one does");
}

#[test]
fn files_gone_since_the_last_session_leave_the_undo_steps_too() {
    let (dir, _ui, app) = setup();
    let files = listed(dir.path(), &app, &["a.txt", "b.txt"]);
    app.ctx.st.borrow_mut().replace_paths(&[files.join("a.txt"), files.join("b.txt")]);
    app.ctx.st.borrow_mut().recovery = true;
    let (ui, app) = restart(dir.path(), &app);
    // The check runs again while there is an edit to undo.
    std::fs::remove_file(files.join("a.txt")).unwrap();
    ui.global::<Library>().invoke_add_step("number".into());
    app.ctx.st.borrow_mut().restored = true;
    app.ctx.check_store(None);
    assert_eq!(names(&app), ["b.txt"]);
    ui.invoke_undo_edit();
    preview_now(&app);
    assert!(kinds(&ui).is_empty());
    assert_eq!(app.ctx.st.borrow().inputs().paths, [files.join("b.txt")]);
}
