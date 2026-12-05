//! Lookup tables: recipe-level maps used by the `lookup(name)` filter.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// A `[[lookup]]` table as written in a recipe.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LookupDef {
    pub name: String,
    /// Inline entries: `entries = { "AC/DC" = "ACDC" }`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub entries: BTreeMap<String, String>,
    /// A two-column CSV file, relative to the recipe file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// Whether the first CSV row is a header (skipped).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub header: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub case_sensitive: bool,
    /// Entries read from `file` when the recipe was loaded.
    #[serde(skip)]
    pub loaded: Option<Arc<BTreeMap<String, String>>>,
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

/// Reads a two-column CSV file (UTF-8, quoted fields allowed).
pub fn read_csv(path: &Path, header: bool) -> Result<BTreeMap<String, String>, String> {
    let mut r = csv::ReaderBuilder::new()
        .has_headers(header)
        .flexible(true)
        .trim(csv::Trim::Fields)
        .from_path(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let mut out = BTreeMap::new();
    for (i, rec) in r.records().enumerate() {
        let rec = rec.map_err(|e| format!("{}: {e}", path.display()))?;
        if rec.iter().all(str::is_empty) {
            continue;
        }
        if rec.len() < 2 {
            return Err(format!("{}: line {} needs two columns", path.display(), i + 1 + usize::from(header)));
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
        let mut def = LookupDef { name: "a".into(), loaded: Some(Arc::new(loaded)), ..Default::default() };
        def.entries.insert("beatles".into(), "Fab Four".into());
        let t = LookupTable::new(&def);
        assert_eq!(t.get("ac/dc"), Some("ACDC"));
        assert_eq!(t.get("BEATLES"), Some("Fab Four"));
        assert_eq!(t.get("x"), None);
        std::fs::write(&p, "one\n").unwrap();
        assert!(read_csv(&p, false).unwrap_err().contains("two columns"));
    }
}
