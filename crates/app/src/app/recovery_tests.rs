//! Interrupted runs whose files are missing, and undos of files that were
//! replaced since.

use i_slint_backend_testing::ElementHandle;
use slint::platform::PointerEventButton;

use super::run_tests::{dirs, interrupted, rename_now, start, work_now};
use super::shots::{software_window, write_ppm};
use super::tests::{listed, preview_now, setup};
use super::*;
use crate::messages::Code;

fn buttons(ui: &AppWindow, label: &str) -> Vec<ElementHandle> {
    ElementHandle::find_by_accessible_label(ui, label)
        .filter(|e| e.type_name().is_some_and(|t| t == "Button"))
        .collect()
}

fn click(ui: &AppWindow, label: &str) {
    let found = buttons(ui, label);
    found.last().unwrap_or_else(|| panic!("no button {label}")).mock_single_click(PointerEventButton::Left);
}

/// The interrupted rename of one file, whose folder is away.
fn away(dir: &Path) -> (PathBuf, PathBuf) {
    let (drive, unplugged) = (dir.join("drive"), dir.join("unplugged"));
    std::fs::create_dir(&drive).unwrap();
    std::fs::write(drive.join("a"), "x").unwrap();
    let store = Store::open(dirs(dir).data).unwrap();
    interrupted(&store, &drive.join("a"), &drive.join("b"));
    std::fs::rename(&drive, &unplugged).unwrap();
    (drive, unplugged)
}

fn incomplete(dir: &Path) -> usize {
    Store::open(dirs(dir).data).unwrap().incomplete().unwrap().len()
}

#[test]
fn a_missing_drive_can_be_connected_and_tried_again() {
    i_slint_backend_testing::init_no_event_loop();
    let dir = tempfile::tempdir().unwrap();
    let (drive, unplugged) = away(dir.path());
    let (ui, app) = start(dir.path());
    ui.show().unwrap();
    assert!(ui.get_recovery().contains(&*drive.display().to_string()), "{}", ui.get_recovery());
    assert!(buttons(&ui, "Finish the rename").is_empty() && buttons(&ui, "Roll back").is_empty());

    click(&ui, "Try again");
    assert!(ui.get_recovery_stuck() && !ui.get_recovery().is_empty(), "still away");
    assert!(app.ctx.st.borrow().recovery, "no other rename may start");
    assert_eq!(incomplete(dir.path()), 1);

    std::fs::rename(&unplugged, &drive).unwrap();
    click(&ui, "Try again");
    assert!(!ui.get_recovery_stuck());
    assert_eq!(buttons(&ui, "Finish the rename").len(), 1);
    app.ctx.st.borrow_mut().recovery = false;
    assert_eq!(work_now(dir.path(), &app, Work::Recover { resume: false }).status, EndStatus::RolledBack);
    assert!(drive.join("a").exists());
}

#[test]
fn an_interrupted_rename_can_be_finished_without_its_missing_files() {
    i_slint_backend_testing::init_no_event_loop();
    let dir = tempfile::tempdir().unwrap();
    let (_, unplugged) = away(dir.path());
    let (ui, app) = start(dir.path());
    ui.show().unwrap();
    // Finishing or rolling back as usual is refused, and the choice comes up again.
    let refused = work_now(dir.path(), &app, Work::Recover { resume: true });
    assert!(refused.error.is_some());
    assert!(ui.get_recovery_stuck() && !ui.get_recovery().is_empty());

    click(&ui, "Finish without these files");
    let ended = (0..500).any(|_| {
        std::thread::sleep(Duration::from_millis(10));
        incomplete(dir.path()) == 0
    });
    assert!(ended);
    assert!(unplugged.join("b").exists());
}

#[test]
fn a_replaced_file_is_renamed_back_on_request() {
    let (dir, ui, app) = setup();
    ui.global::<Library>().invoke_add_step("number".into());
    let files = listed(dir.path(), &app, &["a.txt", "b.txt"]);
    let run = rename_now(dir.path(), &app).run_id;
    // Many editors save a new file under the old name.
    std::fs::write(files.join("saved"), "edited").unwrap();
    std::fs::rename(files.join("saved"), files.join("1 a.txt")).unwrap();

    let undo = work_now(dir.path(), &app, Work::Undo { run_id: run.clone() });
    assert_eq!((undo.done, undo.replaced), (1, Some(run.clone())));
    assert!(ui.get_report().contains("replaced after the rename"), "{}", ui.get_report());
    assert!(files.join("1 a.txt").exists());
    ui.show().unwrap();
    assert_eq!(buttons(&ui, "Rename back anyway").len(), 1);

    let undo = work_now(dir.path(), &app, Work::UndoReplaced { run_id: run });
    assert_eq!((undo.done, undo.replaced), (1, None));
    assert_eq!(std::fs::read_to_string(files.join("a.txt")).unwrap(), "edited");
}

#[cfg(unix)]
#[test]
fn links_that_lose_their_target_are_announced() {
    let (dir, ui, app) = setup();
    let recipe =
        "schema = 1\nname = \"t\"\n[[step]]\ntype = \"template\"\nscope = \"path\"\npattern = \"sub/{stem}\"\n";
    app.ctx.st.borrow_mut().recipe = recipe::parse(recipe).unwrap().recipe;
    std::fs::write(dir.path().join("target"), "x").unwrap();
    std::fs::create_dir(dir.path().join("links")).unwrap();
    std::os::unix::fs::symlink("../target", dir.path().join("links/link")).unwrap();
    app.ctx.add_paths(vec![dir.path().join("links/link")]);
    preview_now(&app);
    let note = ui.global::<Files>().get_note();
    assert!(note.contains("1 link will stop working"), "{note}");
}

/// `EDICT_SHOTS=folder cargo test -p edict-app recovery_shots -- --ignored`
#[test]
#[ignore = "writes screenshots for a visual check"]
fn recovery_shots() {
    let Some(out) = std::env::var_os("EDICT_SHOTS").map(PathBuf::from) else { return };
    let window = software_window(1100, 700);
    let dir = tempfile::tempdir().unwrap();
    away(dir.path());
    let (ui, app) = start(dir.path());
    ui.show().unwrap();
    write_ppm(&window, &out.join("recovery-missing.ppm"));
    ui.set_recovery("".into());
    let replaced = vec![("1 a.txt → a.txt".into(), Code::FileReplaced.into())];
    app.ctx.on_run_event(Event::Done(Outcome {
        kind: RunKind::Undo,
        run_id: "undo".into(),
        status: EndStatus::Partial,
        done: 1,
        skipped: 1,
        error: None,
        moves: Vec::new(),
        not_reverted: replaced,
        replaced: Some("run".into()),
    }));
    write_ppm(&window, &out.join("undo-replaced.ppm"));
}
