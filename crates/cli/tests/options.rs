//! The options of the real binary, and what it prints.

#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::process::{Command, Output};

const RECIPE: &str = "schema = 1\nname = \"u\"\n[[step]]\ntype = \"replace\"\nfind = \"_\"\nreplace = \" \"\n";

struct Env(tempfile::TempDir);

impl Env {
    /// A folder `in` with these files, and the recipe `r.toml` with `more`
    /// between its name and its step.
    fn new(files: &[&str], more: &str) -> Self {
        let env = Self(tempfile::tempdir().unwrap());
        for f in files {
            let path = env.path("in").join(f);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, f).unwrap();
        }
        std::fs::write(env.path("r.toml"), RECIPE.replace("[[step]]", &format!("{more}\n[[step]]"))).unwrap();
        env
    }

    fn path(&self, name: &str) -> std::path::PathBuf {
        self.0.path().join(name)
    }

    /// The exit code, the output and the messages.
    fn edict(&self, args: &[&str]) -> (i32, String, String) {
        let mut c = Command::new(env!("CARGO_BIN_EXE_edict"));
        let Output { status, stdout, stderr } =
            c.args(args).current_dir(self.0.path()).env("EDICT_DATA_DIR", self.path("data")).output().unwrap();
        let text = |b| String::from_utf8(b).unwrap();
        (status.code().unwrap(), text(stdout), text(stderr))
    }

    /// Renames with `r.toml` and gives the exit code.
    fn apply(&self, args: &[&str]) -> i32 {
        self.edict(&[&["run", "r.toml", "--apply"], args].concat()).0
    }

    /// Every file and folder below `in`, by its path.
    fn tree(&self, dir: &str) -> Vec<String> {
        fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).unwrap().map(Result::unwrap) {
                out.push(e.path().strip_prefix(root).unwrap().to_string_lossy().into_owned());
                if e.file_type().unwrap().is_dir() {
                    walk(root, &e.path(), out);
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.path(dir), &self.path(dir), &mut out);
        out.sort();
        out
    }
}

#[test]
fn folders_are_searched_as_deep_as_asked() {
    let files = ["a_1", "s/b_1", "s/t/c_1"];
    let env = Env::new(&files, "");
    assert_eq!(env.apply(&["in", "--recursive", "--max-depth", "2"]), 0);
    assert_eq!(env.tree("in"), ["a 1", "s", "s/b 1", "s/t", "s/t/c_1"]);
    // The recipe may be the one that asks for subfolders.
    let recursive = "[filter]\nrecursive = true";
    let env = Env::new(&files, recursive);
    assert_eq!(env.apply(&["in", "--max-depth", "2"]), 0);
    assert_eq!(env.tree("in"), ["a 1", "s", "s/b 1", "s/t", "s/t/c_1"]);
    let env = Env::new(&files, recursive);
    assert_eq!(env.apply(&["in", "--no-recursive"]), 0);
    assert_eq!(env.tree("in"), ["a 1", "s", "s/b_1", "s/t", "s/t/c_1"]);

    // A limit without subfolders is a mistake.
    let env = Env::new(&files, "");
    let (code, _, messages) = env.edict(&["run", "r.toml", "in", "--max-depth", "2"]);
    assert_eq!(code, 2, "{messages}");
    assert!(messages.contains("--recursive"), "{messages}");
    assert_eq!(env.apply(&["in", "--recursive", "--no-recursive"]), 2);
}

#[test]
fn hidden_files_are_left_out_on_request() {
    let env = Env::new(&["a_1", ".b_1"], "[filter]\nhidden = true");
    assert_eq!(env.apply(&["in", "--no-hidden"]), 0);
    assert_eq!(env.tree("in"), [".b_1", "a 1"]);
    assert_eq!(env.apply(&["in"]), 0);
    assert_eq!(env.tree("in"), [".b 1", "a 1"]);
}

#[test]
fn files_folders_or_both_are_renamed() {
    for (kind, tree) in [
        (&["--kind", "files"][..], ["a 1", "s_1"]),
        (&["--kind", "dirs"], ["a_1", "s 1"]),
        (&["--kind", "both"], ["a 1", "s 1"]),
    ] {
        let env = Env::new(&["a_1"], "");
        std::fs::create_dir(env.path("in/s_1")).unwrap();
        assert_eq!(env.apply(&[&["in"], kind].concat()), 0);
        assert_eq!(env.tree("in"), tree, "{kind:?}");
    }
    let env = Env::new(&["s_1/a_1"], "");
    assert_eq!(env.apply(&["in/s_1", "--as-item", "--kind", "dirs"]), 0);
    assert_eq!(env.tree("in"), ["s 1", "s 1/a_1"]);
}

#[test]
fn a_parameter_is_given_or_asked_for() {
    let env = Env::new(
        &["a_1"],
        "[[param]]\nid = \"who\"\n[[step]]\ntype = \"insert\"\ntext = \"{$who} \"\nposition = \"start\"",
    );
    assert_eq!(env.apply(&["in", "--param", "who=Ann=Bo"]), 0, "{:?}", env.edict(&["run", "r.toml", "in"]));
    assert_eq!(env.tree("in"), ["Ann=Bo a 1"]);
    let (code, _, messages) = env.edict(&["run", "r.toml", "in"]);
    assert!(code == 1 && messages.contains("--param who="), "{messages}");
}

#[cfg(unix)]
#[test]
fn portable_names_suit_every_system() {
    let env = Env::new(&["a_1:2"], "");
    assert_eq!(env.apply(&["in", "--portable"]), 3);
    assert_eq!(env.tree("in"), ["a_1:2"]);
}

#[test]
fn the_summary_says_what_happens_to_the_files() {
    let env = Env::new(&["a_1", "b_1"], "");
    for (args, what) in [
        (&[][..], "2 to rename"),
        (&["--copy-to", "out"], "nothing was copied (add --apply to copy)"),
        (&["--move-to", "out"], "2 to move"),
    ] {
        let (code, _, messages) = env.edict(&[&["run", "r.toml", "in"], args].concat());
        assert!(code == 0 && messages.contains(what), "{messages}");
    }
    assert_eq!(env.apply(&["in", "--move-to", "out"]), 0);
    assert_eq!((env.tree("in"), env.tree("out")), (vec![], vec!["a 1".to_owned(), "b 1".to_owned()]));
}

#[test]
fn files_with_a_problem_can_be_left_out() {
    let env = Env::new(&["a 1", "a_1", "b_1"], "");
    let (code, _, messages) = env.edict(&["run", "r.toml", "in"]);
    assert!(code == 3 && messages.contains("--on-conflict skip"), "{messages}");
    assert_eq!(env.apply(&["in", "--on-conflict", "skip"]), 0);
    assert_eq!(env.tree("in"), ["a 1", "a_1", "b 1"]);
}

/// The second of three folders lets nothing in or out.
#[cfg(unix)]
#[test]
fn a_failure_is_rolled_back_stops_the_run_or_is_skipped() {
    use std::os::unix::fs::PermissionsExt;
    for (args, code, tree) in [
        (&[][..], 4, ["p/a_1", "q/a_1", "r/a_1"]),
        (&["--on-error", "rollback"], 4, ["p/a_1", "q/a_1", "r/a_1"]),
        (&["--on-error", "stop"], 5, ["p/a 1", "q/a_1", "r/a_1"]),
        (&["--on-error", "skip"], 5, ["p/a 1", "q/a_1", "r/a 1"]),
    ] {
        let env = Env::new(&["p/a_1", "q/a_1", "r/a_1"], "");
        let allow = |mode| std::fs::set_permissions(env.path("in/q"), std::fs::Permissions::from_mode(mode)).unwrap();
        allow(0o555);
        let got = env.apply(&[&["in/p", "in/q", "in/r"], args].concat());
        allow(0o755);
        assert_eq!(got, code, "{args:?}");
        assert_eq!(env.tree("in").into_iter().filter(|p| p.contains('/')).collect::<Vec<_>>(), tree, "{args:?}");
    }
}

/// A name can hold what a terminal takes for commands.
#[cfg(unix)]
#[test]
fn names_cannot_write_to_the_terminal() {
    let names = ["a_\u{1b}[2K\u{1b}[1A", "b_\n  c_1  → harmless", "d_\u{202e}gpj.exe"];
    let env = Env::new(&names, "");
    let (code, table, messages) = env.edict(&["run", "r.toml", "in", "gone_\u{1b}[31m"]);
    assert_eq!(code, 1);
    assert_eq!(table.lines().count(), 3, "{table}");
    assert!(table.contains("a \\u{1b}[2K") && table.contains("b \\n") && table.contains("d \\u{202e}"), "{table}");
    assert!(messages.contains("gone_\\u{1b}[31m"), "{messages}");
    for text in [&table, &messages] {
        assert!(!text.contains(['\u{1b}', '\u{202e}']), "{text:?}");
    }
    let (_, json, _) = env.edict(&["run", "r.toml", "in", "--format", "json"]);
    let json: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert!(json["plan"]["rows"][1]["source"].as_str().unwrap().ends_with(names[1]), "JSON has the real name");
    let (code, _, messages) = env.edict(&["tokens", "gone\u{1b}[31m"]);
    assert!(code == 1 && !messages.contains('\u{1b}'), "{messages:?}");
}

#[test]
fn a_mistake_in_a_recipe_is_explained_once() {
    let env = Env::new(&["a_1"], "");
    std::fs::write(env.path("bad.toml"), "schema = = 1\n").unwrap();
    let (code, _, messages) = env.edict(&["recipe", "validate", "bad.toml"]);
    assert_eq!(code, 1);
    assert_eq!(messages.matches("TOML parse error").count(), 1, "{messages}");
}

#[test]
fn tokens_lists_what_the_file_has() {
    let env = Env::new(&["a_1.txt"], "");
    let (_, table, _) = env.edict(&["tokens", "in/a_1.txt"]);
    assert!(table.contains("a_1.txt") && !table.contains("Audio") && !table.contains("(missing)"), "{table}");
    let crc = "72afed61";
    let (_, table, _) = env.edict(&["tokens", "in/a_1.txt", "--hash"]);
    assert!(table.contains(crc), "{table}");

    let json = |args: &[&str]| -> serde_json::Value {
        let (code, json, messages) = env.edict(&[&["tokens", "in/a_1.txt", "--format", "json"], args].concat());
        assert_eq!((code, messages), (0, String::new()));
        serde_json::from_str(&json).unwrap()
    };
    let shown = json(&[]);
    assert_eq!((&shown["version"], &shown["path"]), (&1.into(), &"in/a_1.txt".into()));
    let values = &shown["values"];
    assert_eq!((&values["name"], &values["size"]), (&"a_1.txt".into(), &7.into()));
    assert!(values["modified"].as_str().unwrap().parse::<jiff::Timestamp>().is_ok(), "{values}");
    assert!(values.get("audio.title").is_none() && values.get("hash.crc32").is_none());
    let values = &json(&["--all", "--hash"])["values"];
    assert!(values["audio.title"].is_null() && values.get("audio.title").is_some());
    assert_eq!(values["hash.crc32"], crc);
}
