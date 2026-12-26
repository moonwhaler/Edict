//! What "Rename" may run, and when.

use super::previews::pause;
use super::tests::{listed, preview_now, setup};
use super::*;

fn rename_button(ui: &AppWindow) -> String {
    let (runs, left_out) = {
        let files = ui.global::<Files>();
        (files.get_count_runs(), files.get_count_left_out())
    };
    let text = ui.global::<Strings>().invoke_rename_button(runs, left_out, ui.get_rename_action());
    let buttons = i_slint_backend_testing::ElementHandle::find_by_accessible_label(ui, &text).count();
    assert!(buttons > 0, "no button says {text}");
    text.into()
}

/// Runs what "Rename" would.
fn rename_now(dir: &Path, app: &App) -> Outcome {
    let ops = app.ctx.runnable_plan().expect("a plan to run").ops.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    runner::start(dir.join("data"), 50, Work::Run { ops, recipe: None }, move |ev| {
        let _ = tx.send(ev);
    });
    loop {
        if let Event::Done(o) = rx.recv_timeout(Duration::from_secs(10)).unwrap() {
            return o;
        }
    }
}

#[test]
fn a_problem_leaves_its_file_out_and_the_others_can_go() {
    let (dir, ui, app) = setup();
    ui.global::<Library>().invoke_add_step("number".into());
    let files = listed(dir.path(), &app, &["a.txt", "b.txt", "c.txt"]);
    assert_eq!(rename_button(&ui), "Rename 3 items");
    ui.global::<Names>().invoke_typed(1, "b/b.txt".into());
    preview_now(&app);
    assert_eq!(ui.global::<Files>().get_count_problems(), 1, "the list still shows the problem");
    assert_eq!(rename_button(&ui), "Rename 2, leave out 1");
    assert!(ui.get_can_rename());

    let outcome = rename_now(dir.path(), &app);
    assert_eq!((outcome.done, outcome.skipped), (2, 0));
    for (name, there) in [("1 a.txt", true), ("b.txt", true), ("3 c.txt", true), ("a.txt", false)] {
        assert_eq!(files.join(name).exists(), there, "{name}");
    }
}

#[test]
fn nothing_runs_when_every_file_has_a_problem_or_the_recipe_has_an_error() {
    let (dir, ui, app) = setup();
    ui.global::<Library>().invoke_add_step("set".into());
    ui.global::<Fields>().invoke_edited("text".into(), "same".into());
    listed(dir.path(), &app, &["a.txt", "b.txt"]);
    assert_eq!(rename_button(&ui), "Rename");
    assert!(!ui.get_can_rename());

    ui.global::<Names>().invoke_typed(0, "other.txt".into());
    preview_now(&app);
    assert!(ui.get_can_rename());
    ui.global::<Library>().invoke_add_step("replace".into());
    ui.global::<Fields>().invoke_toggled("regex".into(), true);
    ui.global::<Fields>().invoke_edited("find".into(), "(".into());
    preview_now(&app);
    assert!(!ui.get_can_rename());
}

#[test]
fn a_look_at_the_files_keeps_rename_ready_until_something_differs() {
    let (dir, ui, app) = setup();
    ui.global::<Library>().invoke_add_step("number".into());
    let files = listed(dir.path(), &app, &["a.txt", "b.txt"]);
    let before = app.ctx.runnable_plan().expect("a plan to run");

    app.ctx.rescan();
    assert!(ui.get_can_rename());
    assert!(!ui.global::<Files>().get_busy());
    assert!(Arc::ptr_eq(&before, &app.ctx.runnable_plan().unwrap()), "the plan on screen runs");
    preview_now(&app);
    assert!(ui.get_can_rename());

    std::fs::remove_file(files.join("a.txt")).unwrap();
    app.ctx.rescan();
    preview_now(&app);
    assert_eq!(rename_button(&ui), "Rename 1 item");
    assert_eq!(app.ctx.runnable_plan().unwrap().ops.len(), 1);

    // An edit is another matter: the list shows names the recipe no longer gives.
    app.ctx.changed(false);
    app.ctx.rescan();
    assert!(app.ctx.runnable_plan().is_none());
    i_slint_backend_testing::mock_elapsed_time(previews::GRACE);
    assert!(!ui.get_can_rename());
}

#[test]
fn rename_stays_on_while_a_quick_preview_is_made() {
    use i_slint_backend_testing::mock_elapsed_time;
    let (dir, ui, app) = setup();
    ui.global::<Library>().invoke_add_step("number".into());
    listed(dir.path(), &app, &["a.txt"]);
    let edit = |start: &str| ui.global::<Fields>().invoke_edited("start".into(), start.into());

    edit("2");
    assert!(ui.get_can_rename(), "no flicker");
    assert!(app.ctx.runnable_plan().is_none(), "but the old names can't be given");
    mock_elapsed_time(Duration::from_millis(100));
    preview_now(&app);
    mock_elapsed_time(Duration::from_millis(100));
    assert!(ui.get_can_rename());

    // Typing on doesn't put it off.
    edit("3");
    mock_elapsed_time(Duration::from_millis(100));
    edit("4");
    mock_elapsed_time(Duration::from_millis(60));
    assert!(!ui.get_can_rename(), "a slow preview");
    preview_now(&app);
    assert!(ui.get_can_rename());

    // What stops a rename for another reason shows at once.
    edit("x");
    assert!(!ui.get_can_rename());
}

#[test]
fn a_plan_made_before_a_file_was_replaced_leaves_the_new_file_alone() {
    let (dir, ui, app) = setup();
    ui.global::<Library>().invoke_add_step("number".into());
    let files = listed(dir.path(), &app, &["a.txt", "b.txt"]);
    // Two files at once, so the new one can't get the old one's inode.
    std::fs::write(files.join("new"), "another file").unwrap();
    std::fs::rename(files.join("new"), files.join("a.txt")).unwrap();
    app.ctx.rescan();
    let ops = app.ctx.runnable_plan().expect("still the plan on screen").ops.clone();
    assert!(edict_engine::exec::apply(&edict_engine::fs::RealFs, &ops[0]).is_err());
    assert_eq!(std::fs::read_to_string(files.join("a.txt")).unwrap(), "another file");
}

#[test]
fn an_edit_waits_only_after_a_slow_preview() {
    assert_eq!(pause(Some(Duration::from_millis(3))), Duration::ZERO);
    assert_eq!(pause(Some(Duration::from_millis(30))), Duration::from_millis(40));
    assert_eq!(pause(None), Duration::from_millis(40), "how long the first one takes is not known");
}
