//! Turns command-line or drag-and-drop inputs into items.
//!
//! - a file argument is an item whose root is its parent directory
//! - a directory argument is a container: its entries become items with that
//!   directory as root (unless `dirs_as_items` treats it as an item itself)
//! - symlinks are listed as items but never followed
//! - named pipes, sockets and devices are listed as files; nothing is opened
//! - no ignore files are honoured: nothing is dropped silently; hidden
//!   entries are skipped unless requested, and counted

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

use crate::fs::{Fs, RealFs};
use crate::model::{Item, ItemKind};
use crate::natural;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KindFilter {
    #[default]
    Files,
    Dirs,
    Both,
}

#[derive(Debug, Clone, Default)]
pub struct ScanOptions {
    pub recursive: bool,
    /// Depth limit below a container when recursive (1 = direct children).
    pub max_depth: Option<usize>,
    pub include_hidden: bool,
    pub kind: KindFilter,
    pub dirs_as_items: bool,
}

#[derive(Debug, Default)]
pub struct ScanResult {
    pub items: Vec<Item>,
    pub hidden_skipped: usize,
    pub errors: Vec<(PathBuf, String)>,
}

fn is_hidden(entry: &walkdir::DirEntry) -> bool {
    entry.file_name().to_str().is_some_and(|n| n.starts_with('.')) || has_hidden_attribute(entry)
}

#[cfg(windows)]
fn has_hidden_attribute(entry: &walkdir::DirEntry) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    entry.metadata().is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0)
}

/// Only names say so here: no file is asked for its metadata.
#[cfg(not(windows))]
fn has_hidden_attribute(_entry: &walkdir::DirEntry) -> bool {
    false
}

/// The path a typed path stands for: absolute, with `.` and `..` resolved
/// through the real parent directory. The last component is kept (it may be a
/// symlink), in the spelling it has on disk.
fn resolve_spelled(input: &Path, spelling: &mut Spelling<'_>) -> std::io::Result<PathBuf> {
    let abs = std::path::absolute(input)?;
    match (abs.parent(), abs.components().next_back()) {
        (Some(parent), Some(Component::Normal(name))) => Ok(spelling.on_disk(canonicalize(parent)?.join(name))),
        _ => canonicalize(&abs),
    }
}

/// The paths that typed or dropped ones stand for, as [`scan`] reports them.
/// One that leads nowhere is only made absolute.
pub fn resolve_inputs(inputs: &[PathBuf]) -> Vec<PathBuf> {
    let mut spelling = Spelling::new(&RealFs);
    let absolute = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.to_owned());
    inputs.iter().map(|p| resolve_spelled(p, &mut spelling).unwrap_or_else(|_| absolute(p))).collect()
}

/// Finds how names are written on disk, where `img.jpg` also opens `IMG.JPG`.
struct Spelling<'a> {
    fs: &'a dyn Fs,
    /// Names in a folder by their lower-case form.
    dirs: HashMap<PathBuf, HashMap<String, Vec<OsString>>>,
}

impl<'a> Spelling<'a> {
    fn new(fs: &'a dyn Fs) -> Self {
        Self { fs, dirs: HashMap::new() }
    }

    fn on_disk(&mut self, path: PathBuf) -> PathBuf {
        let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else { return path };
        let lower = name.to_lowercase();
        let other_case = if lower == name { name.to_uppercase() } else { lower.clone() };
        let fs = self.fs;
        let same_file = match (fs.stat(&path), fs.stat(&dir.join(&other_case))) {
            (Ok(a), Ok(b)) => a.same_file(&b),
            _ => false,
        };
        // Most folders tell the two spellings apart: no need to list them.
        if other_case == name || !same_file {
            return path;
        }
        let names = self.dirs.entry(dir.to_path_buf()).or_insert_with(|| {
            let mut names: HashMap<String, Vec<OsString>> = HashMap::new();
            for n in fs.read_dir(dir).unwrap_or_default() {
                names.entry(n.to_string_lossy().to_lowercase()).or_default().push(n);
            }
            names
        });
        match names.get(&lower).map(Vec::as_slice) {
            Some([only]) => dir.join(only),
            _ => path,
        }
    }
}

/// `std::fs::canonicalize`, but on Windows without the `\\?\` prefix it adds:
/// other programs (Explorer among them) and people don't expect it, and the
/// standard library adds it back where a long path needs it. A path whose
/// meaning depends on the prefix (a name ending in a dot or space) keeps it.
pub fn canonicalize(path: &Path) -> std::io::Result<PathBuf> {
    let path = std::fs::canonicalize(path)?;
    #[cfg(windows)]
    if let Some(s) = path.to_str() {
        let plain = if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            Some(format!(r"\\{rest}"))
        } else {
            s.strip_prefix(r"\\?\").filter(|rest| rest.as_bytes().get(1) == Some(&b':')).map(str::to_owned)
        };
        if let Some(plain) = plain
            && !plain.split('\\').any(|c| c.ends_with('.') || c.ends_with(' '))
        {
            return Ok(PathBuf::from(plain));
        }
    }
    Ok(path)
}

fn kind_matches(kind: ItemKind, filter: KindFilter) -> bool {
    match filter {
        KindFilter::Files => kind == ItemKind::File,
        KindFilter::Dirs => kind == ItemKind::Dir,
        KindFilter::Both => true,
    }
}

pub fn scan(inputs: &[PathBuf], opts: &ScanOptions) -> ScanResult {
    match scan_cancellable(inputs, opts, &AtomicBool::new(false)) {
        Some(r) => r,
        None => unreachable!("not cancelled"),
    }
}

/// [`scan`] that stops early, returning `None`, once `cancel` is set.
pub fn scan_cancellable(inputs: &[PathBuf], opts: &ScanOptions, cancel: &AtomicBool) -> Option<ScanResult> {
    let mut out = ScanResult::default();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut spelling = Spelling::new(&RealFs);
    for input in inputs {
        let path = match resolve_spelled(input, &mut spelling) {
            Ok(p) => p,
            Err(e) => {
                out.errors.push((input.clone(), e.to_string()));
                continue;
            }
        };
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) => {
                out.errors.push((input.clone(), e.to_string()));
                continue;
            }
        };
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        if meta.is_dir() && !opts.dirs_as_items {
            walk_container(&path, opts, &mut out, &mut seen, cancel)?;
        } else {
            let kind = if meta.is_dir() { ItemKind::Dir } else { ItemKind::File };
            let root = path.parent().map(Path::to_path_buf).unwrap_or_else(|| path.clone());
            if seen.insert(path.clone()) {
                out.items.push(Item::new(path, root, kind));
            }
        }
    }
    Some(out)
}

fn walk_container(
    dir: &Path,
    opts: &ScanOptions,
    out: &mut ScanResult,
    seen: &mut HashSet<PathBuf>,
    cancel: &AtomicBool,
) -> Option<()> {
    let depth = if opts.recursive { opts.max_depth.unwrap_or(usize::MAX) } else { 1 };
    let hidden = Cell::new(0usize);
    let walker = walkdir::WalkDir::new(dir)
        .min_depth(1)
        .max_depth(depth)
        .follow_links(false)
        .sort_by(|a, b| natural::compare_os(a.file_name(), b.file_name()))
        .into_iter()
        .filter_entry(|e| {
            if opts.include_hidden || !is_hidden(e) {
                true
            } else {
                hidden.set(hidden.get() + 1);
                false
            }
        });
    for entry in walker {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        match entry {
            Ok(e) => {
                let kind = if e.file_type().is_dir() { ItemKind::Dir } else { ItemKind::File };
                if kind_matches(kind, opts.kind) && seen.insert(e.path().to_path_buf()) {
                    out.items.push(Item::new(e.path().to_path_buf(), dir.to_path_buf(), kind));
                }
            }
            Err(e) => {
                let p = e.path().map(Path::to_path_buf).unwrap_or_else(|| dir.to_path_buf());
                out.errors.push((p, e.to_string()));
            }
        }
    }
    out.hidden_skipped += hidden.get();
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::FakeFs;

    #[test]
    fn typed_names_get_the_spelling_on_disk() {
        let fs = FakeFs::new(true);
        fs.add_file("/r/IMG_1.JPG", 1);
        fs.add_file("/r/plain.txt", 1);
        let mut s = Spelling::new(&fs);
        for (typed, on_disk) in [
            ("/r/img_1.jpg", "/r/IMG_1.JPG"),
            ("/r/IMG_1.jpg", "/r/IMG_1.JPG"),
            ("/r/IMG_1.JPG", "/r/IMG_1.JPG"),
            ("/r/Plain.TXT", "/r/plain.txt"),
            ("/r/gone.txt", "/r/gone.txt"),
        ] {
            assert_eq!(s.on_disk(typed.into()), PathBuf::from(on_disk), "{typed}");
        }
    }

    #[test]
    fn names_that_differ_in_case_stay_apart_where_they_are_two_files() {
        let fs = FakeFs::new(false);
        fs.add_file("/r/A.txt", 1);
        fs.add_file("/r/a.txt", 1);
        let mut s = Spelling::new(&fs);
        assert_eq!(s.on_disk("/r/a.txt".into()), PathBuf::from("/r/a.txt"));
        assert_eq!(s.on_disk("/r/A.txt".into()), PathBuf::from("/r/A.txt"));
    }

    #[cfg(unix)]
    #[test]
    fn inputs_resolve_as_the_scan_resolves_them() {
        let dir = tempfile::tempdir().unwrap();
        let root = canonicalize(dir.path()).unwrap();
        std::fs::create_dir(root.join("real")).unwrap();
        std::fs::write(root.join("real/a"), "").unwrap();
        std::os::unix::fs::symlink(root.join("real"), root.join("link")).unwrap();
        std::os::unix::fs::symlink(root.join("real/a"), root.join("real/to-a")).unwrap();
        let given = ["link/a", "link/../real/./to-a", "gone/x"].map(|p| root.join(p));
        let resolved = resolve_inputs(&given);
        assert_eq!(resolved, ["real/a", "real/to-a", "gone/x"].map(|p| root.join(p)));
        assert!(resolve_inputs(&["src".into()])[0].is_absolute());
        let scanned: Vec<PathBuf> = scan(&given, &ScanOptions::default()).items.into_iter().map(|i| i.path).collect();
        assert_eq!(scanned, resolved[..2]);
    }
}
