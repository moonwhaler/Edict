//! What the user works on: the files, what is left out of them, the recipe
//! and the rules a run keeps. No UI in here. A copy of a session is an undo
//! step, and the saved workspace and the preview job are built from it.

use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use edict_engine::fault::Fault;
use edict_engine::files::read_text;
use edict_engine::names::NameRules;
use edict_engine::plan::ConflictPolicy;
use edict_engine::recipe::{self, Issue, Recipe, RecipeError};
use serde::{Deserialize, Serialize};

use crate::persist::{EncodedPath, Workspace};
use crate::worker::{Inputs, Job};

/// How a run treats clashes, and whose rules names must follow. Kept with the
/// app's settings, not with the recipe.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Checks {
    /// 0 shows a problem, 1 keeps the old name, 2 adds a number.
    pub policy: i32,
    pub portable: bool,
}

#[derive(Debug, Clone)]
pub struct Session {
    inputs: Arc<Inputs>,
    excluded: Arc<HashSet<PathBuf>>,
    /// Files taken off the list (they get no counter number).
    removed: Arc<HashSet<PathBuf>>,
    /// New names typed by hand, by file.
    manual: Arc<HashMap<PathBuf, String>>,
    pub recipe: Recipe,
    pub selected_step: i32,
    params: HashMap<String, String>,
    /// The recipe's file; none for a recipe without one.
    source: Option<PathBuf>,
    /// The text the recipe came from: its comments and unknown keys survive.
    original: Option<String>,
    /// What [`Session::text`] gave when the recipe was last opened or saved.
    saved: Option<String>,
    /// The text of the recipe's file when it was last read or written.
    on_disk: Option<String>,
    /// What [`Session::text`] gave for a starter just opened: until it is
    /// changed there is nothing to lose.
    starter: Option<String>,
    /// Tells the recipes opened one after the other apart.
    document: u64,
    pub checks: Checks,
    generation: u64,
    scan_epoch: u64,
}

impl Session {
    pub fn new(checks: Checks) -> Self {
        let mut s = Self {
            inputs: Arc::default(),
            excluded: Arc::default(),
            removed: Arc::default(),
            manual: Arc::default(),
            recipe: Recipe::new(""),
            selected_step: -1,
            params: HashMap::new(),
            source: None,
            original: None,
            saved: None,
            on_disk: None,
            starter: None,
            document: 0,
            checks,
            generation: 0,
            scan_epoch: 0,
        };
        s.saved = s.text().ok();
        s
    }

    /// The session `workspace` holds; with an empty recipe when it holds none.
    pub fn restore(workspace: Workspace, checks: Checks) -> Self {
        let mut s = Self::new(checks);
        let w = workspace;
        s.inputs = Arc::new(w.inputs);
        s.excluded = Arc::new(w.excluded.into_iter().collect());
        s.removed = Arc::new(w.removed.into_iter().collect());
        s.manual = Arc::new(w.manual.into_iter().map(|(p, name)| (p.0, name)).collect());
        s.params = w.params;
        // Version 1.0.0 wrote "starter:<name>" here for a built-in recipe.
        let source = w.recipe_source.map(|p| p.0).filter(|p| !p.as_os_str().to_string_lossy().starts_with("starter:"));
        if !w.recipe_text.is_empty()
            && let Ok(loaded) = recipe::parse_with_base(&w.recipe_text, source.as_deref().and_then(Path::parent))
        {
            s.recipe = loaded.recipe;
            s.source = source;
            s.original = w.recipe_original;
            s.saved = if w.dirty { w.recipe_saved } else { s.text().ok() };
            s.on_disk = w.recipe_on_disk;
        }
        s
    }

    pub fn workspace(&self) -> Workspace {
        // Every field by name: a new one can't be forgotten here.
        let Self {
            inputs,
            excluded,
            removed,
            manual,
            recipe,
            selected_step: _,
            params,
            source,
            original,
            saved,
            on_disk,
            starter: _,
            document: _,
            checks: _,
            generation: _,
            scan_epoch: _,
        } = self;
        Workspace {
            inputs: (**inputs).clone(),
            excluded: excluded.iter().cloned().collect(),
            removed: removed.iter().cloned().collect(),
            manual: manual.iter().map(|(p, n)| (EncodedPath(p.clone()), n.clone())).collect(),
            recipe_text: recipe::save("", recipe).unwrap_or_default(),
            recipe_source: source.clone().map(EncodedPath),
            recipe_original: original.clone(),
            recipe_saved: saved.clone(),
            recipe_on_disk: on_disk.clone(),
            dirty: self.dirty(),
            params: params.clone(),
        }
    }

    /// The preview job for this state.
    pub fn job(&self, focus: Option<PathBuf>, stop_after: Option<usize>) -> Job {
        Job {
            generation: self.generation,
            scan_epoch: self.scan_epoch,
            inputs: self.inputs.clone(),
            recipe: Arc::new(self.recipe.clone()),
            params: self.params.clone(),
            policy: match self.checks.policy {
                1 => ConflictPolicy::Skip,
                2 => ConflictPolicy::Suffix,
                _ => ConflictPolicy::Fail,
            },
            rules: if self.checks.portable { NameRules::Portable } else { NameRules::CurrentOs },
            excluded: self.excluded.clone(),
            removed: self.removed.clone(),
            manual: self.manual.clone(),
            focus,
            stop_after,
        }
    }

    /// Counts up with every change, so a preview can tell which state it shows.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Marks earlier previews as outdated; `rescan` also what was read from
    /// the disk.
    pub fn touch(&mut self, rescan: bool) {
        self.generation += 1;
        if rescan {
            self.rescan();
        }
    }

    /// Marks what was read from the disk as outdated; the preview still shows
    /// this state.
    pub fn rescan(&mut self) {
        self.scan_epoch += 1;
    }

    /// Goes to another state of this session. The counters go on.
    pub fn go_to(&mut self, state: Session) {
        let steps = state.recipe.steps.len() as i32;
        *self = Session {
            generation: self.generation,
            scan_epoch: self.scan_epoch,
            selected_step: if state.selected_step < steps { state.selected_step } else { -1 },
            ..state
        };
        self.read_lookups();
    }

    // Files

    pub fn inputs(&self) -> &Inputs {
        &self.inputs
    }

    /// Adds files and folders. What was taken off the list comes back when it
    /// is added again.
    pub fn add_paths(&mut self, paths: &[PathBuf]) {
        let known: HashSet<&PathBuf> = self.inputs.paths.iter().collect();
        let mut added: HashSet<&Path> = HashSet::new();
        let new: Vec<PathBuf> =
            paths.iter().filter(|p| added.insert(p.as_path()) && !known.contains(p)).cloned().collect();
        Arc::make_mut(&mut self.inputs).paths.extend(new);
        Arc::make_mut(&mut self.removed).retain(|p| !p.ancestors().any(|a| added.contains(a)));
    }

    /// Lists these files and folders, and nothing of before.
    pub fn replace_paths(&mut self, paths: &[PathBuf]) {
        self.clear_files();
        self.add_paths(paths);
    }

    pub fn clear_files(&mut self) {
        Arc::make_mut(&mut self.inputs).paths.clear();
        self.excluded = Arc::default();
        self.removed = Arc::default();
        self.manual = Arc::default();
    }

    pub fn set_recursive(&mut self, recursive: bool) {
        Arc::make_mut(&mut self.inputs).recursive = recursive;
    }

    pub fn is_excluded(&self, path: &Path) -> bool {
        self.excluded.contains(path)
    }

    pub fn exclude(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        Arc::make_mut(&mut self.excluded).extend(paths);
    }

    pub fn include(&mut self, paths: &[PathBuf]) {
        let excluded = Arc::make_mut(&mut self.excluded);
        for p in paths {
            excluded.remove(p);
        }
    }

    /// Takes files off the list.
    pub fn remove(&mut self, paths: &[PathBuf]) {
        let gone: HashSet<&PathBuf> = paths.iter().collect();
        Arc::make_mut(&mut self.inputs).paths.retain(|p| !gone.contains(p));
        // Also those added themselves: their folder may be on the list too.
        Arc::make_mut(&mut self.removed).extend(paths.iter().cloned());
    }

    /// Lists each of these files and folders under its path on disk, and takes
    /// those without one off the list.
    pub fn relist(&mut self, on_disk: &HashMap<PathBuf, Option<PathBuf>>) {
        let paths = &mut Arc::make_mut(&mut self.inputs).paths;
        *paths = paths.drain(..).filter_map(|p| on_disk.get(&p).cloned().unwrap_or(Some(p))).collect();
    }

    pub fn typed_names(&self) -> &HashMap<PathBuf, String> {
        &self.manual
    }

    /// Gives a file a name typed by hand, or its recipe name again.
    pub fn set_name(&mut self, path: PathBuf, name: Option<String>) {
        let manual = Arc::make_mut(&mut self.manual);
        match name {
            Some(name) => manual.insert(path, name),
            None => manual.remove(&path),
        };
    }

    /// Follows the files a run or an undo moved. A typed name has done its job
    /// once a run gave it to its file: these are returned, by the path the file
    /// had before.
    pub fn follow(&mut self, moves: &Moves, names_used: bool) -> HashMap<PathBuf, String> {
        let follow = |paths: &HashSet<PathBuf>| Arc::new(paths.iter().map(|p| moves.follow(p)).collect());
        self.excluded = follow(&self.excluded);
        self.removed = follow(&self.removed);
        for p in &mut Arc::make_mut(&mut self.inputs).paths {
            *p = moves.follow(p);
        }
        let (used, kept): (HashMap<_, _>, HashMap<_, _>) =
            self.manual.iter().map(|(p, n)| (p.clone(), n.clone())).partition(|(p, _)| names_used && moves.renamed(p));
        self.manual = Arc::new(kept.into_iter().map(|(p, name)| (moves.follow(&p), name)).collect());
        used
    }

    /// Gives a file its typed name back, unless it has a newer one.
    pub fn restore_name(&mut self, path: PathBuf, name: String) {
        Arc::make_mut(&mut self.manual).entry(path).or_insert(name);
    }

    // Recipe

    /// The folder the recipe's lookup files are relative to.
    fn base(&self) -> Option<&Path> {
        self.source.as_deref().and_then(Path::parent)
    }

    /// Tells the recipes opened one after the other apart.
    pub fn document(&self) -> u64 {
        self.document
    }

    pub fn source(&self) -> Option<&Path> {
        self.source.as_deref()
    }

    pub fn original(&self) -> Option<&str> {
        self.original.as_deref()
    }

    /// The text a save writes.
    pub fn text(&self) -> Result<String, RecipeError> {
        recipe::save(self.original.as_deref().unwrap_or(""), &self.recipe)
    }

    /// Whether the recipe differs from the one last opened or saved.
    pub fn dirty(&self) -> bool {
        self.saved.is_none() || self.saved != self.text().ok()
    }

    /// What keeps the recipe from running: the same checks as for a file with
    /// the text a save would write, so settings this version doesn't know count
    /// for as long as they are part of the recipe.
    pub fn issues(&self) -> Vec<Issue> {
        self.text().and_then(|text| recipe::parse_with_base(&text, self.base())).map_or_else(
            |e| vec![Issue::blocking("", Fault::NotARecipe(e.to_string()))],
            |l| l.issues.into_iter().filter(|i| i.blocks_run).collect(),
        )
    }

    /// Whether the recipe has edits that opening another one loses.
    pub fn unsaved(&self) -> bool {
        self.dirty() && (self.starter.is_none() || self.starter != self.text().ok())
    }

    /// Whether the recipe's file is no longer the one it was opened from or
    /// saved to. A file that is gone is not: a save writes it again.
    pub fn changed_on_disk(&self) -> bool {
        let (Some(file), Some(known)) = (&self.source, &self.on_disk) else { return false };
        match read_text(file) {
            Ok(text) => text != *known,
            Err(e) => e.kind() != ErrorKind::NotFound,
        }
    }

    /// Replaces the recipe. One without an `origin` (its text, and its file if
    /// it has one) counts as never saved.
    pub fn open(&mut self, recipe: Recipe, origin: Option<(String, Option<PathBuf>)>, selected_step: i32) {
        let opened = origin.is_some();
        self.generation += 1;
        self.document = self.generation;
        self.recipe = recipe;
        self.selected_step = selected_step;
        self.params.clear();
        (self.original, self.source) = origin.map_or((None, None), |(text, file)| (Some(text), file));
        self.on_disk = self.original.clone().filter(|_| self.source.is_some());
        let text = self.text().ok();
        (self.saved, self.starter) = if opened { (text, None) } else { (None, text) };
    }

    /// Opens an empty recipe. It has no name until it is saved.
    pub fn open_new(&mut self) {
        self.open(Recipe::new(""), None, -1);
        self.saved = self.text().ok();
    }

    /// Takes over recipe text as typed. Fails, and changes nothing, when it is
    /// no recipe.
    pub fn set_text(&mut self, text: &str) -> Result<(), RecipeError> {
        self.recipe = recipe::parse_with_base(text, self.base())?.recipe;
        self.original = Some(text.to_owned());
        if self.selected_step >= self.recipe.steps.len() as i32 {
            self.selected_step = -1;
        }
        Ok(())
    }

    pub fn param(&self, id: &str) -> Option<&String> {
        self.params.get(id)
    }

    pub fn set_param(&mut self, id: String, value: String) {
        self.params.insert(id, value);
    }

    /// `text` (see [`Session::text`]) was written to `file`.
    pub fn saved_as(&mut self, file: PathBuf, text: String) {
        self.source = Some(file);
        self.on_disk = Some(text.clone());
        self.original = Some(text);
        self.saved = self.text().ok();
        self.starter = None;
        self.read_lookups();
    }

    /// Reads the recipe's lookup files from the folder it is in.
    fn read_lookups(&mut self) {
        if let Ok(loaded) = self.text().and_then(|text| recipe::parse_with_base(&text, self.base())) {
            self.recipe = loaded.recipe;
        }
    }

    /// An earlier or later state of the recipe `other` was just saved from
    /// belongs to the same file.
    pub fn share_file(&mut self, other: &Session) {
        if self.document == other.document {
            self.source.clone_from(&other.source);
            self.saved.clone_from(&other.saved);
            self.on_disk.clone_from(&other.on_disk);
            self.starter = None;
        }
    }
}

/// Renames that took effect, in order, ready for following many paths.
pub struct Moves<'a> {
    list: &'a [(PathBuf, PathBuf)],
    /// Where in the list each path is moved, ascending.
    from: HashMap<&'a Path, Vec<usize>>,
}

impl<'a> Moves<'a> {
    pub fn new(list: &'a [(PathBuf, PathBuf)]) -> Self {
        let mut from: HashMap<&Path, Vec<usize>> = HashMap::new();
        for (i, (source, _)) in list.iter().enumerate() {
            from.entry(source).or_default().push(i);
        }
        Self { list, from }
    }

    fn renamed(&self, path: &Path) -> bool {
        self.from.contains_key(path)
    }

    /// Where `path` is after all moves, its own and those of its folders.
    pub fn follow(&self, path: &Path) -> PathBuf {
        let mut path = path.to_path_buf();
        let mut done = 0;
        loop {
            let next = path
                .ancestors()
                .filter_map(|a| {
                    let moves = self.from.get(a)?;
                    Some((*moves.get(moves.partition_point(|&i| i < done))?, a))
                })
                .min_by_key(|(i, _)| *i);
            let Some((i, moved)) = next else { return path };
            let to = &self.list[i].1;
            path = match path.strip_prefix(moved) {
                Ok(rest) if rest != Path::new("") => to.join(rest),
                _ => to.clone(),
            };
            done = i + 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "schema = 1\nname = \"t\"\n# mine\n[[param]]\nid = \"who\"\n[[step]]\ntype = \"number\"\n";

    fn opened(text: &str, file: Option<&str>) -> Session {
        let mut s = Session::new(Checks::default());
        s.open(recipe::parse(text).unwrap().recipe, Some((text.to_owned(), file.map(PathBuf::from))), -1);
        s
    }

    #[test]
    fn moves_are_followed_through_chains_swaps_and_folders() {
        let m = |list: &[(&str, &str)]| -> Vec<(PathBuf, PathBuf)> {
            list.iter().map(|(a, b)| (a.into(), b.into())).collect()
        };
        let follow = |list: &[(&str, &str)], p: &str| Moves::new(&m(list)).follow(Path::new(p));
        let swap = [("/a", "/tmp1"), ("/b", "/a"), ("/tmp1", "/b")];
        assert_eq!(follow(&swap, "/a"), Path::new("/b"));
        assert_eq!(follow(&swap, "/b"), Path::new("/a"));
        // A file first, then its folder, then a folder above that.
        let nested = [("/p/q/x", "/p/q/y"), ("/p/q", "/p/r"), ("/p", "/s")];
        assert_eq!(follow(&nested, "/p/q/x"), Path::new("/s/r/y"));
        assert_eq!(follow(&nested, "/p/q/z"), Path::new("/s/r/z"));
        assert_eq!(follow(&nested, "/p/q"), Path::new("/s/r"));
        // A move is over once it is done: a later file of that name stays.
        assert_eq!(follow(&[("/b", "/c"), ("/a", "/b")], "/a"), Path::new("/b"));
        assert_eq!(follow(&nested, "/other/q/x"), Path::new("/other/q/x"));
    }

    #[test]
    fn twenty_thousand_files_are_added_and_followed_in_no_time() {
        let files: Vec<PathBuf> = (0..20_000).map(|i| PathBuf::from(format!("/some/folder/{i}.jpg"))).collect();
        let moves: Vec<_> = files.iter().map(|p| (p.clone(), p.with_extension("jpeg"))).collect();
        let started = std::time::Instant::now();
        let mut s = Session::new(Checks::default());
        s.add_paths(&files);
        s.add_paths(&files);
        s.exclude(files.iter().cloned());
        s.follow(&Moves::new(&moves), true);
        assert_eq!(s.inputs().paths.len(), files.len());
        assert_eq!(s.inputs().paths[7], Path::new("/some/folder/7.jpeg"));
        assert!(s.is_excluded(Path::new("/some/folder/19999.jpeg")));
        assert!(started.elapsed().as_secs() < 3, "{:?}", started.elapsed());
    }

    #[test]
    fn typed_names_stay_with_their_files_until_used() {
        let moves = [(PathBuf::from("/d/a"), PathBuf::from("/d/b")), (PathBuf::from("/d"), PathBuf::from("/e"))];
        let mut s = Session::new(Checks::default());
        s.set_name("/d/a".into(), Some("b".into()));
        s.set_name("/d/other".into(), Some("typed".into()));
        let mut undone = s.clone();
        let used = s.follow(&Moves::new(&moves), true);
        assert_eq!(used, HashMap::from([(PathBuf::from("/d/a"), "b".to_owned())]));
        assert_eq!(*s.typed_names(), HashMap::from([(PathBuf::from("/e/other"), "typed".to_owned())]));
        undone.follow(&Moves::new(&moves), false);
        assert_eq!(undone.typed_names().get(Path::new("/e/b")).map(String::as_str), Some("b"));
    }

    #[test]
    fn a_session_survives_saving_and_loading() {
        let dir = tempfile::tempdir().unwrap();
        let root = edict_engine::scan::canonicalize(dir.path()).unwrap();
        for n in ["a", "b"] {
            std::fs::write(root.join(n), "").unwrap();
        }
        #[cfg(unix)]
        let odd = {
            use std::os::unix::ffi::OsStrExt;
            root.join(std::ffi::OsStr::from_bytes(b"caf\xe9.txt"))
        };
        #[cfg(not(unix))]
        let odd = root.join("cafe.txt");
        std::fs::write(&odd, "").unwrap();
        let mut s = opened(TEXT, None);
        s.saved_as(odd.with_extension("toml"), TEXT.to_owned());
        s.add_paths(&[root.join("a"), odd.clone()]);
        s.set_recursive(true);
        s.exclude([odd.clone()]);
        s.remove(&[root.join("b"), odd.with_extension("x")]);
        s.set_name(odd.clone(), Some("cafe.txt".into()));
        s.set_param("who".into(), "me".into());
        s.recipe.name = "changed".into();

        let dirs = crate::persist::Dirs { config: root.join("config"), data: root.join("data") };
        let json = serde_json::to_string(&s.workspace()).unwrap();
        edict_engine::files::write_atomic(&dirs.workspace(), &json).unwrap();
        let loaded = crate::persist::load_workspace(&dirs);
        assert_eq!(loaded.damaged, None);
        let Session {
            inputs,
            excluded,
            removed,
            manual,
            recipe,
            selected_step,
            params,
            source,
            original,
            saved,
            on_disk,
            starter: _,  // a new start asks
            document: _, // tells states of one run of the app apart
            checks,
            generation: _,
            scan_epoch: _,
        } = Session::restore(loaded.value, s.checks);
        assert_eq!(inputs, s.inputs);
        assert_eq!(excluded, s.excluded);
        assert_eq!(removed, s.removed);
        assert_eq!(manual, s.manual);
        assert_eq!(recipe::save("", &recipe).unwrap(), recipe::save("", &s.recipe).unwrap());
        assert_eq!(selected_step, -1, "no step is open at the start");
        assert_eq!(params, s.params);
        assert_eq!(source, s.source);
        assert_eq!(original, s.original);
        assert_eq!(saved, s.saved);
        assert_eq!(on_disk, s.on_disk);
        assert_eq!(checks, s.checks, "comes with the settings");
    }

    #[test]
    fn a_workspace_of_version_1_0_1_loads() {
        let dir = tempfile::tempdir().unwrap();
        let file = edict_engine::scan::canonicalize(dir.path()).unwrap().join("a b.txt");
        std::fs::write(&file, "").unwrap();
        let path = serde_json::to_string(&file).unwrap();
        for dirty in [true, false] {
            let json = format!(
                r##"{{"inputs":{{"paths":[{path}],"recursive":true,"hidden":false}},"excluded":[{path}],"manual":[[{path},"n.txt"]],
                "recipe_text":"schema = 1\nname = \"t\"\n","recipe_source":"/r/t.toml","recipe_original":"# c\nschema = 1\nname = \"t\"\n","dirty":{dirty},"params":{{"a":"b"}}}}"##
            );
            let s = Session::restore(serde_json::from_str(&json).unwrap(), Checks::default());
            assert_eq!(s.inputs().paths, std::slice::from_ref(&file));
            assert!(s.inputs().recursive && s.is_excluded(&file));
            assert_eq!(s.typed_names()[&file], "n.txt");
            assert_eq!(s.recipe.name, "t");
            assert_eq!(s.source(), Some(Path::new("/r/t.toml")));
            assert!(s.text().unwrap().starts_with("# c"));
            assert_eq!(s.param("a").map(String::as_str), Some("b"));
            assert_eq!(s.dirty(), dirty);
        }
    }

    #[test]
    fn dirty_means_different_from_the_file() {
        let mut s = opened(TEXT, Some("/r/t.toml"));
        assert!(!s.dirty());
        let before = s.clone();
        s.recipe.steps.clear();
        assert!(s.dirty());
        s.recipe = before.recipe.clone();
        assert!(!s.dirty(), "changed back by hand");
        s.recipe.steps.clear();
        let text = s.text().unwrap();
        s.saved_as("/r/t.toml".into(), text);
        assert!(!s.dirty());
        let mut earlier = before;
        earlier.share_file(&s);
        assert!(earlier.dirty(), "the file holds the later state");
    }

    #[test]
    fn files_taken_off_come_back_when_added_again() {
        let mut s = Session::new(Checks::default());
        s.add_paths(&["/d".into(), "/f".into(), "/f".into()]);
        assert_eq!(s.inputs().paths.len(), 2);
        s.remove(&["/d/a".into(), "/d/b".into(), "/f".into()]);
        assert_eq!(s.inputs().paths, [PathBuf::from("/d")]);
        assert_eq!(s.removed.len(), 3);
        s.add_paths(&["/d/a".into(), "/f".into()]);
        assert_eq!(*s.removed, HashSet::from([PathBuf::from("/d/b")]));
        s.add_paths(&["/d".into()]);
        assert!(s.removed.is_empty());
    }

    #[test]
    fn saving_finds_lookup_files_next_to_the_recipe() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.csv"), "x,y\n").unwrap();
        let text = "schema = 1\nname = \"x\"\n[[lookup]]\nname = \"a\"\nfile = \"a.csv\"\n";
        let mut s = opened(text, None);
        let mut earlier = s.clone();
        assert_eq!(s.issues().len(), 1);
        s.saved_as(dir.path().join("r.toml"), s.text().unwrap());
        assert!(s.issues().is_empty(), "{:?}", s.issues());
        assert_eq!(s.recipe.tables()["a"].get("x"), Some("y"));
        earlier.share_file(&s);
        s.go_to(earlier);
        assert_eq!(s.recipe.tables()["a"].get("x"), Some("y"));
    }
}
