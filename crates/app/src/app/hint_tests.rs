//! UI tests: starters and patterns offered for the loaded files.

use slint::Model;

use super::tests::*;
use super::*;

/// Loads empty files with these names.
fn load(dir: &tempfile::TempDir, app: &App, names: &[&str]) {
    let root = dir.path().join("in");
    std::fs::create_dir_all(&root).unwrap();
    for n in names {
        std::fs::write(root.join(n), b"x").unwrap();
    }
    app.ctx.add_paths(vec![root]);
    preview_now(app);
}

fn kinds(ui: &AppWindow) -> Vec<String> {
    ui.global::<CurrentRecipe>().get_steps().iter().map(|s| s.kind.to_string()).collect()
}

/// Starters and patterns are offered together, and closing one strip keeps
/// the other.
#[test]
fn starters_and_patterns_show_together_and_close_apart() {
    let (dir, ui, app) = setup();
    load(&dir, &app, &["IMG_0042.jpg", "IMG_0043.jpg", "DSC_1001.jpg"]);
    let goals = ui.global::<Goals>();
    let shown = || (goals.get_fitting().row_count(), goals.get_hints().row_count());
    assert_eq!(shown(), (3, 1));
    goals.invoke_dismissed();
    assert_eq!(shown(), (0, 1));
    goals.invoke_hints_dismissed();
    assert_eq!(shown(), (0, 0));
}

#[test]
fn closing_the_patterns_keeps_the_starters() {
    let (dir, ui, app) = setup();
    load(&dir, &app, &["IMG_0042.jpg", "IMG_0043.jpg", "DSC_1001.jpg"]);
    let goals = ui.global::<Goals>();
    goals.invoke_hints_dismissed();
    assert_eq!((goals.get_fitting().row_count(), goals.get_hints().row_count()), (3, 0));
}

/// The camera remedy replaces the whole name, so it goes before the number,
/// and photos of the same second get a number instead of a clash.
#[test]
fn the_camera_remedy_keeps_the_numbers() {
    let (dir, ui, app) = setup();
    load(&dir, &app, &["IMG_0042.jpg", "IMG_0043.jpg", "DSC_1001.jpg"]);
    ui.global::<Library>().invoke_add_step("number".into());
    preview_now(&app);
    ui.global::<Goals>().invoke_hint("camera_names".into());
    assert_eq!(kinds(&ui), ["date", "number"]);
    assert_eq!(ui.global::<CurrentRecipe>().get_selected(), 0, "the new step is the selected one");
    assert_eq!(app.ctx.st.borrow().checks.policy, 2);
    ui.invoke_undo_edit();
    assert_eq!(kinds(&ui), ["number"]);
    assert_eq!(app.ctx.st.borrow().checks.policy, 0, "one undo takes both back");
}

/// Numbers get as many digits as the longest one has.
#[test]
fn short_numbers_are_padded_to_the_longest() {
    let (dir, ui, app) = setup();
    load(&dir, &app, &["Track 1.txt", "Track 2.txt", "Track 30.txt", "Track 100.txt"]);
    ui.global::<Goals>().invoke_hint("uneven_numbers".into());
    preview_now(&app);
    let mut names: Vec<String> = ui.global::<Files>().get_rows().iter().map(|r| r.target.to_string()).collect();
    names.sort();
    assert_eq!(names[..3], ["Track 001.txt", "Track 002.txt", "Track 030.txt"]);
}

/// A recipe that writes the whole name leaves nothing of the patterns.
#[test]
fn no_patterns_are_offered_for_names_the_recipe_replaces() {
    let (dir, ui, app) = setup();
    load(&dir, &app, &["my_trip_1.JPG", "my_trip_2.JPG", "my_trip_3.JPG"]);
    let goals = ui.global::<Goals>();
    let hints = || goals.get_hints().iter().map(|h| h.id.to_string()).collect::<Vec<_>>();
    assert_eq!(hints(), ["underscores", "extensions"]);
    goals.invoke_picked("new-name".into());
    preview_now(&app);
    assert_eq!(hints(), ["extensions"]);
}

/// "(1)" may be all that tells the files apart, so taking it out gives the
/// clashing names another number.
#[test]
fn taking_out_copy_marks_never_clashes() {
    let (dir, ui, app) = setup();
    load(&dir, &app, &["Rome (1).jpg", "Rome (2).jpg", "Rome (3).jpg", "Rome.jpg"]);
    ui.global::<Goals>().invoke_hint("copy_marks".into());
    preview_now(&app);
    let plan = app.ctx.model.latest().unwrap().plan.clone();
    assert!(plan.is_clean(), "{:?}", plan.rows);
}
