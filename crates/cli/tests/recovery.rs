//! Undo and recovery through the real binary: files that could not be put
//! back at first, drives that come back with another number or not at all,
//! files moved or replaced by hand in the meantime.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use edict_engine::ItemKind;
use edict_engine::exec::{self, Executor};
use edict_engine::fs::RealFs;
use edict_engine::journal::RunKind;
use edict_engine::plan::{self, Candidate};
use edict_engine::store::Store;

const RECIPE: &str = "schema = 1\nname = \"u\"\n[[step]]\ntype = \"replace\"\nfind = \"_\"\nreplace = \" \"\n";

struct Env {
    dir: tempfile::TempDir,
}

impl Env {
    /// A folder `in` with `files`, each holding its own name.
    fn new(files: &[&str]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        for f in files {
            let path = dir.path().join("in").join(f);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, f).unwrap();
        }
        std::fs::write(dir.path().join("r.toml"), RECIPE).unwrap();
        Self { dir }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn folder(&self) -> PathBuf {
        self.path().canonicalize().unwrap().join("in")
    }

    /// The exit code and what was printed as messages.
    fn run(&self, args: &[&str]) -> (i32, String) {
        let Output { status, stderr, .. } = Command::new(env!("CARGO_BIN_EXE_edict"))
            .args(args)
            .current_dir(self.path())
            .env("EDICT_DATA_DIR", self.path().join("data"))
            .output()
            .unwrap();
        (status.code().unwrap(), String::from_utf8(stderr).unwrap())
    }

    fn rename_all(&self) {
        let (code, text) = self.run(&["run", "r.toml", "in", "--recursive", "--apply"]);
        assert_eq!(code, 0, "{text}");
    }

    /// A run over `pairs` that died after `applied` of its operations.
    fn interrupted(&self, pairs: &[(&str, &str)], applied: usize) {
        let dir = self.folder();
        let rows: Vec<Candidate> =
            pairs.iter().map(|(from, to)| Candidate::new(dir.join(from), ItemKind::File, Ok(dir.join(to)))).collect();
        let store = Store::open(self.path().join("data")).unwrap();
        let ops = plan::build(&RealFs, &rows).ops;
        let header = exec::header(&store, RunKind::Run, None, None, &ops);
        let ex = Executor::begin(&RealFs, &store, header, ops).unwrap();
        for op in &ex.ops()[..applied] {
            exec::apply(&RealFs, op).unwrap();
        }
    }

    /// The drive is plugged in again: the system gives it another number
    /// than the one the journals know.
    fn remount(&self) {
        for e in std::fs::read_dir(self.path().join("data/journal")).unwrap() {
            let path = e.unwrap().path();
            let text = std::fs::read_to_string(&path).unwrap();
            std::fs::write(&path, text.replace("\"dev\":", "\"dev\":9")).unwrap();
        }
    }

    /// Relative path and content of every file below `in`.
    fn files(&self) -> Vec<(String, String)> {
        fn walk(dir: &Path, root: &Path, out: &mut Vec<(String, String)>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    walk(&p, root, out);
                } else {
                    let name = p.strip_prefix(root).unwrap().to_string_lossy().into_owned();
                    out.push((name, std::fs::read_to_string(&p).unwrap()));
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.folder(), &self.folder(), &mut out);
        out.sort();
        out
    }

    fn names(&self) -> Vec<String> {
        self.files().into_iter().map(|(name, _)| name).collect()
    }

    /// Every file is where it was made.
    fn all_back(&self) -> bool {
        self.files().iter().all(|(name, content)| name == content)
    }
}

const SIX: &[(&str, &str)] =
    &[("a_1", "a 1"), ("a_2", "a 2"), ("a_3", "a 3"), ("a_4", "a 4"), ("a_5", "a 5"), ("a_6", "a 6")];

fn six() -> Env {
    Env::new(&SIX.iter().map(|(from, _)| *from).collect::<Vec<_>>())
}

fn new_names() -> Vec<String> {
    SIX.iter().map(|(_, to)| (*to).to_owned()).collect()
}

#[test]
fn undo_works_after_the_drive_was_plugged_in_again() {
    let env = six();
    env.rename_all();
    env.remount();
    let (code, text) = env.run(&["undo", "last"]);
    assert_eq!(code, 0, "{text}");
    assert!(env.all_back());
}

#[test]
fn recovery_works_after_the_drive_was_plugged_in_again() {
    for resume in [true, false] {
        let env = six();
        env.interrupted(SIX, 2);
        env.remount();
        let (code, text) = env.run(&["recover", if resume { "--resume" } else { "--rollback" }]);
        assert_eq!(code, 0, "{text}");
        assert!(text.contains("2 of 6 operations had been applied"), "{text}");
        if resume {
            assert_eq!(env.names(), new_names());
        } else {
            assert!(env.all_back());
        }
    }
}

/// One of the files keeps its temporary name for the time being.
#[test]
fn an_interrupted_swap_is_recovered_after_the_drive_was_plugged_in_again() {
    for resume in [true, false] {
        for applied in 1..3 {
            let env = Env::new(&["a", "b"]);
            env.interrupted(&[("a", "b"), ("b", "a")], applied);
            env.remount();
            let (code, text) = env.run(&["recover", if resume { "--resume" } else { "--rollback" }]);
            assert_eq!(code, 0, "{text}");
            assert_eq!(env.names(), ["a", "b"]);
            assert_eq!(env.all_back(), !resume);
        }
    }
}

#[cfg(unix)]
#[test]
fn files_an_undo_left_out_can_be_undone_later() {
    let env = Env::new(&["one/a_1", "one/a_2", "two/a_3", "two/a_4"]);
    env.rename_all();
    // Another file has the old name.
    for n in ["one/a_1", "one/a_2"] {
        std::fs::write(env.folder().join(n), "in the way").unwrap();
    }
    let (code, text) = env.run(&["undo", "last"]);
    assert_eq!(code, 5, "{text}");
    assert_eq!(env.names(), ["one/a 1", "one/a 2", "one/a_1", "one/a_2", "two/a_3", "two/a_4"]);
    assert!(text.contains("edict undo last"), "says how to try again: {text}");
    assert!(text.contains("edict history"), "says how to undo an earlier run: {text}");
    for n in ["one/a_1", "one/a_2"] {
        std::fs::remove_file(env.folder().join(n)).unwrap();
    }
    let (code, text) = env.run(&["undo", "last"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("(2 operations)"), "only what is left: {text}");
    assert!(env.all_back());
    assert!(env.run(&["undo", "last"]).1.contains("there is no run to undo"));
}

#[test]
fn recovery_waits_for_a_missing_drive() {
    for flag in ["--resume", "--rollback"] {
        let env = six();
        env.interrupted(SIX, 3);
        let away = env.path().join("away");
        // An unmounted drive often leaves its empty folder.
        std::fs::rename(env.folder(), &away).unwrap();
        std::fs::create_dir(env.path().join("in")).unwrap();
        for _ in 0..2 {
            let (code, text) = env.run(&["recover", flag]);
            assert_eq!(code, 6, "{text}");
            assert!(text.contains("none of the files were found under"), "{text}");
            assert!(text.contains("--without-missing"), "{text}");
            assert_eq!(std::fs::read_dir(env.folder()).unwrap().count(), 0);
        }
        std::fs::remove_dir(env.folder()).unwrap();
        std::fs::rename(&away, env.path().join("in")).unwrap();
        let (code, text) = env.run(&["recover", flag]);
        assert_eq!(code, 0, "{text}");
        assert!(text.contains("3 of 6 operations had been applied"), "{text}");
        assert!(if flag == "--resume" { env.names() == new_names() } else { env.all_back() });
    }
}

#[test]
fn recovery_can_give_up_on_missing_files() {
    let env = six();
    env.interrupted(SIX, 3);
    std::fs::remove_dir_all(env.folder()).unwrap();
    std::fs::create_dir(env.folder()).unwrap();
    let (code, text) = env.run(&["recover", "--resume", "--without-missing"]);
    assert_eq!(code, 5, "{text}");
    assert_eq!(env.run(&["recover", "--resume"]).1.trim(), "no interrupted runs");
}

#[test]
fn a_file_moved_back_by_hand_does_not_hide_the_others() {
    for resume in [true, false] {
        let env = six();
        env.interrupted(SIX, 6);
        std::fs::rename(env.folder().join("a 1"), env.folder().join("a_1")).unwrap();
        let (code, text) = env.run(&["recover", if resume { "--resume" } else { "--rollback" }]);
        assert_eq!(code, 0, "{text}");
        assert!(text.contains("5 of 6 operations had been applied"), "{text}");
        assert!(text.contains("moved back by hand"), "{text}");
        if resume {
            assert_eq!(env.names(), new_names());
            assert_eq!(env.run(&["undo", "last"]).0, 0);
        }
        assert!(env.all_back());
    }
}

/// Many editors save by writing a new file and giving it the old name.
#[test]
fn a_file_replaced_by_its_editor_is_renamed_back_on_request() {
    let env = six();
    env.rename_all();
    let edited = env.folder().join("a 1");
    std::fs::write(env.folder().join("new"), "a_1, edited").unwrap();
    std::fs::rename(env.folder().join("new"), &edited).unwrap();
    let (code, text) = env.run(&["undo", "last"]);
    assert_eq!(code, 5, "{text}");
    assert!(text.contains("the file was replaced since the rename"), "{text}");
    assert!(text.contains("--replaced"), "{text}");
    assert!(edited.exists());
    let (code, text) = env.run(&["undo", "last", "--replaced"]);
    assert_eq!(code, 0, "{text}");
    assert_eq!(std::fs::read_to_string(env.folder().join("a_1")).unwrap(), "a_1, edited");
}

#[cfg(unix)]
#[test]
fn a_link_that_will_lose_its_target_is_announced() {
    let env = Env::new(&["target"]);
    std::os::unix::fs::symlink("target", env.folder().join("link")).unwrap();
    let (_, text) = env.run(&["run", "r.toml", "in", "--copy-to", "out"]);
    assert!(text.contains("2 to copy") && !text.contains("warning"), "the target is copied along: {text}");
    std::fs::rename(env.folder().join("target"), env.path().join("target")).unwrap();
    std::fs::remove_file(env.folder().join("link")).unwrap();
    std::os::unix::fs::symlink("../target", env.folder().join("link")).unwrap();
    let (code, text) = env.run(&["run", "r.toml", "in", "--copy-to", "deep/out"]);
    assert_eq!(code, 0);
    assert!(text.contains("warning: the link") && text.contains("will not find its target"), "{text}");
}
