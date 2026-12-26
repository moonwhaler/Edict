//! Settings, workspace and the per-user folders.

use std::collections::HashMap;
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};

use edict_engine::branding::APP_NAME;
use edict_engine::files::write_atomic;
use edict_engine::pathenc;
use serde::{Deserialize, Serialize};

use crate::session::Checks;
use crate::worker::Inputs;

/// Overrides the config folder (tests, portable installs).
pub const CONFIG_DIR_ENV: &str = "EDICT_CONFIG_DIR";

pub struct Dirs {
    pub config: PathBuf,
    pub data: PathBuf,
}

impl Dirs {
    pub fn locate() -> Option<Self> {
        let data = edict_engine::store::Store::default_location()?;
        let config = match std::env::var_os(CONFIG_DIR_ENV) {
            Some(d) => PathBuf::from(d),
            None => directories::ProjectDirs::from("", "", APP_NAME)?.config_dir().to_path_buf(),
        };
        Some(Self { config, data })
    }

    pub fn recipes(&self) -> PathBuf {
        self.config.join("recipes")
    }

    pub fn presets(&self) -> PathBuf {
        self.config.join("presets")
    }

    pub fn settings(&self) -> PathBuf {
        self.config.join("settings.toml")
    }

    pub fn workspace(&self) -> PathBuf {
        self.data.join("workspace.json")
    }
}

fn fifty() -> usize {
    50
}

/// A path in a saved file. Names that are no valid Unicode survive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncodedPath(#[serde(with = "pathenc")] pub PathBuf);

/// The same for a list of paths.
pub mod paths {
    use serde::{Deserializer, Serializer};

    use super::*;

    pub fn serialize<S: Serializer>(paths: &[PathBuf], s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(paths.iter().map(|p| EncodedPath(p.clone())))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<PathBuf>, D::Error> {
        Ok(Vec::<EncodedPath>::deserialize(d)?.into_iter().map(|p| p.0).collect())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// 0 = follow the system, 1 = light, 2 = dark.
    #[serde(default)]
    pub theme: i32,
    #[serde(default = "fifty")]
    pub keep_runs: usize,
    /// Folders added recently, newest first.
    #[serde(default, with = "paths")]
    pub recent: Vec<PathBuf>,
    #[serde(default)]
    pub layout: Layout,
    /// 0 compact, 1 comfortable, 2 spacious.
    #[serde(default = "comfortable")]
    pub density: i32,
    /// Code of the chosen language; empty for the system's.
    #[serde(default)]
    pub language: String,
}

fn comfortable() -> i32 {
    1
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: 0,
            keep_runs: fifty(),
            recent: Vec::new(),
            layout: Layout::default(),
            density: 1,
            language: String::new(),
        }
    }
}

/// Pane sizes and the window size, remembered between starts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    /// Share of the window width taken by the recipe panel.
    pub recipe_ratio: f32,
    /// Whether the recipe panel is shown in a narrow window.
    pub recipe_open_narrow: bool,
    /// Logical size of the (not maximized) window.
    pub window: Option<(u32, u32)>,
    pub maximized: bool,
    /// 0 Simple, 1 Workbench (the mode used last).
    pub mode: i32,
    /// Share of the Workbench body taken by the inspector.
    pub workbench_ratio: f32,
    /// The one-time Workbench hint was shown.
    pub workbench_hint_seen: bool,
}

impl Layout {
    pub const DEFAULT_RATIO: f32 = 0.34;

    /// Values from an edited or old settings file, made safe to use.
    pub fn sanitized(mut self) -> Self {
        if !self.recipe_ratio.is_finite() {
            self.recipe_ratio = Self::DEFAULT_RATIO;
        }
        self.recipe_ratio = self.recipe_ratio.clamp(0.15, 0.85);
        if !self.workbench_ratio.is_finite() {
            self.workbench_ratio = 0.45;
        }
        self.workbench_ratio = self.workbench_ratio.clamp(0.15, 0.85);
        self.mode = self.mode.clamp(0, 1);
        self.window = self.window.filter(|&(w, h)| (640..=16384).contains(&w) && (480..=16384).contains(&h));
        self
    }
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            recipe_ratio: Self::DEFAULT_RATIO,
            recipe_open_narrow: true,
            window: None,
            maximized: false,
            mode: 0,
            workbench_ratio: 0.45,
            workbench_hint_seen: false,
        }
    }
}

impl Settings {
    pub const MAX_RECENT: usize = 6;

    pub fn remember(&mut self, folder: &Path) {
        self.recent.retain(|p| p != folder);
        self.recent.insert(0, folder.to_path_buf());
        self.recent.truncate(Self::MAX_RECENT);
    }
}

/// Days a run is kept regardless of the run count.
pub const KEEP_DAYS: u32 = 30;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Workspace {
    #[serde(default)]
    pub inputs: Inputs,
    #[serde(default, with = "paths")]
    pub excluded: Vec<PathBuf>,
    /// Files taken off the list.
    #[serde(default, with = "paths")]
    pub removed: Vec<PathBuf>,
    /// New names typed by hand: (file, name).
    #[serde(default)]
    pub manual: Vec<(EncodedPath, String)>,
    /// The recipe as edited (TOML), even if unsaved.
    #[serde(default)]
    pub recipe_text: String,
    /// Its file.
    #[serde(default)]
    pub recipe_source: Option<EncodedPath>,
    /// The source's text when loaded, to keep comments when saving.
    #[serde(default)]
    pub recipe_original: Option<String>,
    /// The recipe's text when it was last opened or saved.
    #[serde(default)]
    pub recipe_saved: Option<String>,
    /// The text of its file when it was last read or written.
    #[serde(default)]
    pub recipe_on_disk: Option<String>,
    #[serde(default)]
    pub dirty: bool,
    #[serde(default)]
    pub params: HashMap<String, String>,
}

/// Writes files one after the other on a thread of its own.
pub struct Saver(Sender<Request>);

enum Request {
    Write(PathBuf, String),
    Flush(Sender<()>),
}

impl Saver {
    pub fn spawn(on_error: impl Fn(io::Error) + Send + 'static) -> Self {
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("save".into())
            .spawn(move || {
                for request in rx {
                    match request {
                        Request::Write(path, text) => {
                            if let Err(e) = write_atomic(&path, &text) {
                                on_error(e);
                            }
                        }
                        Request::Flush(done) => {
                            let _ = done.send(());
                        }
                    }
                }
            })
            .expect("spawn save thread");
        Self(tx)
    }

    pub fn write(&self, path: PathBuf, text: String) {
        let _ = self.0.send(Request::Write(path, text));
    }

    /// Waits until everything is written.
    pub fn flush(&self) {
        let (tx, rx) = channel();
        let _ = self.0.send(Request::Flush(tx));
        let _ = rx.recv();
    }
}

/// A file's content, or the default for a missing or damaged one.
#[derive(Debug, Default)]
pub struct Loaded<T> {
    pub value: T,
    /// Where the damaged file was put.
    pub damaged: Option<PathBuf>,
}

fn load<T: Default>(path: &Path, parse: impl Fn(&str) -> Option<T>) -> Loaded<T> {
    let value = match std::fs::read(path) {
        Ok(bytes) => std::str::from_utf8(&bytes).ok().and_then(parse),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Some(T::default()),
        Err(_) => None,
    };
    let damaged = value.is_none().then(|| set_aside(path));
    Loaded { value: value.unwrap_or_default(), damaged }
}

/// Keeps a file that can't be read under another name. Gives its path.
fn set_aside(path: &Path) -> PathBuf {
    let mut bad = path.as_os_str().to_owned();
    bad.push(".bad");
    let bad = PathBuf::from(bad);
    if std::fs::rename(path, &bad).is_ok() { bad } else { path.to_path_buf() }
}

/// The settings file: the settings and the checks in one table.
#[derive(Default, Serialize, Deserialize)]
struct SettingsFile {
    #[serde(flatten)]
    settings: Settings,
    #[serde(flatten)]
    checks: Checks,
}

pub fn load_settings(d: &Dirs) -> Loaded<(Settings, Checks)> {
    let l = load(&d.settings(), |t| toml::from_str::<SettingsFile>(t).ok());
    Loaded { value: (l.value.settings, l.value.checks), damaged: l.damaged }
}

pub fn settings_text(settings: &Settings, checks: Checks) -> io::Result<String> {
    toml::to_string(&SettingsFile { settings: settings.clone(), checks }).map_err(io::Error::other)
}

/// Takes the lock of the window that keeps the workspace: held until the file
/// is closed, at the latest when the app ends. `None` while another window
/// holds it.
pub fn lock_workspace(d: &Dirs) -> io::Result<Option<File>> {
    std::fs::create_dir_all(&d.data)?;
    let file = OpenOptions::new().create(true).truncate(false).write(true).open(d.data.join("workspace.lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

/// The saved workspace. One with a recipe that can't be read counts as
/// damaged; the rest of it is loaded.
pub fn load_workspace(d: &Dirs) -> Loaded<Workspace> {
    let mut l: Loaded<Workspace> = load(&d.workspace(), |t| serde_json::from_str(t).ok());
    let text = &l.value.recipe_text;
    if !text.is_empty() && edict_engine::recipe::parse(text).is_err() {
        l.damaged = Some(set_aside(&d.workspace()));
    }
    l
}

pub fn workspace_text(w: &Workspace) -> io::Result<String> {
    serde_json::to_string(w).map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_and_workspace_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let d = Dirs { config: dir.path().join("c"), data: dir.path().join("d") };
        assert_eq!(load_settings(&d).value, (Settings::default(), Checks::default()));
        let mut s = Settings { theme: 2, keep_runs: 7, ..Default::default() };
        let checks = Checks { policy: 1, portable: true };
        s.layout.recipe_ratio = 0.5;
        s.layout.window = Some((1000, 700));
        for i in 0..8 {
            s.remember(Path::new(&format!("/f{i}")));
        }
        s.remember(Path::new("/f3"));
        assert_eq!(s.recent.len(), Settings::MAX_RECENT);
        assert_eq!(s.recent[0], PathBuf::from("/f3"));
        #[cfg(unix)]
        s.remember(Path::new(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"/caf\xe9")));
        write_atomic(&d.settings(), &settings_text(&s, checks).unwrap()).unwrap();
        assert_eq!(load_settings(&d).value, (s, checks));
        // Written by version 1.0.1.
        std::fs::write(d.settings(), "theme = 1\npolicy = 2\nportable = true\nrecent = [\"/a b\"]\n").unwrap();
        let (old, checks) = load_settings(&d).value;
        assert_eq!((old.theme, old.recent), (1, vec![PathBuf::from("/a b")]));
        assert_eq!(checks, Checks { policy: 2, portable: true });

        let w = Workspace {
            inputs: Inputs { paths: vec![dir.path().join("x")], ..Default::default() },
            recipe_text: "schema = 1\nname = \"x\"\n".into(),
            ..Default::default()
        };
        write_atomic(&d.workspace(), &workspace_text(&w).unwrap()).unwrap();
        let back = load_workspace(&d);
        assert_eq!((back.value, back.damaged), (w, None));
    }

    #[test]
    fn damaged_files_are_kept_aside() {
        let dir = tempfile::tempdir().unwrap();
        let d = Dirs { config: dir.path().join("c"), data: dir.path().join("d") };
        let no_recipe = "{\"inputs\":{\"paths\":[\"/a\"]},\"recipe_text\":\"schema = [\"}";
        for (torn, paths) in [("{\"inputs\":{\"pa", vec![]), (no_recipe, vec![PathBuf::from("/a")])] {
            write_atomic(&d.workspace(), torn).unwrap();
            let loaded = load_workspace(&d);
            assert_eq!(loaded.value.inputs.paths, paths);
            let bad = loaded.damaged.unwrap();
            assert_eq!(bad, d.data.join("workspace.json.bad"));
            assert_eq!(std::fs::read_to_string(bad).unwrap(), torn);
            assert!(!d.workspace().exists());
        }
        write_atomic(&d.settings(), "theme = ").unwrap();
        assert_eq!(load_settings(&d).damaged, Some(d.config.join("settings.toml.bad")));
        assert_eq!(load_settings(&d).damaged, None, "reported once");
    }

    #[test]
    fn the_saver_writes_in_order_and_reports_errors() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = channel();
        let saver = Saver::spawn(move |e| {
            let _ = tx.send(e);
        });
        let file = dir.path().join("sub/f");
        for i in 0..20 {
            saver.write(file.clone(), i.to_string());
        }
        saver.flush();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "19");
        assert!(rx.try_recv().is_err());
        saver.write(file.join("below-a-file"), String::new());
        saver.flush();
        assert!(rx.try_recv().is_ok());
    }

    #[test]
    fn layout_defaults_and_sanitizing() {
        // An older settings file without [layout] still loads with defaults.
        let s: Settings = toml::from_str("theme = 1\n").unwrap();
        assert_eq!(s.layout, Layout::default());
        assert!(s.layout.recipe_open_narrow);
        let s: Settings = toml::from_str("[layout]\nrecipe_ratio = 7.0\nwindow = [20, 20]\n").unwrap();
        let l = s.layout.sanitized();
        assert!((l.recipe_ratio - 0.85).abs() < f32::EPSILON);
        assert_eq!(l.window, None);
        assert!(l.recipe_open_narrow, "missing keys keep their defaults");
    }

    #[cfg(unix)]
    #[test]
    fn a_settings_file_behind_a_link_is_written_there() {
        let dir = tempfile::tempdir().unwrap();
        let d = Dirs { config: dir.path().join("config"), data: dir.path().join("data") };
        let real = dir.path().join("dotfiles.toml");
        std::fs::write(&real, "theme = 1").unwrap();
        std::fs::create_dir(&d.config).unwrap();
        std::os::unix::fs::symlink(&real, d.settings()).unwrap();
        let saver = Saver::spawn(|e| panic!("{e}"));
        saver.write(d.settings(), "theme = 2".into());
        saver.flush();
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "theme = 2");
        assert!(d.settings().is_symlink());
    }
}
