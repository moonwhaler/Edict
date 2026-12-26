//! After a rename: undoing it, typed names, and what may run next.

use slint::Model;

use super::run_tests::*;
use super::tests::{listed, preview_now, setup};
use super::*;
use crate::messages::Code;

/// `EDICT_SHOTS=folder cargo test -p edict-app after_a_rename -- --ignored`
#[test]
#[ignore = "writes screenshots for a visual check"]
fn after_a_rename_screenshots() {
    let Some(out) = std::env::var_os("EDICT_SHOTS").map(PathBuf::from) else { return };
    let window = shots::software_window(1100, 700);
    let dir = tempfile::tempdir().unwrap();
    let (ui, app) = start(dir.path());
    ui.show().unwrap();
    let shot = |name: &str| shots::write_ppm(&window, &out.join(format!("{name}.ppm")));
    ui.global::<Library>().invoke_add_step("number".into());
    listed(dir.path(), &app, &["a.txt", "b.txt"]);
    rename_now(dir.path(), &app);
    preview_now(&app);
    ui.invoke_undo_edit();
    shot("finished");
    ui.invoke_open_history();
    shot("history");
    ui.invoke_close_history();
    ui.invoke_toast_dismiss();
    ui.global::<OptionsForm>().invoke_toggle();
    ui.global::<Fields>().invoke_edited("counter.start".into(), "1x".into());
    ui.global::<CurrentRecipe>().invoke_select_step(0);
    ui.global::<Fields>().invoke_edited("start".into(), "one".into());
    shot("refused");
}

#[test]
fn undoing_a_rename_brings_typed_names_back() {
    let (dir, ui, app) = setup();
    let files = listed(dir.path(), &app, &["a.txt", "b.txt"]);
    ui.global::<Names>().invoke_typed(0, "one.txt".into());
    ui.global::<Names>().invoke_typed(1, "two.txt".into());
    preview_now(&app);
    let run = rename_now(dir.path(), &app);
    assert_eq!(names(&app), ["one.txt", "two.txt"]);
    assert!(app.ctx.st.borrow().typed_names().is_empty());
    work_now(dir.path(), &app, Work::Undo { run_id: run.run_id });
    assert_eq!(names(&app), ["a.txt", "b.txt"]);
    let root = edict_engine::scan::canonicalize(&files).unwrap();
    let typed = app.ctx.st.borrow().typed_names().clone();
    assert_eq!(typed, HashMap::from([(root.join("a.txt"), "one.txt".into()), (root.join("b.txt"), "two.txt".into())]));
}

/// Undo with some files locked: the rest can be tried again.
#[test]
fn a_partly_undone_rename_stays_the_one_to_undo() {
    let (dir, ui, app) = setup();
    let files = listed(dir.path(), &app, &["a.txt", "b.txt"]);
    let root = edict_engine::scan::canonicalize(&files).unwrap();
    ui.global::<Names>().invoke_typed(0, "one.txt".into());
    ui.global::<Names>().invoke_typed(1, "two.txt".into());
    preview_now(&app);
    let run = rename_now(dir.path(), &app);
    let undo = |status, name: &str, was: &str| {
        app.ctx.st.borrow_mut().undoing = Some(run.run_id.clone());
        app.ctx.on_run_event(Event::Done(Outcome {
            kind: RunKind::Undo,
            run_id: "undo".into(),
            status,
            done: 1,
            skipped: 1,
            error: None,
            moves: vec![(root.join(name), root.join(was))],
            not_reverted: Vec::new(),
            replaced: None,
        }));
    };
    let last = || app.ctx.st.borrow().last_run.as_ref().map(|r| r.id.clone());
    undo(EndStatus::Partial, "one.txt", "a.txt");
    assert_eq!(last(), Some(run.run_id.clone()));
    assert_eq!(app.ctx.st.borrow().typed_names().len(), 1);
    undo(EndStatus::Complete, "two.txt", "b.txt");
    assert_eq!(last(), None);
    assert_eq!(app.ctx.st.borrow().typed_names().len(), 2);
}

#[test]
fn undoing_an_older_rename_keeps_the_last_one() {
    let (dir, ui, app) = setup();
    ui.global::<Library>().invoke_add_step("number".into());
    listed(dir.path(), &app, &["a.txt"]);
    let first = rename_now(dir.path(), &app);
    let other = dir.path().join("other");
    std::fs::create_dir(&other).unwrap();
    std::fs::write(other.join("b.txt"), "x").unwrap();
    app.ctx.st.borrow_mut().replace_paths(&[other]);
    app.ctx.changed(true);
    preview_now(&app);
    let second = rename_now(dir.path(), &app);
    work_now(dir.path(), &app, Work::Undo { run_id: first.run_id });
    assert_eq!(app.ctx.st.borrow().last_run.as_ref().map(|r| r.id.clone()), Some(second.run_id));
}

/// Ctrl+Z held down stops where the edits end; a button goes on to the disk.
#[test]
fn undo_stops_between_edits_and_the_last_rename() {
    let (dir, ui, app) = setup();
    ui.global::<Library>().invoke_add_step("number".into());
    listed(dir.path(), &app, &["a.txt"]);
    rename_now(dir.path(), &app);
    ui.global::<Library>().invoke_add_step("clean".into());
    for _ in 0..5 {
        ui.invoke_undo_edit();
    }
    assert!(app.ctx.st.borrow().run.is_none(), "nothing on the disk is touched");
    assert_eq!(ui.get_toast_action(), ToastAction::UndoLastRun, "{}", ui.get_toast());
    ui.invoke_undo_last_run();
    assert!(app.ctx.st.borrow().run.is_some());
}

#[test]
fn a_finished_rename_is_not_run_again_by_accident() {
    let (dir, ui, app) = setup();
    ui.global::<Library>().invoke_add_step("number".into());
    let files = listed(dir.path(), &app, &["a.txt", "b.txt"]);
    let run = rename_now(dir.path(), &app);
    preview_now(&app);
    assert_eq!((ui.get_finished_count(), ui.get_can_rename()), (2, false));
    app.ctx.changed(true);
    preview_now(&app);
    assert!(!ui.get_can_rename(), "reading the disk again is no edit");

    ui.invoke_rename_again();
    assert_eq!((ui.get_finished_count(), ui.get_can_rename()), (0, true));

    rename_now(dir.path(), &app);
    assert!(!ui.get_can_rename());
    std::fs::write(files.join("c.txt"), "x").unwrap();
    app.ctx.add_paths(vec![files.join("c.txt")]);
    preview_now(&app);
    assert_eq!((ui.get_finished_count(), ui.get_can_rename()), (0, true), "a new file");

    rename_now(dir.path(), &app);
    preview_now(&app);
    ui.global::<Library>().invoke_add_step("clean".into());
    assert_eq!(ui.get_finished_count(), 0, "an edit");
    drop(run);
}

#[test]
fn undoing_the_finished_rename_ends_the_finished_state() {
    let (dir, ui, app) = setup();
    ui.global::<Library>().invoke_add_step("number".into());
    listed(dir.path(), &app, &["a.txt"]);
    let run = rename_now(dir.path(), &app);
    work_now(dir.path(), &app, Work::Undo { run_id: run.run_id });
    preview_now(&app);
    assert_eq!((ui.get_finished_count(), ui.get_can_rename()), (0, true));
}

#[test]
fn a_window_with_an_error_to_report_stays_open() {
    let (_dir, ui, app) = setup();
    app.ctx.st.borrow_mut().close_after_run = true;
    app.ctx.on_run_event(Event::Done(Outcome {
        kind: RunKind::Run,
        run_id: String::new(),
        status: EndStatus::Abandoned,
        done: 0,
        skipped: 0,
        error: Some(Code::DriveFull.into()),
        moves: Vec::new(),
        not_reverted: Vec::new(),
        replaced: None,
    }));
    assert_eq!(ui.get_toast(), "The drive is full.");
}

#[test]
fn the_history_says_what_it_can_not_read() {
    let (dir, ui, app) = setup();
    ui.global::<Library>().invoke_add_step("number".into());
    listed(dir.path(), &app, &["a.txt"]);
    rename_now(dir.path(), &app);
    let store = Store::open(dirs(dir.path()).data).unwrap();
    let journal = store.runs().unwrap().remove(0).unwrap().path;
    std::fs::write(journal.with_file_name("20200101T000000-broken.jsonl"), "?\n").unwrap();
    app.ctx.load_history();
    assert_eq!(ui.get_history().row_count(), 1);
    assert!(ui.get_history_note().contains('1'), "{}", ui.get_history_note());
}
