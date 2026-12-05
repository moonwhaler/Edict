//! Recipe library: a folder of recipe files, the built-in starter recipes,
//! and step presets (a preset is a recipe file with exactly one step).

use std::path::{Path, PathBuf};

use crate::recipe::{self, Loaded, Recipe};
use crate::steps::StepConfig;

/// Built-in recipes. Read-only: the app offers "Duplicate to edit".
const STARTERS: &[(&str, &str)] = &[
    ("number", include_str!("../starters/number.toml")),
    ("spaces", include_str!("../starters/spaces.toml")),
    ("title-case", include_str!("../starters/title-case.toml")),
    ("date-prefix", include_str!("../starters/date-prefix.toml")),
    ("photos-by-day", include_str!("../starters/photos-by-day.toml")),
    ("music", include_str!("../starters/music.toml")),
    ("series", include_str!("../starters/series.toml")),
    ("anime", include_str!("../starters/anime.toml")),
    ("clean-up", include_str!("../starters/clean-up.toml")),
    ("extensions", include_str!("../starters/extensions.toml")),
    ("checksum", include_str!("../starters/checksum.toml")),
];

#[derive(Debug, Clone)]
pub struct Entry {
    /// Stable id: `starter:<name>` or the file path.
    pub id: String,
    /// `None` for built-in recipes.
    pub path: Option<PathBuf>,
    pub text: String,
    pub loaded: Result<Loaded, String>,
}

impl Entry {
    pub fn name(&self) -> String {
        match &self.loaded {
            Ok(l) => l.recipe.name.clone(),
            Err(_) => self
                .path
                .as_ref()
                .and_then(|p| p.file_stem())
                .map_or_else(|| self.id.clone(), |s| s.to_string_lossy().into_owned()),
        }
    }
}

fn entry(id: String, path: Option<PathBuf>, text: String) -> Entry {
    let base = path.as_deref().and_then(Path::parent);
    let loaded = recipe::parse_with_base(&text, base).map_err(|e| e.to_string());
    Entry { id, path, text, loaded }
}

pub fn starters() -> Vec<Entry> {
    STARTERS.iter().map(|(name, text)| entry(format!("starter:{name}"), None, (*text).to_owned())).collect()
}

/// Every `*.toml` in `dir`, sorted by name. A missing folder is an empty library.
pub fn list(dir: &Path) -> std::io::Result<Vec<Entry>> {
    let read = match std::fs::read_dir(dir) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut out = Vec::new();
    for e in read.filter_map(Result::ok) {
        let p = e.path();
        if p.extension().is_some_and(|x| x == "toml") {
            match std::fs::read_to_string(&p) {
                Ok(text) => out.push(entry(p.display().to_string(), Some(p), text)),
                Err(err) => out.push(Entry {
                    id: p.display().to_string(),
                    path: Some(p),
                    text: String::new(),
                    loaded: Err(err.to_string()),
                }),
            }
        }
    }
    out.sort_by(|a, b| crate::natural::compare(&a.name(), &b.name()));
    Ok(out)
}

/// A file name derived from `name` that does not exist in `dir` yet.
pub fn new_path(dir: &Path, name: &str) -> PathBuf {
    let mut slug: String =
        name.chars().map(|c| if c.is_alphanumeric() { c.to_lowercase().next().unwrap_or(c) } else { '-' }).collect();
    while slug.contains("--") {
        slug = slug.replace("--", "-");
    }
    let slug = slug.trim_matches('-');
    let slug = if slug.is_empty() { "recipe" } else { slug };
    let mut p = dir.join(format!("{slug}.toml"));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{slug}-{n}.toml"));
        n += 1;
    }
    p
}

/// Writes a recipe. With `original` (the file's text when it was loaded),
/// comments and unknown keys are kept.
pub fn save(path: &Path, recipe: &Recipe, original: Option<&str>) -> Result<(), String> {
    let text = recipe::save(original.unwrap_or(""), recipe).map_err(|e| e.to_string())?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    // Write to a temp file in the same folder, then replace: never a half-written recipe.
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// A saved, reusable step.
#[derive(Debug, Clone)]
pub struct Preset {
    pub path: PathBuf,
    pub name: String,
    pub step: StepConfig,
}

/// Presets in `dir`. Files that are not a valid one-step recipe are skipped.
pub fn presets(dir: &Path) -> std::io::Result<Vec<Preset>> {
    let mut out: Vec<Preset> = list(dir)?
        .into_iter()
        .filter_map(|e| {
            let l = e.loaded.ok()?;
            if !l.runnable() || l.recipe.steps.len() != 1 {
                return None;
            }
            Some(Preset { path: e.path?, name: l.recipe.name, step: l.recipe.steps.into_iter().next()? })
        })
        .collect();
    out.sort_by(|a, b| crate::natural::compare(&a.name, &b.name));
    Ok(out)
}

pub fn save_preset(dir: &Path, name: &str, step: &StepConfig) -> Result<PathBuf, String> {
    let recipe = Recipe { tags: vec!["preset".into()], steps: vec![step.clone()], ..Recipe::new(name) };
    let path = new_path(dir, name);
    save(&path, &recipe, None)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starters_load_and_run() {
        for e in starters() {
            let l = e.loaded.as_ref().unwrap_or_else(|err| panic!("{}: {err}", e.id));
            assert!(l.runnable(), "{}: {:?}", e.id, l.issues);
            assert!(!l.recipe.steps.is_empty(), "{}", e.id);
        }
    }

    #[test]
    fn save_list_and_presets() {
        let dir = tempfile::tempdir().unwrap();
        let s = &starters()[0];
        let recipe = s.loaded.as_ref().unwrap().recipe.clone();
        let p = new_path(dir.path(), &recipe.name);
        save(&p, &recipe, Some(&s.text)).unwrap();
        assert_eq!(new_path(dir.path(), &recipe.name).file_name().unwrap().to_string_lossy(), "number-files-2.toml");
        let listed = list(dir.path()).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name(), recipe.name);

        let pdir = dir.path().join("presets");
        save_preset(&pdir, "My step", &recipe.steps[0]).unwrap();
        let ps = presets(&pdir).unwrap();
        assert_eq!(ps.len(), 1);
        assert_eq!(ps[0].name, "My step");
        assert!(list(&dir.path().join("missing")).unwrap().is_empty());
    }
}
