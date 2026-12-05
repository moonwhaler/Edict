//! Drives the real binary.

#![allow(clippy::unwrap_used)]

use std::path::Path;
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
    fn new(files: &[&str]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("in")).unwrap();
        for f in files {
            std::fs::write(dir.path().join("in").join(f), f).unwrap();
        }
        std::fs::write(dir.path().join("r.toml"), RECIPE).unwrap();
        Self { dir }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_edict"))
            .args(args)
            .current_dir(self.path())
            .env("EDICT_DATA_DIR", self.path().join("data"))
            .output()
            .unwrap()
    }

    fn names(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.path().join("in"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }
}

fn code(o: &Output) -> i32 {
    o.status.code().unwrap()
}

#[test]
fn dry_run_touches_nothing() {
    let env = Env::new(&["a_b.txt"]);
    let o = env.run(&["run", "r.toml", "in"]);
    assert_eq!(code(&o), 0, "{}", String::from_utf8_lossy(&o.stderr));
    assert!(String::from_utf8_lossy(&o.stdout).contains("a b.txt"));
    assert_eq!(env.names(), vec!["a_b.txt"]);
}

#[test]
fn apply_then_undo() {
    let env = Env::new(&["a_b.txt", "c_d.txt"]);
    assert_eq!(code(&env.run(&["run", "r.toml", "in", "--apply"])), 0);
    assert_eq!(env.names(), vec!["a b.txt", "c d.txt"]);
    assert_eq!(code(&env.run(&["undo", "last"])), 0);
    assert_eq!(env.names(), vec!["a_b.txt", "c_d.txt"]);
    // Nothing left to undo: the undo run itself is not picked by "last".
    assert_eq!(code(&env.run(&["undo", "last"])), 1);
}

#[test]
fn conflicts_block_apply() {
    let env = Env::new(&["a_b.txt", "a b.txt"]);
    let o = env.run(&["run", "r.toml", "in", "--apply"]);
    assert_eq!(code(&o), 3);
    assert_eq!(env.names(), vec!["a b.txt", "a_b.txt"]);
    assert_eq!(code(&env.run(&["run", "r.toml", "in", "--apply", "--on-conflict", "suffix"])), 0);
    assert_eq!(env.names(), vec!["a b (2).txt", "a b.txt"]);
}

#[test]
fn unknown_recipe_keys_refuse_to_run() {
    let env = Env::new(&["a_b.txt"]);
    std::fs::write(env.path().join("bad.toml"), format!("{RECIPE}speed = 3\n")).unwrap();
    let o = env.run(&["run", "bad.toml", "in"]);
    assert_eq!(code(&o), 7);
    assert!(String::from_utf8_lossy(&o.stderr).contains("step[0].speed"));
}

#[test]
fn interrupted_run_blocks_until_recovered() {
    let env = Env::new(&["a_b.txt", "c_d.txt"]);
    let store = Store::open(env.path().join("data")).unwrap();
    let dir = env.path().join("in").canonicalize().unwrap();
    let cands: Vec<Candidate> = ["a_b.txt", "c_d.txt"]
        .iter()
        .map(|f| Candidate::new(dir.join(f), ItemKind::File, Ok(dir.join(f.replace('_', " ")))))
        .collect();
    let plan = plan::build(&RealFs, &cands);
    {
        // Simulated crash: one op applied, the process dies without an end marker.
        let header = exec::header(&store, RunKind::Run, None, None, &plan.ops);
        let ex = Executor::begin(&RealFs, &store, header, plan.ops.clone()).unwrap();
        exec::apply(&RealFs, &ex.ops()[0]).unwrap();
    }
    assert_eq!(env.names(), vec!["a b.txt", "c_d.txt"]);

    assert_eq!(code(&env.run(&["run", "r.toml", "in", "--apply"])), 6);
    assert_eq!(code(&env.run(&["undo", "last"])), 6);
    let o = env.run(&["recover", "--rollback"]);
    assert_eq!(code(&o), 0, "{}", String::from_utf8_lossy(&o.stderr));
    assert!(String::from_utf8_lossy(&o.stderr).contains("1 of 2 operations had been applied"));
    assert_eq!(env.names(), vec!["a_b.txt", "c_d.txt"]);
    assert_eq!(code(&env.run(&["run", "r.toml", "in", "--apply"])), 0);
}

#[test]
fn recover_resume_finishes_the_run() {
    let env = Env::new(&["a_b.txt", "c_d.txt"]);
    let store = Store::open(env.path().join("data")).unwrap();
    let dir = env.path().join("in").canonicalize().unwrap();
    let cands: Vec<Candidate> = ["a_b.txt", "c_d.txt"]
        .iter()
        .map(|f| Candidate::new(dir.join(f), ItemKind::File, Ok(dir.join(f.replace('_', " ")))))
        .collect();
    let plan = plan::build(&RealFs, &cands);
    {
        let header = exec::header(&store, RunKind::Run, None, None, &plan.ops);
        let ex = Executor::begin(&RealFs, &store, header, plan.ops.clone()).unwrap();
        exec::apply(&RealFs, &ex.ops()[0]).unwrap();
    }
    assert_eq!(code(&env.run(&["recover", "--resume"])), 0);
    assert_eq!(env.names(), vec!["a b.txt", "c d.txt"]);
    assert_eq!(code(&env.run(&["undo", "last"])), 0);
    assert_eq!(env.names(), vec!["a_b.txt", "c_d.txt"]);
}

#[test]
fn copy_to_then_undo_and_companions() {
    let env = Env::new(&["a_b.jpg", "a_b.xmp", "c.txt"]);
    let recipe = "schema = 1\nname = \"c\"\n[companions]\n[filter]\nextensions = [\"jpg\"]\n[[step]]\ntype = \"replace\"\nfind = \"_\"\nreplace = \" \"\n";
    std::fs::write(env.path().join("c.toml"), recipe).unwrap();
    let o = env.run(&["run", "c.toml", "in", "--copy-to", "out", "--verify", "--apply"]);
    assert_eq!(code(&o), 0, "{}", String::from_utf8_lossy(&o.stderr));
    let mut out: Vec<String> = std::fs::read_dir(env.path().join("out"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    out.sort();
    assert_eq!(out, vec!["a b.jpg", "a b.xmp"], "the sidecar follows its photo");
    assert_eq!(env.names(), vec!["a_b.jpg", "a_b.xmp", "c.txt"], "originals stay");
    assert_eq!(code(&env.run(&["undo", "last"])), 0);
    assert_eq!(std::fs::read_dir(env.path().join("out")).map(|d| d.count()).unwrap_or(0), 0);
}

#[test]
fn tokens_lists_every_family() {
    let env = Env::new(&["x.txt"]);
    let o = env.run(&["tokens", "in/x.txt"]);
    let s = String::from_utf8_lossy(&o.stdout);
    for h in ["File", "Audio", "Image (EXIF)", "Video", "Hash", "hash.crc32"] {
        assert!(s.contains(h), "{h} missing in {s}");
    }
}
