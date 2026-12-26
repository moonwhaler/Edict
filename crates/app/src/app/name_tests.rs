//! UI tests: what recipes are called.

use slint::Model;

use super::run_tests::restart;
use super::tests::{listed, preview_now, setup};
use super::*;

const GERMAN: i32 = 2;
const ENGLISH: i32 = 1;

#[test]
fn a_recipe_without_a_name_follows_the_language() {
    let (dir, ui, app) = setup();
    let name = |ui: &AppWindow| ui.global::<CurrentRecipe>().get_name();
    assert_eq!(name(&ui), "Untitled recipe");
    ui.invoke_language_changed(GERMAN);
    let german = ui.global::<Strings>().invoke_untitled();
    assert_ne!(german, "Untitled recipe");
    assert_eq!(name(&ui), german);
    ui.global::<Library>().invoke_add_step("number".into());
    ui.invoke_language_changed(ENGLISH);
    let (ui, _app) = restart(dir.path(), &app);
    assert_eq!(name(&ui), "Untitled recipe");
}

#[test]
fn built_in_recipes_are_called_what_their_goals_are() {
    let (_dir, ui, app) = setup();
    let recipe = ui.global::<CurrentRecipe>();
    let strings = ui.global::<Strings>();
    ui.invoke_language_changed(GERMAN);
    let titles: Vec<SharedString> =
        crate::goals::GALLERY.iter().map(|(id, _)| strings.invoke_goal_title((*id).into())).collect();
    let listed: Vec<SharedString> = recipe.get_saved().iter().collect();
    assert!(listed.iter().all(|name| titles.contains(name)), "{listed:?}");

    let title = strings.invoke_goal_title("number".into());
    ui.global::<Goals>().invoke_picked("number".into());
    assert_eq!(recipe.get_name(), title);
    let index = listed.iter().position(|name| *name == title).unwrap();
    recipe.invoke_open(index as i32);
    assert_eq!(recipe.get_name(), title);

    // Saving gives it the name it was shown with, for good.
    recipe.invoke_save();
    assert_eq!(ui.get_prompt_value(), title);
    ui.invoke_prompt_done(true);
    assert_eq!(title, app.ctx.st.borrow().recipe.name.as_str());
    ui.invoke_language_changed(ENGLISH);
    assert_eq!(recipe.get_name(), title);
}

#[test]
fn the_history_names_an_unsaved_recipe() {
    let (dir, ui, app) = setup();
    ui.global::<Goals>().invoke_picked("number".into());
    listed(dir.path(), &app, &["a.txt"]);
    preview_now(&app);
    let named = app.ctx.recipe_to_record().unwrap();
    assert_eq!(named["name"], "Number files");
}
