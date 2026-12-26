//! Drives the real binary.

#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::process::{Command, Output, Stdio};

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

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_edict"));
        c.args(args).current_dir(self.path()).env("EDICT_DATA_DIR", self.path().join("data"));
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    /// Runs with the readers of both outputs gone. Gives the exit code.
    fn run_unread(&self, args: &[&str]) -> Option<i32> {
        let mut child = self.command(args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        drop((child.stdout.take(), child.stderr.take()));
        child.wait().unwrap().code()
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
fn an_undo_that_skips_every_file_says_so() {
    let env = Env::new(&["a_b.txt"]);
    assert_eq!(code(&env.run(&["run", "r.toml", "in", "--apply"])), 0);
    let renamed = env.path().join("in/a b.txt");
    std::fs::rename(&renamed, env.path().join("in/c.txt")).unwrap();
    let o = env.run(&["undo", "last"]);
    let text = String::from_utf8_lossy(&o.stderr);
    assert!(text.contains("nothing undone (0 operations applied, 1 skipped)"), "{text}");
    assert_eq!(code(&o), 5);
    let history = env.run(&["history"]).stdout;
    assert!(String::from_utf8_lossy(&history).contains("nothing applied (undo of "));
    std::fs::rename(env.path().join("in/c.txt"), &renamed).unwrap();
    assert_eq!(code(&env.run(&["undo", "last"])), 0);
    assert_eq!(env.names(), ["a_b.txt"]);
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
fn an_interrupted_rollback_is_finished_not_resumed() {
    let env = Env::new(&["a_b.txt"]);
    let store = Store::open(env.path().join("data")).unwrap();
    let dir = env.path().join("in").canonicalize().unwrap();
    let cands = [Candidate::new(dir.join("a_b.txt"), ItemKind::File, Ok(dir.join("a b.txt")))];
    let header = exec::header(&store, RunKind::Run, None, None, &plan::build(&RealFs, &cands).ops);
    let mut ex = Executor::begin(&RealFs, &store, header, plan::build(&RealFs, &cands).ops).unwrap();
    ex.rollback();
    drop(ex);
    let o = env.run(&["recover", "--resume"]);
    assert_eq!(code(&o), 0, "{}", String::from_utf8_lossy(&o.stderr));
    assert!(String::from_utf8_lossy(&o.stderr).contains("rolling back"));
    assert_eq!(env.names(), vec!["a_b.txt"]);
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
    let o = env.run(&["tokens", "in/x.txt", "--all", "--hash"]);
    let s = String::from_utf8_lossy(&o.stdout);
    for h in ["File", "Audio", "Image (EXIF)", "Video", "Hash", "hash.crc32"] {
        assert!(s.contains(h), "{h} missing in {s}");
    }
}

fn json(o: &Output) -> serde_json::Value {
    serde_json::from_slice(&o.stdout).unwrap()
}

/// The shape the user guide documents.
#[test]
fn json_output_is_one_object_with_plan_and_result() {
    let env = Env::new(&["a_b.txt", "c.txt"]);
    let dry = json(&env.run(&["run", "r.toml", "in", "--format", "json"]));
    let keys = |v: &serde_json::Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    assert_eq!(keys(&dry), ["plan", "result", "unreadable", "version"]);
    assert_eq!(dry["version"], 1);
    assert_eq!(keys(&dry["plan"]), ["adjusted_rows", "changes", "operations", "problems", "rows"]);
    assert_eq!(keys(&dry["plan"]["rows"][0]), ["final_path", "source", "status", "target"]);
    assert_eq!((&dry["plan"]["changes"], &dry["plan"]["rows"][1]["status"]), (&1.into(), &"unchanged".into()));
    assert!(dry["result"].is_null());

    let applied = json(&env.run(&["run", "r.toml", "in", "--apply", "--format", "json"]));
    assert_eq!(applied["plan"], dry["plan"]);
    let result = &applied["result"];
    assert_eq!(keys(result), ["applied", "errors", "reverted", "run_id", "skipped", "status"]);
    assert_eq!((&result["status"], &result["applied"]), (&"complete".into(), &1.into()));
    let history = json(&env.run(&["history", "--format", "json"]));
    assert_eq!(history[0]["run_id"], result["run_id"]);

    let env = Env::new(&["a_b.txt", "a b.txt"]);
    let o = env.run(&["run", "r.toml", "in", "--apply", "--format", "json"]);
    assert_eq!(code(&o), 3);
    assert_eq!((&json(&o)["plan"]["problems"], &json(&o)["result"]), (&1.into(), &serde_json::Value::Null));
}

#[test]
fn a_given_path_that_cannot_be_read_stops_the_run() {
    let env = Env::new(&["a_b.txt"]);
    let o = env.run(&["run", "r.toml", "in", "gone.txt", "--apply", "--format", "json"]);
    assert_eq!(code(&o), 1);
    assert_eq!(env.names(), ["a_b.txt"]);
    assert_eq!(json(&o)["unreadable"][0]["path"], "gone.txt");
    assert!(json(&o)["result"].is_null());
    assert_eq!(code(&env.run(&["run", "r.toml", "in", "gone.txt"])), 1);
}

#[test]
fn only_runs_create_the_data_folder() {
    let env = Env::new(&["a_b.txt"]);
    for args in [&["docs"][..], &["recipe", "validate", "r.toml"], &["tokens", "in/a_b.txt"], &["run", "r.toml", "in"]]
    {
        assert_eq!(code(&env.run(args)), 0, "{args:?}");
        assert!(!env.path().join("data").exists(), "{args:?}");
    }
}

#[test]
fn a_run_ends_well_when_nobody_reads_its_output() {
    let env = Env::new(&["a_b.txt", "c_d.txt"]);
    assert_eq!(env.run_unread(&["docs"]), Some(0));
    assert_eq!(env.run_unread(&["run", "r.toml", "in", "--apply"]), Some(0));
    assert_eq!(env.names(), ["a b.txt", "c d.txt"]);
    assert_eq!(json(&env.run(&["history", "--format", "json"]))[0]["status"], "complete");
    assert_eq!(env.run_unread(&["undo", "last"]), Some(0));
    assert_eq!(env.names(), ["a_b.txt", "c_d.txt"]);
}

#[cfg(unix)]
#[test]
fn tokens_of_an_unreadable_file_are_an_error() {
    let env = Env::new(&[]);
    std::os::unix::fs::symlink("nowhere", env.path().join("in/a.jpg")).unwrap();
    let o = env.run(&["tokens", "in/a.jpg"]);
    assert_eq!(code(&o), 1);
    assert!(String::from_utf8_lossy(&o.stderr).contains("cannot read in/a.jpg"));
}

#[cfg(unix)]
fn interrupt(child: &std::process::Child) {
    assert!(Command::new("kill").args(["-INT", &child.id().to_string()]).status().unwrap().success());
}

/// Ctrl-C right after the undo journal appears: the process ends by itself,
/// no file keeps a temporary name, and "last" continues the same undo.
#[cfg(unix)]
#[test]
fn an_interrupted_undo_can_be_continued() {
    let env = Env::new(&["a_b.txt"]);
    assert_eq!(code(&env.run(&["run", "r.toml", "in", "--apply"])), 0);
    // Pairs that swap names, which takes a temporary name each.
    std::fs::create_dir(env.path().join("swap")).unwrap();
    let names = || -> std::collections::BTreeSet<String> {
        let dir = std::fs::read_dir(env.path().join("swap")).unwrap();
        dir.map(|e| e.unwrap().file_name().into_string().unwrap()).collect()
    };
    for i in 0..1500 {
        std::fs::write(env.path().join(format!("swap/A{i} - B")), "first").unwrap();
        std::fs::write(env.path().join(format!("swap/B - A{i}")), "second").unwrap();
    }
    let before = names();
    let swap = "schema = 1\nname = \"s\"\n[[step]]\ntype = \"swap\"\n";
    std::fs::write(env.path().join("s.toml"), swap).unwrap();
    let o = env.run(&["run", "s.toml", "swap", "--apply"]);
    assert_eq!(code(&o), 0, "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(std::fs::read_to_string(env.path().join("swap/A0 - B")).unwrap(), "second");

    let journals = || std::fs::read_dir(env.path().join("data/journal")).unwrap().count();
    assert_eq!(journals(), 2);
    let mut undo = env.command(&["undo", "last"]).stderr(Stdio::null()).spawn().unwrap();
    while journals() < 3 {
        std::thread::yield_now();
    }
    interrupt(&undo);
    let ended = undo.wait().unwrap();
    assert!(ended.code().is_some(), "killed: {ended}");
    assert_eq!(names(), before, "no temporary names");

    if code(&env.run(&["undo", "last"])) == 0 && env.names() == ["a b.txt"] {
        // The interrupted undo is continued before any older run.
        assert_eq!(code(&env.run(&["undo", "last"])), 0);
    }
    assert_eq!(env.names(), ["a_b.txt"]);
    for i in 0..1500 {
        assert_eq!(std::fs::read_to_string(env.path().join(format!("swap/A{i} - B"))).unwrap(), "first");
    }
}

#[cfg(unix)]
#[test]
fn ctrl_c_while_reading_renames_nothing() {
    use std::io::{BufRead, BufReader};
    let env = Env::new(&["a_b.txt"]);
    // Hashing a terabyte takes long enough.
    std::fs::File::create(env.path().join("in/big_file")).unwrap().set_len(1 << 40).unwrap();
    let recipe = "schema = 1\nname = \"h\"\n[filter]\nwhen = \"exists(hash.crc32)\"\n[[step]]\ntype = \"clear\"\n\
        [[step]]\ntype = \"insert\"\ntext = \"{hash.crc32}\"\n";
    std::fs::write(env.path().join("h.toml"), recipe).unwrap();
    // A hidden file's note is the last output before the reading starts.
    std::fs::write(env.path().join("in/.hidden"), "").unwrap();
    let mut run = env.command(&["run", "h.toml", "in", "--apply"]).stderr(Stdio::piped()).spawn().unwrap();
    let mut lines = BufReader::new(run.stderr.take().unwrap()).lines();
    assert!(lines.next().unwrap().unwrap().contains("hidden"));
    std::thread::sleep(std::time::Duration::from_millis(500));
    interrupt(&run);
    assert_eq!(run.wait().unwrap().code(), Some(1));
    assert!(lines.map_while(Result::ok).any(|l| l == "cancelled"));
    assert_eq!(env.names(), [".hidden", "a_b.txt", "big_file"]);
}
