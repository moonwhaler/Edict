//! What the app knows about files' content, over runs and "Look again".

use edict_engine::metadata::{Family, HashAlg, MetaSource};

use super::tests::{listed, setup};
use super::*;
use crate::fixes::Fix;

fn crc(app: &App, path: &Path) -> String {
    let record = app.ctx.worker.meta.read(path, Family::Hash(HashAlg::Crc32)).unwrap().unwrap();
    record["hash.crc32"].to_value(&jiff::tz::TimeZone::UTC).to_string()
}

/// Other content with the same size and time, so that only a value read
/// again shows it.
fn rewrite(path: &Path) {
    let before = std::fs::metadata(path).unwrap().modified().unwrap();
    std::fs::write(path, "y").unwrap();
    std::fs::File::options().write(true).open(path).unwrap().set_modified(before).unwrap();
}

#[test]
fn a_run_takes_along_what_was_read_from_the_files() {
    let (dir, _ui, app) = setup();
    let files = listed(dir.path(), &app, &["a.txt"]);
    let (a, b) = (files.join("a.txt"), files.join("b.txt"));
    let read = crc(&app, &a);
    std::fs::rename(&a, &b).unwrap();
    rewrite(&b);
    app.ctx.on_run_event(Event::Done(Outcome {
        kind: RunKind::Run,
        run_id: "run".into(),
        status: EndStatus::Complete,
        done: 1,
        skipped: 0,
        error: None,
        moves: vec![(a, b.clone())],
        not_reverted: Vec::new(),
        replaced: None,
    }));
    assert_eq!(crc(&app, &b), read);
}

#[test]
fn look_again_reads_the_files_again() {
    let (dir, ui, app) = setup();
    let a = listed(dir.path(), &app, &["a.txt"]).join("a.txt");
    let read = crc(&app, &a);
    // Within one list of times from the disk, no change shows by itself.
    rewrite(&a);
    assert_eq!(crc(&app, &a), read);
    app.ctx.st.borrow_mut().problem_groups = vec![(vec![a.clone()], vec![Fix::Rescan])];
    ui.global::<Problems>().invoke_fix(0, 0);
    assert_ne!(crc(&app, &a), read);
}
