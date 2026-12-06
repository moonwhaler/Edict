//! Turns command-line or drag-and-drop inputs into items.
//!
//! - a file argument is an item whose root is its parent directory
//! - a directory argument is a container: its entries become items with that
//!   directory as root (unless `dirs_as_items` treats it as an item itself)
//! - symlinks are listed as items but never followed
//! - no ignore files are honoured: nothing is dropped silently; hidden
//!   entries are skipped unless requested, and counted

use std::cell::Cell;
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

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

fn is_hidden(path: &Path, meta: Option<&std::fs::Metadata>) -> bool {
    if path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with('.')) {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
        if meta.is_some_and(|m| m.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0) {
            return true;
        }
    }
    let _ = meta;
    false
}

/// Absolute path with `.` and `..` resolved through the real parent directory,
/// while the last component itself (possibly a symlink) is kept as given.
fn resolve_input(input: &Path) -> std::io::Result<PathBuf> {
    let abs = std::path::absolute(input)?;
    match (abs.parent(), abs.components().next_back()) {
        (Some(parent), Some(Component::Normal(name))) => Ok(canonicalize(parent)?.join(name)),
        _ => canonicalize(&abs),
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
    for input in inputs {
        let path = match resolve_input(input) {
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
            if opts.include_hidden || !is_hidden(e.path(), e.metadata().ok().as_ref()) {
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
