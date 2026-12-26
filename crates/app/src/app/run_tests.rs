//! The session over time: runs, undo, restarts, damaged files.

use std::sync::mpsc::channel;

use edict_engine::fs::RealFs;
use edict_engine::journal::Writer;
use edict_engine::plan::{self, Candidate};
use slint::platform::Key;

use super::keyboard::with;
use super::tests::{listed, preview_now, setup};
use super::*;
use crate::SelectionAction;
use crate::messages::{Code, Notice};

pub(super) fn dirs(dir: &Path) -> Dirs {
    Dirs { config: dir.join("config"), data: dir.join("data") }
}

/// Ends the app, as closing its window does.
pub(super) fn end(app: &App) {
    app.ctx.save_all();
    kill(app);
}

/// Ends the app without giving it a chance to save.
fn kill(app: &App) {
    app.ctx.st.borrow_mut().session_lock = Ok(None);
}

/// Ends the app and starts it again.
pub(super) fn restart(dir: &Path, app: &App) -> (AppWindow, App) {
    end(app);
    let (ui, app) = start(dir);
    preview_now(&app);
    (ui, app)
}

/// Does `work` without the app's knowledge, as another window does.
pub(super) fn work_elsewhere(dir: &Path, work: Work) -> Outcome {
    let (tx, rx) = channel();
    runner::start(dirs(dir).data, 50, work, move |ev| {
        let _ = tx.send(ev);
    });
    loop {
        if let Event::Done(o) = rx.recv_timeout(Duration::from_secs(10)).unwrap() {
            return o;
        }
    }
}

/// Does `work` and tells the app how it went.
pub(super) fn work_now(dir: &Path, app: &App, work: Work) -> Outcome {
    if let Work::Undo { run_id } = &work {
        app.ctx.st.borrow_mut().undoing = Some(run_id.clone());
    }
    let outcome = work_elsewhere(dir, work);
    app.ctx.on_run_event(Event::Done(outcome.clone()));
    outcome
}

pub(super) fn rename_now(dir: &Path, app: &App) -> Outcome {
    app.ctx.leave_finished();
    let ops = app.ctx.runnable_plan().expect("a plan to run").ops.clone();
    work_now(dir, app, Work::Run { ops, recipe: None })
}

pub(super) fn names(app: &App) -> Vec<String> {
    preview_now(app);
    shown(app)
}

pub(super) fn shown(app: &App) -> Vec<String> {
    app.ctx.model.visible_sources().iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect()
}

pub(super) fn start(dir: &Path) -> (AppWindow, App) {
    let ui = AppWindow::new().unwrap();
    let app = install(&ui, Vec::new(), Some(dirs(dir))).unwrap();
    (ui, app)
}

pub(super) fn open_text(app: &App, text: &str) {
    let recipe = recipe::parse(text).unwrap().recipe;
    app.ctx.st.borrow_mut().open(recipe, Some((text.to_owned(), None)), -1);
    app.ctx.edited(Change::Recipe);
}

#[test]
fn the_undo_button_takes_back_the_run_it_is_about() {
    let (dir, ui, app) = setup();
    ui.global::<Library>().invoke_add_step("number".into());
    let files = listed(dir.path(), &app, &["a.txt"]);
    let first = rename_now(dir.path(), &app);
    assert_eq!(ui.get_toast_action(), ToastAction::UndoRun);
    assert!(files.join("1 a.txt").exists());

    let nothing = |status, error: Option<Code>| Outcome {
        kind: RunKind::Run,
        run_id: "later".into(),
        status,
        done: 0,
        skipped: 1,
        error: error.map(Notice::from),
        moves: Vec::new(),
        not_reverted: Vec::new(),
        replaced: None,
    };
    for outcome in [
        nothing(EndStatus::RolledBack, None),
        nothing(EndStatus::Partial, None),
        nothing(EndStatus::Abandoned, Some(Code::DriveFull)),
    ] {
        app.ctx.on_run_event(Event::Done(outcome));
        assert_eq!(ui.get_toast_action(), ToastAction::None, "{}", ui.get_toast());
        assert_eq!(app.ctx.st.borrow().last_run.as_ref().map(|r| &r.id), Some(&first.run_id));
    }

    preview_now(&app);
    let second = rename_now(dir.path(), &app);
    assert_eq!(ui.get_toast_action(), ToastAction::UndoRun);
    let other = dir.path().join("other");
    std::fs::write(&other, "x").unwrap();
    let item = Candidate::new(other, edict_engine::ItemKind::File, Ok(dir.path().join("newer")));
    work_elsewhere(dir.path(), Work::Run { ops: plan::build(&RealFs, &[item]).ops, recipe: None });
    ui.invoke_undo_last_run();
    let store = Store::open(dirs(dir.path()).data).unwrap();
    let undone = (0..500)
        .find_map(|_| {
            std::thread::sleep(Duration::from_millis(10));
            store.runs().unwrap().into_iter().flatten().find(|r| r.end.is_some() && r.header.kind == RunKind::Undo)
        })
        .expect("the undo ends");
    assert_eq!(undone.header.undo_of, Some(second.run_id));
    assert_ne!(undone.header.undo_of, Some(first.run_id));
    app.ctx.load_history();
    let shown: Vec<(bool, bool)> = ui.get_history().iter().map(|r| (r.is_undo, r.undone)).collect();
    assert_eq!(shown, [(true, false), (false, false), (false, true), (false, false)]);
    assert!(files.join("1 a.txt").exists());
}

#[test]
fn files_taken_off_stay_off_after_a_restart() {
    let (dir, ui, app) = setup();
    listed(dir.path(), &app, &["a.txt", "b.txt"]);
    ui.global::<Selection>().invoke_press(0, false, false);
    ui.global::<Selection>().invoke_act(SelectionAction::Drop);
    assert_eq!(names(&app), ["b.txt"]);
    let (_ui, app) = restart(dir.path(), &app);
    assert_eq!(names(&app), ["b.txt"]);
}

#[test]
fn undo_covers_the_files_and_their_names() {
    let (dir, ui, app) = setup();
    let files = listed(dir.path(), &app, &["a.txt", "b.txt"]);
    ui.global::<Files>().invoke_clear();
    assert!(names(&app).is_empty());
    app.ctx.add_paths(vec![files.join("a.txt"), files.join("b.txt")]);
    assert_eq!(names(&app), ["a.txt", "b.txt"]);

    // A file that was added itself.
    ui.global::<Selection>().invoke_press(0, false, false);
    ui.global::<Selection>().invoke_act(SelectionAction::Drop);
    assert_eq!(names(&app), ["b.txt"]);
    ui.invoke_undo_edit();
    assert_eq!(names(&app), ["a.txt", "b.txt"]);

    // Clear forgets typed names, and undo brings all of it back.
    ui.global::<Names>().invoke_typed(0, "typed.txt".into());
    ui.global::<Files>().invoke_clear();
    app.ctx.add_paths(vec![files.clone()]);
    assert!(app.ctx.st.borrow().typed_names().is_empty());
    ui.invoke_undo_edit();
    ui.invoke_undo_edit();
    assert_eq!(names(&app), ["a.txt", "b.txt"]);
    assert_eq!(app.ctx.st.borrow().typed_names().len(), 1);
    ui.invoke_undo_edit();
    assert!(app.ctx.st.borrow().typed_names().is_empty());

    ui.global::<Files>().invoke_recursive_changed(true);
    ui.invoke_undo_edit();
    assert!(!ui.global::<Files>().get_recursive() && !app.ctx.st.borrow().inputs().recursive);
    ui.global::<CurrentRecipe>().invoke_param_edited("who".into(), "me".into());
    ui.invoke_undo_edit();
    assert_eq!(app.ctx.st.borrow().param("who"), None);
}

#[test]
fn undo_after_saving_leaves_unsaved_changes() {
    let (dir, ui, app) = setup();
    ui.global::<Library>().invoke_add_step("number".into());
    ui.global::<CurrentRecipe>().invoke_save_as();
    ui.set_prompt_value("Mine".into());
    ui.invoke_prompt_done(true);
    assert!(!ui.global::<CurrentRecipe>().get_dirty());
    let file = app.ctx.st.borrow().source().unwrap().to_path_buf();
    ui.global::<Library>().invoke_add_step("clean".into());
    assert!(ui.global::<CurrentRecipe>().get_dirty());
    ui.global::<CurrentRecipe>().invoke_save();
    assert!(!ui.global::<CurrentRecipe>().get_dirty());

    ui.invoke_undo_edit();
    assert!(ui.global::<CurrentRecipe>().get_dirty(), "the file has two steps, the editor one");
    assert_eq!(app.ctx.st.borrow().source(), Some(file.as_path()), "still the same file");
    ui.global::<CurrentRecipe>().invoke_new();
    assert!(!ui.get_confirm_text().is_empty(), "asks before discarding");
    ui.invoke_confirm_done(false);
    ui.invoke_redo_edit();
    assert!(!ui.global::<CurrentRecipe>().get_dirty(), "as saved again");
    // Undo back to before the recipe had a file: it has one all the same.
    ui.invoke_undo_edit();
    ui.invoke_undo_edit();
    assert_eq!(app.ctx.st.borrow().source(), Some(file.as_path()));

    let (ui, app) = restart(dir.path(), &app);
    assert!(ui.global::<CurrentRecipe>().get_dirty(), "known after a restart");
    let saved = std::fs::read_to_string(&file).unwrap();
    ui.invoke_mode_changed(1);
    ui.global::<Inspect>().invoke_text_edited(saved.into());
    app.ctx.apply_text();
    assert!(!ui.global::<CurrentRecipe>().get_dirty());
}

#[cfg(unix)]
#[test]
fn files_added_through_a_link_stay_in_the_list_when_renamed() {
    let (dir, ui, app) = setup();
    let real = dir.path().join("real");
    std::fs::create_dir(&real).unwrap();
    std::fs::write(real.join("a.txt"), "x").unwrap();
    std::os::unix::fs::symlink(real.join("a.txt"), real.join("to a.txt")).unwrap();
    std::os::unix::fs::symlink(&real, dir.path().join("link")).unwrap();
    ui.global::<Library>().invoke_add_step("number".into());
    app.ctx.add_paths(vec![dir.path().join("link/a.txt"), dir.path().join("link/to a.txt")]);
    assert_eq!(names(&app), ["a.txt", "to a.txt"]);
    rename_now(dir.path(), &app);
    assert_eq!(names(&app), ["1 a.txt", "2 to a.txt"]);
}

#[test]
fn paths_from_the_command_line_are_kept_absolute() {
    i_slint_backend_testing::init_no_event_loop();
    let dir = tempfile::tempdir().unwrap();
    let ui = AppWindow::new().unwrap();
    let app = install(&ui, vec!["src/main.rs".into()], Some(dirs(dir.path()))).unwrap();
    let paths = app.ctx.st.borrow().inputs().paths.clone();
    assert!(paths[0].is_absolute() && paths[0].ends_with("src/main.rs"), "{paths:?}");
}

#[cfg(unix)]
#[test]
fn a_name_that_is_no_unicode_does_not_stop_saving() {
    use std::os::unix::ffi::OsStrExt;
    let (dir, ui, app) = setup();
    let folder = dir.path().join(std::ffi::OsStr::from_bytes(b"caf\xe9"));
    std::fs::create_dir(&folder).unwrap();
    for n in ["a.txt", "b.txt"] {
        std::fs::write(folder.join(n), "x").unwrap();
    }
    ui.global::<Library>().invoke_add_step("number".into());
    app.ctx.add_paths(vec![folder]);
    preview_now(&app);
    ui.global::<Files>().invoke_toggle_exclude(0);
    let (ui, app) = restart(dir.path(), &app);
    assert_eq!(ui.global::<CurrentRecipe>().get_steps().row_count(), 1);
    assert_eq!(names(&app), ["a.txt", "b.txt"]);
    assert_eq!(app.ctx.model.counts().changes, 1);
    assert_eq!(app.ctx.st.borrow().settings.recent.len(), 1);
}

#[test]
fn a_failed_save_is_reported_once() {
    let (_dir, ui, app) = setup();
    let full = || std::io::Error::from(std::io::ErrorKind::StorageFull);
    app.ctx.save_failed(full());
    assert_eq!(ui.get_toast(), "Settings and session can't be saved: The drive is full.");
    ui.invoke_toast_dismiss();
    app.ctx.save_failed(full());
    assert!(ui.get_toast().is_empty());
}

#[test]
fn a_damaged_session_is_reported_and_kept() {
    i_slint_backend_testing::init_no_event_loop();
    let dir = tempfile::tempdir().unwrap();
    let dirs = dirs(dir.path());
    edict_engine::files::write_atomic(&dirs.workspace(), "{\"inputs\":").unwrap();
    let ui = AppWindow::new().unwrap();
    let app = install(&ui, Vec::new(), Some(dirs)).unwrap();
    assert!(ui.get_toast().contains("workspace.json.bad"), "{}", ui.get_toast());
    app.ctx.save_all();
    assert_eq!(std::fs::read_to_string(dir.path().join("data/workspace.json.bad")).unwrap(), "{\"inputs\":");
}

#[test]
fn fixes_are_tried_on_the_files_as_a_run_left_them() {
    let (dir, ui, app) = setup();
    ui.global::<Library>().invoke_add_step("number".into());
    let (tx, rx) = channel();
    // The app's own trial worker can't answer without an event loop.
    let trials = Worker::spawn(app.ctx.caches.clone(), move |p| {
        let _ = tx.send(p);
    });
    let tried = |app: &App| {
        trials.submit(app.ctx.trial_job(&crate::fixes::Fix::Suffix, 1).unwrap());
        rx.recv_timeout(Duration::from_secs(10)).unwrap()
    };
    listed(dir.path(), &app, &["x.txt", "y.txt"]);
    tried(&app);
    rename_now(dir.path(), &app);
    let trial = tried(&app);
    let sources: Vec<&Path> = trial.plan.rows.iter().map(|r| r.source.as_path()).collect();
    assert!(sources.iter().all(|p| p.exists()) && sources.len() == 2, "{sources:?}");
    assert!(trial.plan.is_clean());
}

#[test]
fn a_recovery_that_fails_is_offered_again() {
    let (dir, ui, app) = setup();
    let store = Store::open(dirs(dir.path()).data).unwrap();
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "x").unwrap();
    let item = Candidate::new(file, edict_engine::ItemKind::File, Ok(dir.path().join("b.txt")));
    let ops = plan::build(&RealFs, &[item]).ops;
    let header = edict_engine::exec::header(&store, RunKind::Run, None, None, &ops);
    drop(Writer::create(&store.journal_path(&header.run_id), &header, &ops).unwrap());

    // Another window holds the lock: the recovery is refused.
    app.ctx.check_store(None);
    assert!(!ui.get_recovery().is_empty());
    ui.set_recovery(SharedString::new());
    app.ctx.st.borrow_mut().recovery = false;
    let refused = {
        let _lock = store.lock().unwrap();
        let (tx, rx) = channel();
        runner::start(dirs(dir.path()).data, 50, Work::Recover { resume: true }, move |ev| {
            let _ = tx.send(ev);
        });
        rx.recv_timeout(Duration::from_secs(10)).unwrap()
    };
    app.ctx.on_run_event(refused);
    assert!(ui.get_recovery().contains("Another rename is still running."), "{}", ui.get_recovery());
    assert!(app.ctx.st.borrow().recovery);

    ui.set_recovery(SharedString::new());
    app.ctx.st.borrow_mut().recovery = false;
    let done = work_now(dir.path(), &app, Work::Recover { resume: true });
    assert_eq!((done.status, done.done), (EndStatus::Complete, 1));
    assert!(ui.get_recovery().is_empty() && !app.ctx.st.borrow().recovery);
    assert!(dir.path().join("b.txt").exists());
}

/// A run that stopped before its end marker: `from` has become `to`.
pub(super) fn interrupted(store: &Store, from: &Path, to: &Path) -> PathBuf {
    let item = Candidate::new(from.to_path_buf(), edict_engine::ItemKind::File, Ok(to.to_path_buf()));
    let ops = plan::build(&RealFs, &[item]).ops;
    let header = edict_engine::exec::header(store, RunKind::Run, None, None, &ops);
    let journal = store.journal_path(&header.run_id);
    drop(Writer::create(&journal, &header, &ops).unwrap());
    std::fs::rename(from, to).unwrap();
    journal
}

#[test]
fn a_changed_copy_that_an_undo_keeps_is_reported() {
    let (dir, ui, app) = setup();
    let out = dir.path().join("out");
    let recipe = format!("schema = 1\nname = \"t\"\n[output]\nmode = \"copy\"\nto = '{}'\n", out.display());
    app.ctx.st.borrow_mut().recipe = recipe::parse(&recipe).unwrap().recipe;
    listed(dir.path(), &app, &["a.txt", "b.txt"]);
    let Outcome { run_id, status, .. } = rename_now(dir.path(), &app);
    assert_eq!(status, EndStatus::Complete);
    assert!(ui.get_report().is_empty());
    std::fs::write(out.join("a.txt"), "edited since").unwrap();

    work_now(dir.path(), &app, Work::Undo { run_id });
    let report = ui.get_report();
    assert!(report.contains("a.txt: The copy was changed since it was made. It was kept."), "{report}");
    assert!(!report.contains("b.txt"), "{report}");
    assert!(out.join("a.txt").exists() && !out.join("b.txt").exists());
}

#[test]
fn files_a_rollback_can_not_put_back_are_reported() {
    let (dir, ui, app) = setup();
    let store = Store::open(dirs(dir.path()).data).unwrap();
    for i in 0..12 {
        let (from, to) = (dir.path().join(format!("a{i}")), dir.path().join(format!("b{i}")));
        std::fs::write(&from, "x").unwrap();
        interrupted(&store, &from, &to);
        // Another file has taken the old name.
        std::fs::write(&from, "new").unwrap();
    }
    app.ctx.st.borrow_mut().close_after_run = true;
    let outcome = work_now(dir.path(), &app, Work::Recover { resume: false });
    assert_eq!(outcome.not_reverted.len(), 12);
    let report = ui.get_report();
    assert_eq!(report.lines().filter(|l| l.contains(" → b")).count(), 10, "{report}");
    assert!(report.ends_with("and 2 more items"), "{report}");
    assert_eq!(std::fs::read_to_string(dir.path().join("a0")).unwrap(), "new");
    assert!(!app.ctx.st.borrow().close_after_run, "the window stays open to show it");

    ui.show().unwrap();
    let close = i_slint_backend_testing::ElementHandle::find_by_accessible_label(&ui, "Close").last().unwrap();
    close.mock_single_click(slint::platform::PointerEventButton::Left);
    assert!(ui.get_report().is_empty());
}

#[cfg(unix)]
#[test]
fn the_list_follows_recovered_runs_when_a_later_one_fails() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, ui, app) = setup();
    let store = Store::open(dirs(dir.path()).data).unwrap();
    let files = listed(dir.path(), &app, &["a.txt", "b.txt"]);
    app.ctx.st.borrow_mut().replace_paths(&[files.join("a.txt"), files.join("b.txt")]);
    for n in ["a", "b"] {
        interrupted(&store, &files.join(format!("{n}.txt")), &files.join(format!("{n} 2.txt")));
    }
    let last = store.incomplete().unwrap().last().unwrap().path.clone();
    std::fs::set_permissions(&last, std::fs::Permissions::from_mode(0o444)).unwrap();

    let outcome = work_now(dir.path(), &app, Work::Recover { resume: true });
    assert!(outcome.error.is_some() && outcome.done == 1, "{outcome:?}");
    let (from, to) = outcome.moves[0].clone();
    let paths = app.ctx.st.borrow().inputs().paths.clone();
    assert!(paths.contains(&to) && !paths.contains(&from), "{paths:?}");
    assert!(!ui.get_recovery().is_empty(), "the other one is offered again");
}

#[test]
fn a_run_whose_rollback_had_begun_only_goes_back() {
    let (dir, ui, app) = setup();
    let store = Store::open(dirs(dir.path()).data).unwrap();
    let (a, b) = (dir.path().join("a"), dir.path().join("b"));
    std::fs::write(&a, "x").unwrap();
    let journal = edict_engine::journal::Journal::read(&interrupted(&store, &a, &b)).unwrap();
    Writer::append(&journal).unwrap().rollback().unwrap();
    std::fs::write(&a, "new").unwrap();
    work_now(dir.path(), &app, Work::Recover { resume: true });
    assert!(ui.get_report().contains("a → b"), "{}", ui.get_report());
}

/// The app dies in the middle of a rename and the next start finishes it or
/// takes it back.
fn files_after_a_crash(resume: bool) -> Vec<String> {
    let (dir, ui, app) = setup();
    ui.global::<Library>().invoke_add_step("number".into());
    let files = dir.path().join("files");
    std::fs::create_dir(&files).unwrap();
    let files = edict_engine::scan::canonicalize(&files).unwrap();
    for n in ["a.txt", "b.txt"] {
        std::fs::write(files.join(n), "x").unwrap();
    }
    app.ctx.add_paths(vec![files.join("a.txt"), files.join("b.txt")]);
    preview_now(&app);
    end(&app);
    let ops = app.ctx.runnable_plan().unwrap().ops.clone();
    let store = Store::open(dirs(dir.path()).data).unwrap();
    let header = edict_engine::exec::header(&store, RunKind::Run, None, None, &ops);
    let ex = edict_engine::exec::Executor::begin(&RealFs, &store, header, ops).unwrap();
    edict_engine::exec::apply(&RealFs, &ex.ops()[0]).unwrap();
    drop(ex);

    let (ui, app) = start(dir.path());
    assert!(!ui.get_recovery().is_empty());
    app.ctx.st.borrow_mut().recovery = false;
    let done = work_now(dir.path(), &app, Work::Recover { resume });
    assert_eq!(done.status, if resume { EndStatus::Complete } else { EndStatus::RolledBack });
    names(&app)
}

#[test]
fn files_added_one_by_one_survive_a_crash_during_a_rename() {
    assert_eq!(files_after_a_crash(true), ["1 a.txt", "2 b.txt"]);
}

#[test]
fn files_added_one_by_one_survive_the_rollback_of_a_crashed_rename() {
    assert_eq!(files_after_a_crash(false), ["a.txt", "b.txt"]);
}

/// The workspace is saved a second after a change; a run's renames can't wait.
#[test]
fn the_saved_session_knows_the_new_names_once_a_run_is_done() {
    let (dir, ui, app) = setup();
    ui.global::<Library>().invoke_add_step("number".into());
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "x").unwrap();
    app.ctx.add_paths(vec![file]);
    preview_now(&app);
    app.ctx.save_all();
    rename_now(dir.path(), &app);
    // No closing: the app is killed, or the power fails.
    kill(&app);
    let (_ui, app) = start(dir.path());
    assert_eq!(names(&app), ["1 a.txt"]);
}

#[test]
fn a_problem_group_on_show_still_lists_its_files_after_the_rename() {
    let (dir, ui, app) = setup();
    listed(dir.path(), &app, &["a.txt", "b.txt", "other.txt"]);
    open_text(&app, "schema = 1\nname = \"x\"\n[[step]]\ntype = \"replace\"\nfind = \"b\"\nreplace = \"a\"\n");
    preview_now(&app);
    ui.global::<Problems>().invoke_show(0);
    let before = shown(&app).len();
    assert!(before > 0);
    open_text(&app, "schema = 1\nname = \"x\"\n[[step]]\ntype = \"number\"\n");
    preview_now(&app);
    rename_now(dir.path(), &app);
    assert_eq!(names(&app).len(), before, "showing: {}", ui.global::<Problems>().get_showing());
}

/// The selection bar counts what is selected, listed or not, and acts on it.
#[test]
fn files_the_filter_hides_are_put_back_with_the_selection() {
    let (dir, ui, app) = setup();
    ui.global::<Library>().invoke_add_step("number".into());
    listed(dir.path(), &app, &["a.txt", "b.txt", "c.txt"]);
    ui.global::<Files>().invoke_filter_changed(1);
    let selection = ui.global::<Selection>();
    selection.invoke_press(0, false, false);
    selection.invoke_press(1, false, true);
    selection.invoke_act(SelectionAction::Exclude);
    assert_eq!(names(&app), ["c.txt"]);
    assert!(selection.get_count() == 2 && selection.get_all_out());
    selection.invoke_act(SelectionAction::Include);
    assert_eq!(names(&app), ["a.txt", "b.txt", "c.txt"]);
}

#[test]
fn only_listed_files_are_selected_after_a_run() {
    let (dir, ui, app) = setup();
    ui.global::<Library>().invoke_add_step("number".into());
    listed(dir.path(), &app, &["a.txt", "b.txt"]);
    ui.global::<Selection>().invoke_press(0, false, false);
    rename_now(dir.path(), &app);
    preview_now(&app);
    let files = app.ctx.model.visible_sources();
    assert_eq!(app.ctx.model.selection(), files[..1]);
    std::fs::remove_file(&files[0]).unwrap();
    app.ctx.changed(true);
    preview_now(&app);
    assert!(app.ctx.model.selection().is_empty());
}

/// Taking off what the selection bar counts must not touch another file.
#[test]
fn a_selection_never_moves_to_another_file() {
    let (dir, ui, app) = setup();
    let files = listed(dir.path(), &app, &["a.txt", "b.txt"]);
    std::fs::write(files.join("a.txt"), "was a").unwrap();
    app.ctx.changed(true);
    preview_now(&app);
    ui.global::<Selection>().invoke_press(0, false, false);
    let files = edict_engine::scan::canonicalize(&files).unwrap();
    app.ctx.st.borrow_mut().wb.pins = vec![files.join("a.txt")];
    let swap = [("a.txt", "b.txt"), ("b.txt", "a.txt")]
        .map(|(from, to)| Candidate::new(files.join(from), edict_engine::ItemKind::File, Ok(files.join(to))));
    work_now(dir.path(), &app, Work::Run { ops: plan::build(&RealFs, &swap).ops, recipe: None });
    preview_now(&app);
    for selected in app.ctx.model.selection() {
        assert_eq!(std::fs::read_to_string(selected).unwrap(), "was a");
    }
    assert_eq!(app.ctx.st.borrow().wb.pins, [files.join("b.txt")]);
}

#[test]
fn files_opened_with_the_app_are_not_left_out() {
    let (dir, ui, app) = setup();
    let files = listed(dir.path(), &app, &["a.txt", "b.txt"]);
    ui.global::<Files>().invoke_toggle_exclude(0);
    end(&app);
    let ui = AppWindow::new().unwrap();
    let app = install(&ui, vec![files.join("a.txt")], Some(dirs(dir.path()))).unwrap();
    preview_now(&app);
    assert_eq!(app.ctx.model.latest().unwrap().excluded, [false]);
}

#[test]
fn a_file_added_itself_and_with_its_folder_can_be_taken_off() {
    let (dir, ui, app) = setup();
    let files = listed(dir.path(), &app, &["a.txt", "b.txt"]);
    app.ctx.add_paths(vec![files.join("a.txt")]);
    assert_eq!(names(&app), ["a.txt", "b.txt"]);
    ui.global::<Selection>().invoke_press(0, false, false);
    ui.global::<Selection>().invoke_act(SelectionAction::Drop);
    assert_eq!(names(&app), ["b.txt"]);
}

#[test]
fn closing_right_after_typing_keeps_what_was_typed() {
    let (dir, ui, app) = setup();
    ui.invoke_mode_changed(1);
    ui.global::<Inspect>().invoke_text_edited("schema = 1\nname = \"x\"\n[[step]]\ntype = \"clean\"\n".into());
    end(&app);
    let (ui, _app) = start(dir.path());
    assert_eq!(ui.global::<CurrentRecipe>().get_steps().row_count(), 1);
}

#[test]
fn ctrl_z_takes_back_the_last_run_and_no_older_one() {
    let (dir, ui, app) = setup();
    ui.global::<Library>().invoke_add_step("number".into());
    listed(dir.path(), &app, &["a.txt"]);
    rename_now(dir.path(), &app);
    preview_now(&app);
    let second = rename_now(dir.path(), &app);
    assert_eq!(app.ctx.st.borrow().last_run.as_ref().map(|r| &r.id), Some(&second.run_id));
    work_now(dir.path(), &app, Work::Undo { run_id: second.run_id });
    ui.invoke_undo_edit();
    assert!(app.ctx.st.borrow().run.is_none());
    assert_eq!(ui.get_toast(), "There is nothing to undo.");
    assert_eq!(names(&app), ["1 a.txt"]);

    let (ui, app) = restart(dir.path(), &app);
    ui.invoke_undo_edit();
    assert!(app.ctx.st.borrow().run.is_none());
}

#[test]
fn files_gone_since_the_last_session_are_taken_off_the_list() {
    let (dir, _ui, app) = setup();
    let files = listed(dir.path(), &app, &["a.txt", "b.txt"]);
    app.ctx.st.borrow_mut().replace_paths(&[files.join("a.txt"), files.join("b.txt")]);
    std::fs::remove_file(files.join("a.txt")).unwrap();
    let (ui, app) = restart(dir.path(), &app);
    assert_eq!(ui.get_toast(), "1 saved item no longer exists");
    assert_eq!(app.ctx.st.borrow().inputs().paths, [files.join("b.txt")]);
}

#[test]
fn a_session_keeps_its_files_when_its_recipe_is_damaged() {
    let (dir, ui, app) = setup();
    listed(dir.path(), &app, &["a.txt"]);
    ui.global::<Files>().invoke_toggle_exclude(0);
    let mut workspace = app.ctx.st.borrow().workspace();
    workspace.recipe_text = "schema = [".into();
    let text = persist::workspace_text(&workspace).unwrap();
    edict_engine::files::write_atomic(&dirs(dir.path()).workspace(), &text).unwrap();
    kill(&app);
    let (ui, app) = start(dir.path());
    assert!(ui.get_toast().contains("workspace.json.bad"), "{}", ui.get_toast());
    assert_eq!(names(&app), ["a.txt"]);
    assert_eq!(app.ctx.model.latest().unwrap().excluded, [true]);
}

#[test]
fn rename_waits_for_the_preview_of_the_latest_edit() {
    let (dir, ui, app) = setup();
    ui.global::<Library>().invoke_add_step("case".into());
    ui.global::<Fields>().invoke_chosen("mode".into(), 3); // UPPER
    let files = listed(dir.path(), &app, &["a.txt"]);
    assert!(ui.get_can_rename());

    ui.global::<CurrentRecipe>().invoke_toggle_step(0, false);
    ui.global::<Library>().invoke_add_step("number".into());
    ui.invoke_rename();
    assert!(app.ctx.st.borrow().run.is_none(), "the list shows names the recipe no longer gives");
    i_slint_backend_testing::mock_elapsed_time(previews::GRACE);
    assert!(!ui.get_can_rename());
    ui.global::<Files>().invoke_cancel_preview();
    assert!(!ui.get_can_rename(), "cancelled: there is no preview of the edit");
    assert!(
        ui.global::<Files>().get_note().starts_with("Reading was cancelled"),
        "{}",
        ui.global::<Files>().get_note()
    );
    ui.invoke_rename();
    assert!(app.ctx.st.borrow().run.is_none());

    preview_now(&app);
    assert!(ui.get_can_rename());
    ui.invoke_rename();
    let renamed = files.join("1 a.txt");
    let store = Store::open(dir.path().join("data")).unwrap();
    let journal = (0..500)
        .find_map(|_| {
            std::thread::sleep(Duration::from_millis(20));
            store.runs().unwrap().into_iter().filter_map(Result::ok).find(|j| j.end.is_some())
        })
        .expect("the run ends");
    assert!(renamed.exists());
    let recipe = journal.header.recipe.expect("the run's recipe");
    assert_eq!(recipe["step"].as_array().unwrap().len(), 2, "{recipe}");
}

#[test]
fn nothing_runs_while_an_interrupted_run_waits_for_a_decision() {
    i_slint_backend_testing::init_no_event_loop();
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let stuck = dir.path().join("stuck.txt");
    std::fs::write(&stuck, "x").unwrap();
    let target = Ok(dir.path().join("finished.txt"));
    let ops = plan::build(&RealFs, &[Candidate::new(stuck, edict_engine::ItemKind::File, target)]).ops;
    let store = Store::open(&data).unwrap();
    let header = edict_engine::exec::header(&store, RunKind::Run, None, None, &ops);
    drop(Writer::create(&store.journal_path(&header.run_id), &header, &ops).unwrap());

    let ui = AppWindow::new().unwrap();
    let app = install(&ui, Vec::new(), Some(Dirs { config: dir.path().join("config"), data })).unwrap();
    ui.show().unwrap();
    assert!(!ui.get_recovery().is_empty());
    ui.global::<Library>().invoke_add_step("number".into());
    listed(dir.path(), &app, &["a.txt"]);
    assert!(!ui.get_can_rename());
    with(&ui, Key::Control, &SharedString::from(Key::Return));
    ui.invoke_rename();
    app.ctx.start_work(Work::Undo { run_id: header.run_id });
    assert!(app.ctx.st.borrow().run.is_none());

    ui.invoke_recovery_choice(0);
    assert!(app.ctx.st.borrow().run.is_some(), "the decision itself runs");
}
