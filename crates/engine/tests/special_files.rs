//! Named pipes and sockets can be renamed like files but are never opened:
//! opening a pipe waits until another program writes to it.

#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;
use std::time::Duration;

use edict_engine::fs::{Fs, RealFs};
use edict_engine::steps::Batch;
use edict_engine::{evaluate, library, recipe, scan};

fn pipe(path: &Path) {
    assert!(Command::new("mkfifo").arg(path).status().unwrap().success());
}

/// The result of `f`, which must not wait for a pipe.
fn promptly<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || tx.send(f()));
    rx.recv_timeout(Duration::from_secs(20)).expect("waits for a pipe")
}

#[test]
fn pipes_and_sockets_get_new_names() {
    let dir = tempfile::tempdir().unwrap();
    pipe(&dir.path().join("a"));
    let _socket = std::os::unix::net::UnixListener::bind(dir.path().join("b")).unwrap();
    let root = dir.path().to_path_buf();
    let names = promptly(move || {
        let items = scan::scan(&[root], &scan::ScanOptions::default()).items;
        let text = "schema = 1\nname = \"x\"\n[companions]\n[[step]]\ntype = \"number\"\n";
        let r = recipe::parse(text).unwrap().recipe;
        let candidates = evaluate(&items, &r, &Batch::default()).candidates;
        candidates.into_iter().map(|c| c.target.unwrap().file_name().unwrap().to_owned()).collect::<Vec<_>>()
    });
    assert_eq!(names, ["1 a", "2 b"]);
}

#[test]
fn a_pipe_is_not_copied() {
    let dir = tempfile::tempdir().unwrap();
    pipe(&dir.path().join("a"));
    let (from, to) = (dir.path().join("a"), dir.path().join("b"));
    let copied = promptly(move || RealFs.copy_file(&from, &to, &AtomicBool::new(false)));
    assert_eq!(copied.unwrap_err().to_string(), "only files and links can be copied");
    assert!(!dir.path().join("b").exists());
}

#[test]
fn a_pipe_in_the_library_is_listed_with_an_error() {
    let dir = tempfile::tempdir().unwrap();
    pipe(&dir.path().join("pipe.toml"));
    let root = dir.path().to_path_buf();
    let entries = promptly(move || library::list(&root).unwrap());
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].loaded.as_ref().unwrap_err().to_string(), "not a regular file");
}

#[test]
fn a_lookup_file_must_be_a_regular_file() {
    let dir = tempfile::tempdir().unwrap();
    pipe(&dir.path().join("a.csv"));
    let root = dir.path().to_path_buf();
    let text = "schema = 1\nname = \"x\"\n[[lookup]]\nname = \"a\"\nfile = \"a.csv\"\n";
    let loaded = promptly(move || recipe::parse_with_base(text, Some(&root)).unwrap());
    assert!(loaded.issues[0].message.to_string().ends_with("not a regular file"), "{:?}", loaded.issues);
}
