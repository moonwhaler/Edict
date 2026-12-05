//! Settings, workspace and the per-user folders.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use edict_engine::branding::APP_NAME;
use serde::{Deserialize, Serialize};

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

    fn settings(&self) -> PathBuf {
        self.config.join("settings.toml")
    }

    fn workspace(&self) -> PathBuf {
        self.data.join("workspace.json")
    }
}

fn fifty() -> usize {
    50
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// 0 = follow the system, 1 = light, 2 = dark.
    #[serde(default)]
    pub theme: i32,
    #[serde(default = "fifty")]
    pub keep_runs: usize,
    #[serde(default)]
    pub policy: i32,
    #[serde(default)]
    pub portable: bool,
    /// Folders added recently, newest first.
    #[serde(default)]
    pub recent: Vec<PathBuf>,
    #[serde(default)]
    pub layout: Layout,
    /// 0 compact, 1 comfortable, 2 spacious.
    #[serde(default = "comfortable")]
    pub density: i32,
    /// "" = the system's language, else "en" or "de".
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
            policy: 0,
            portable: false,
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
    #[serde(default)]
    pub excluded: Vec<PathBuf>,
    /// New names typed by hand: (file, name).
    #[serde(default)]
    pub manual: Vec<(PathBuf, String)>,
    /// The recipe as edited (TOML), even if unsaved.
    #[serde(default)]
    pub recipe_text: String,
    /// Where it came from: a file path or `starter:<name>`.
    #[serde(default)]
    pub recipe_source: Option<String>,
    /// The source's text when loaded, to keep comments when saving.
    #[serde(default)]
    pub recipe_original: Option<String>,
    #[serde(default)]
    pub dirty: bool,
    #[serde(default)]
    pub params: HashMap<String, String>,
}

fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

pub fn load_settings(d: &Dirs) -> Settings {
    std::fs::read_to_string(d.settings()).ok().and_then(|t| toml::from_str(&t).ok()).unwrap_or_default()
}

pub fn save_settings(d: &Dirs, s: &Settings) -> std::io::Result<()> {
    write_atomic(&d.settings(), &toml::to_string(s).map_err(std::io::Error::other)?)
}

/// The saved workspace, without inputs that no longer exist. Returns how many were dropped.
pub fn load_workspace(d: &Dirs) -> (Workspace, usize) {
    let mut w: Workspace =
        std::fs::read_to_string(d.workspace()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let before = w.inputs.paths.len();
    w.inputs.paths.retain(|p| p.exists());
    let dropped = before - w.inputs.paths.len();
    (w, dropped)
}

pub fn save_workspace(d: &Dirs, w: &Workspace) -> std::io::Result<()> {
    write_atomic(&d.workspace(), &serde_json::to_string(w).map_err(std::io::Error::other)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_drops_missing_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let d = Dirs { config: dir.path().join("c"), data: dir.path().join("d") };
        assert_eq!(load_settings(&d), Settings::default());
        let mut s = Settings { theme: 2, keep_runs: 7, policy: 1, portable: true, ..Default::default() };
        s.layout.recipe_ratio = 0.5;
        s.layout.window = Some((1000, 700));
        for i in 0..8 {
            s.remember(Path::new(&format!("/f{i}")));
        }
        s.remember(Path::new("/f3"));
        assert_eq!(s.recent.len(), Settings::MAX_RECENT);
        assert_eq!(s.recent[0], PathBuf::from("/f3"));
        save_settings(&d, &s).unwrap();
        assert_eq!(load_settings(&d), s);

        let existing = dir.path().join("x");
        std::fs::write(&existing, "").unwrap();
        let w = Workspace {
            inputs: Inputs { paths: vec![existing.clone(), dir.path().join("gone")], ..Default::default() },
            recipe_text: "schema = 1".into(),
            ..Default::default()
        };
        save_workspace(&d, &w).unwrap();
        let (back, dropped) = load_workspace(&d);
        assert_eq!(dropped, 1);
        assert_eq!(back.inputs.paths, vec![existing]);
        assert_eq!(back.recipe_text, "schema = 1");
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
}
