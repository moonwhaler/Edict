use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::problem::Problem;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    File,
    Dir,
}

/// One thing to rename. `path` is absolute and lies below `root`; target paths
/// are always built relative to `root` and may never leave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub path: PathBuf,
    pub root: PathBuf,
    pub kind: ItemKind,
    /// Companion group (RAW + JPG + XMP, ...), see [`crate::companions`].
    pub group: Option<crate::companions::Group>,
    /// Why the recipe's filter condition can't be decided for this file.
    pub unreadable: Option<Problem>,
}

impl Item {
    pub fn new(path: PathBuf, root: PathBuf, kind: ItemKind) -> Self {
        Self { path, root, kind, group: None, unreadable: None }
    }
}

/// The editable form of a name: directories below the item root, stem, extension.
#[derive(Debug, Clone)]
pub struct NameParts {
    pub dir: Vec<String>,
    pub stem: String,
    pub ext: Option<String>,
    /// Pieces an "extract" step took out of the name, for later steps to
    /// use as `{part.NAME}`. Not part of the name itself.
    pub vars: Vec<(String, crate::value::Value)>,
}

/// Two names are the same when they spell the same path, whatever was
/// extracted along the way.
impl PartialEq for NameParts {
    fn eq(&self, other: &Self) -> bool {
        self.dir == other.dir && self.stem == other.stem && self.ext == other.ext
    }
}

impl Eq for NameParts {}

/// Extensions made of two dot segments that are treated as one.
const COMPOUND_EXTENSIONS: &[&str] = &["tar.gz", "tar.bz2", "tar.xz", "tar.zst", "tar.lz", "tar.lzma"];

impl NameParts {
    /// Splits an item's current location. Fails for names that are not valid
    /// Unicode: those rows are never renamed and never converted lossily.
    pub fn from_item(item: &Item) -> Result<Self, Problem> {
        let name = item.path.file_name().ok_or(Problem::EmptyName)?;
        let name = name.to_str().ok_or(Problem::NotUnicode)?;
        let mut dir = Vec::new();
        if let Some(parent) = item.path.parent()
            && let Ok(rel) = parent.strip_prefix(&item.root)
        {
            for c in rel.components() {
                match c {
                    Component::Normal(s) => dir.push(s.to_str().ok_or(Problem::NotUnicode)?.to_owned()),
                    _ => return Err(Problem::EscapesRoot),
                }
            }
        }
        let (stem, ext) = split_name(name, item.kind);
        Ok(Self { dir, stem, ext, vars: Vec::new() })
    }

    pub fn file_name(&self) -> String {
        match &self.ext {
            Some(ext) if !ext.is_empty() => format!("{}.{}", self.stem, ext),
            _ => self.stem.clone(),
        }
    }

    /// The name after the folders below the root, joined with `/`.
    pub fn relative(&self) -> String {
        let mut comps = self.dir.clone();
        comps.push(self.file_name());
        comps.join("/")
    }

    pub fn target_path(&self, root: &Path) -> PathBuf {
        let mut p = root.to_path_buf();
        for d in &self.dir {
            p.push(d);
        }
        p.push(self.file_name());
        p
    }
}

/// Splits a name into stem and extension.
///
/// - directories never have an extension (`My.Album.2020` is all stem)
/// - `.bashrc` has no extension, `.config.json` has `json`
/// - known compound extensions (`tar.gz`, ...) count as one
/// - text with a space is no extension (`Dr. Smith Notes` is all stem)
pub fn split_name(name: &str, kind: ItemKind) -> (String, Option<String>) {
    if kind == ItemKind::Dir {
        return (name.to_owned(), None);
    }
    let lower = name.to_lowercase();
    for compound in COMPOUND_EXTENSIONS {
        let suffix_len = compound.len() + 1;
        if lower.len() > suffix_len && lower.ends_with(&format!(".{compound}")) {
            let split = name.len() - suffix_len;
            if name.is_char_boundary(split) {
                let stem = &name[..split];
                if !stem.is_empty() && stem != "." {
                    return (stem.to_owned(), Some(name[split + 1..].to_owned()));
                }
            }
        }
    }
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() && !ext.contains(char::is_whitespace) => {
            (stem.to_owned(), Some(ext.to_owned()))
        }
        _ => (name.to_owned(), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(name: &str) -> (String, Option<String>) {
        split_name(name, ItemKind::File)
    }

    #[test]
    fn splits_extensions() {
        assert_eq!(s("song.flac"), ("song".into(), Some("flac".into())));
        assert_eq!(s("a.b.c"), ("a.b".into(), Some("c".into())));
        assert_eq!(s("archive.tar.gz"), ("archive".into(), Some("tar.gz".into())));
        assert_eq!(s("Archive.TAR.GZ"), ("Archive".into(), Some("TAR.GZ".into())));
        assert_eq!(s(".bashrc"), (".bashrc".into(), None));
        assert_eq!(s(".config.json"), (".config".into(), Some("json".into())));
        assert_eq!(s("noext"), ("noext".into(), None));
        assert_eq!(s("trailing."), ("trailing.".into(), None));
        assert_eq!(s(".tar.gz"), (".tar".into(), Some("gz".into())));
        assert_eq!(s("Dr. Smith Notes"), ("Dr. Smith Notes".into(), None));
        assert_eq!(s("Dr. Smith Notes.pdf"), ("Dr. Smith Notes".into(), Some("pdf".into())));
        assert_eq!(split_name("My.Album.2020", ItemKind::Dir), ("My.Album.2020".into(), None));
    }

    #[test]
    fn parts_round_trip() {
        let item = Item::new("/r/a/b/x.txt".into(), "/r".into(), ItemKind::File);
        let p = NameParts::from_item(&item).unwrap();
        assert_eq!(p.dir, vec!["a", "b"]);
        assert_eq!(p.target_path(Path::new("/r")), PathBuf::from("/r/a/b/x.txt"));
    }
}
