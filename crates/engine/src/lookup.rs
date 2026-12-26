//! Lookup tables: recipe-level maps used by the `lookup(name)` filter.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::fault::Fault;
use crate::files;
use crate::fs::{Fs, Identity, RealFs};

/// The rows of a lookup file.
pub type Entries = BTreeMap<String, String>;

/// A `[[lookup]]` table as written in a recipe.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LookupDef {
    pub name: String,
    /// Inline entries: `entries = { "AC/DC" = "ACDC" }`.
    #[serde(default)]
    pub entries: BTreeMap<String, String>,
    /// A two-column CSV file, relative to the recipe file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// Whether the first CSV row is a header (skipped).
    #[serde(default)]
    pub header: bool,
    #[serde(default)]
    pub case_sensitive: bool,
    /// Entries read from `file` when the recipe was loaded.
    #[serde(skip)]
    pub loaded: Option<Arc<Entries>>,
}

/// A ready-to-use table.
#[derive(Debug, Clone, Default)]
pub struct LookupTable {
    case_sensitive: bool,
    map: HashMap<String, String>,
}

impl LookupTable {
    pub fn new(def: &LookupDef) -> Self {
        let key = |k: &str| if def.case_sensitive { k.to_owned() } else { k.to_lowercase() };
        let mut map = HashMap::new();
        if let Some(l) = &def.loaded {
            for (k, v) in l.iter() {
                map.insert(key(k), v.clone());
            }
        }
        // Inline entries win over the file.
        for (k, v) in &def.entries {
            map.insert(key(k), v.clone());
        }
        Self { case_sensitive: def.case_sensitive, map }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        if self.case_sensitive {
            self.map.get(key).map(String::as_str)
        } else {
            self.map.get(&key.to_lowercase()).map(String::as_str)
        }
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

/// All tables of a recipe by name.
pub type Tables = HashMap<String, LookupTable>;

pub fn tables(defs: &[LookupDef]) -> Tables {
    defs.iter().map(|d| (d.name.clone(), LookupTable::new(d))).collect()
}

/// A file changed less than this ago can change again without a new time.
const SETTLED: Duration = Duration::from_secs(2);

/// Reads a two-column CSV file (UTF-8, quoted fields allowed). A recipe is
/// checked at every edit, so the entries are kept for as long as the file is
/// the same.
pub fn read_csv(path: &Path, header: bool) -> Result<Arc<Entries>, Fault> {
    type Kept = BTreeMap<(PathBuf, bool), (Identity, Arc<Entries>)>;
    static KEPT: Mutex<Kept> = Mutex::new(BTreeMap::new());
    let kept = || KEPT.lock().unwrap_or_else(PoisonError::into_inner);

    let key = (path.to_owned(), header);
    // Before reading: what changes meanwhile shows the next time.
    let now = settled_identity(path);
    if let Some((_, entries)) = kept().get(&key).filter(|(then, _)| Some(then) == now.as_ref()) {
        return Ok(entries.clone());
    }
    let entries = Arc::new(parse_csv(path, header)?);
    if let Some(now) = now {
        kept().insert(key, (now, entries.clone()));
    }
    Ok(entries)
}

/// Tells one state of a file from the next; `None` when it can't.
fn settled_identity(path: &Path) -> Option<Identity> {
    let file = std::fs::canonicalize(path).ok()?;
    let age = std::fs::metadata(&file).ok()?.modified().ok()?.elapsed().ok()?;
    if age < SETTLED { None } else { RealFs.stat(&file).ok() }
}

fn parse_csv(path: &Path, header: bool) -> Result<Entries, Fault> {
    let shown = || path.display().to_string();
    let text = files::read_text(path).map_err(|e| Fault::File { path: shown(), why: (&e).into() })?;
    let mut r = csv::ReaderBuilder::new()
        .has_headers(header)
        .flexible(true)
        .trim(csv::Trim::Fields)
        .from_reader(text.as_bytes());
    let mut out = BTreeMap::new();
    for (i, rec) in r.records().enumerate() {
        let rec = rec.map_err(|e| Fault::Csv { path: shown(), why: e.to_string() })?;
        if rec.iter().all(str::is_empty) {
            continue;
        }
        if rec.len() < 2 {
            return Err(Fault::OneColumn { path: shown(), line: i + 1 + usize::from(header) });
        }
        out.insert(rec[0].to_owned(), rec[1].to_owned());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_and_inline_entries() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.csv");
        std::fs::write(&p, "from,to\n\"AC/DC\",ACDC\nBeatles, The Beatles\n\n").unwrap();
        let loaded = read_csv(&p, true).unwrap();
        assert_eq!(loaded.len(), 2);
        let mut def = LookupDef { name: "a".into(), loaded: Some(loaded), ..Default::default() };
        def.entries.insert("beatles".into(), "Fab Four".into());
        let t = LookupTable::new(&def);
        assert_eq!(t.get("ac/dc"), Some("ACDC"));
        assert_eq!(t.get("BEATLES"), Some("Fab Four"));
        assert_eq!(t.get("x"), None);
        std::fs::write(&p, "one\n").unwrap();
        assert!(read_csv(&p, false).unwrap_err().to_string().contains("two columns"));
    }

    #[test]
    fn a_file_is_read_again_only_when_it_changed() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.csv");
        let write = |text: &str, age: u64| {
            std::fs::write(&p, text).unwrap();
            let time = std::time::SystemTime::now() - Duration::from_secs(age);
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(time).unwrap();
        };
        write("a,1\nb,2\n", 60);
        let first = read_csv(&p, false).unwrap();
        assert!(Arc::ptr_eq(&first, &read_csv(&p, false).unwrap()));
        assert_eq!(read_csv(&p, true).unwrap().len(), 1, "the first row as a header is another table");
        // The same size, another time.
        write("a,3\nb,4\n", 30);
        assert_eq!(read_csv(&p, false).unwrap()["a"], "3");
        // Twice within one tick of the clock.
        write("a,5\nb,6\n", 0);
        assert_eq!(read_csv(&p, false).unwrap()["a"], "5");
        write("a,7\nb,8\n", 0);
        assert_eq!(read_csv(&p, false).unwrap()["a"], "7");
        std::fs::remove_file(&p).unwrap();
        assert!(read_csv(&p, false).is_err());
    }
}
