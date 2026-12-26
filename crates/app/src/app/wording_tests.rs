//! UI tests: what goes wrong is said in the user's words, not in those of the
//! recipe file.

use slint::Model;

use super::run_tests::open_text;
use super::tests::{listed, preview_now, setup};
use super::*;

/// What the recipe panel lists for a recipe with `rest`.
fn issues(ui: &AppWindow, app: &App, rest: &str) -> Vec<String> {
    open_text(app, &format!("schema = 1\nname = \"x\"\n{rest}"));
    ui.global::<CurrentRecipe>().get_issues().iter().map(Into::into).collect()
}

#[test]
fn issues_name_the_part_of_the_recipe() {
    let (_dir, ui, app) = setup();
    let template = |pattern: &str| format!("[[step]]\ntype = \"template\"\npattern = \"{pattern}\"\n");
    let cases = [
        (template("{stme}"), "Step 1, Custom name: Unknown value “stme”. Did you mean “stem”?"),
        (
            template("a{stem"),
            "Step 1, Custom name: At character 2: A { has no matching }. For the sign itself, type {{.",
        ),
        ("[[step]]\ntype = \"swap\"\nseparator = \"\"\n".into(), "Step 1, Swap parts: Enter the text to swap around."),
        (
            "[[step]]\ntype = \"teleport\"\n".into(),
            "Step 1, Unknown step: This step type is not known to this version.",
        ),
        ("[filter]\nwhen = \"nope == 1\"\n".into(), "Files: Unknown value “nope”. Did you mean “name”?"),
        ("[order]\nby = [\"nope\"]\n".into(), "Order: Files can't be sorted by “nope”."),
        ("[[counter]]\nstep = 0\n".into(), "Numbers: Any number but 0."),
        (
            "[output]\nmode = \"move\"\nto = \"{stem}\"\n".into(),
            "Destination folder: The folder is the same for all files, so it can't contain values of a file.",
        ),
    ];
    for (rest, line) in cases {
        assert_eq!(issues(&ui, &app, &rest), [line], "{rest}");
    }
}

#[test]
fn a_setting_of_a_newer_version_is_named() {
    let (_dir, ui, app) = setup();
    let text = "schema = 1\nname = \"x\"\n[[step]]\ntype = \"clear\"\nmystery = 1\n";
    app.ctx.set_mode(1);
    ui.global::<Inspect>().invoke_text_edited(text.into());
    app.ctx.apply_text();
    let issues: Vec<SharedString> = ui.global::<CurrentRecipe>().get_issues().iter().collect();
    assert_eq!(issues, ["Step 1, Clear name, mystery: This setting is not known to this version."]);
}

#[test]
fn the_note_below_the_list_names_the_part() {
    let (dir, ui, app) = setup();
    listed(dir.path(), &app, &["a.txt"]);
    open_text(
        &app,
        "schema = 1\nname = \"x\"\n[[param]]\nid = \"since\"\ndefault = \"1.7.2024\"\n[filter]\nwhen = \"modified > $since\"\n",
    );
    preview_now(&app);
    assert_eq!(ui.global::<Files>().get_note(), "Files: “1.7.2024” is not a date. Write it like 2024-07-31.");
}

#[test]
fn values_a_file_lacks_have_their_names() {
    let (dir, ui, app) = setup();
    listed(dir.path(), &app, &["a.txt"]);
    let strings = ui.global::<Strings>();
    let lacking = |step: &str| {
        open_text(&app, &format!("schema = 1\nname = \"x\"\n[[step]]\n{step}"));
        preview_now(&app);
        let row = ui.global::<Files>().get_rows().row_data(0).unwrap();
        let group = ui.global::<Problems>().get_groups().row_data(0).unwrap();
        (strings.invoke_problem(row.problem, row.problem_arg), strings.invoke_cause_title(group.cause, group.arg))
    };
    let named = |name: &str| (format!("no value for “{name}”").into(), format!("No value for “{name}”").into());
    assert_eq!(lacking("type = \"set\"\ntext = \"{audio.albumartist}\"\n"), named("Album artist"));
    assert_eq!(lacking("type = \"info\"\nfield = \"camera_make\"\n"), named("Camera maker"));
    assert_eq!(lacking("type = \"set\"\ntext = \"{part.season}\"\n"), named("Season in the name"));
}

#[test]
fn a_failed_operation_says_why_in_the_users_words() {
    let (_dir, ui, app) = setup();
    let failed = |error: std::io::Error| {
        app.ctx.on_run_event(Event::Failed { what: "a → b".into(), error: error.into() });
        ui.get_failure()
    };
    use edict_engine::fault::Refusal;
    assert_eq!(failed(Refusal::Changed.into()), "Could not rename a → b: The file changed on disk since the preview.");
    assert_eq!(failed(Refusal::OtherDrive.into()), "Could not rename a → b: The new place is on another drive.");
    assert_eq!(failed(std::io::ErrorKind::PermissionDenied.into()), "Could not rename a → b: Permission denied.");
}
