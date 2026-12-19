//! Filesystem abstraction. The planner and executor only touch the disk
//! through [`Fs`], so the same logic runs against [`RealFs`] and the
//! in-memory [`FakeFs`] used by property tests.

mod cached;
mod fake;
mod real;

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub use cached::CachedFs;
pub use fake::FakeFs;
pub use real::RealFs;

use crate::model::ItemKind;

/// Stable file identity: device + inode on Unix, volume serial + file index on Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FileId {
    pub dev: u64,
    pub ino: u64,
}

/// What is known about a file at one moment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    pub id: Option<FileId>,
    pub kind: ItemKind,
    pub len: u64,
    pub mtime_ns: Option<i64>,
}

impl Identity {
    /// Whether `other` is the same file. File IDs decide when both are known.
    /// Size + mtime is only a fallback for files on filesystems without IDs;
    /// it is never used for directories (renaming children changes mtime).
    pub fn same_file(&self, other: &Identity) -> bool {
        if self.kind != other.kind {
            return false;
        }
        match (self.id, other.id) {
            (Some(a), Some(b)) => a == b,
            _ => {
                self.kind == ItemKind::File
                    && self.mtime_ns.is_some()
                    && self.len == other.len
                    && self.mtime_ns == other.mtime_ns
            }
        }
    }

    /// Whether `other` is the same file with the same content, judged by size
    /// and modification time.
    pub fn unchanged(&self, other: &Identity) -> bool {
        self.same_file(other) && self.len == other.len && self.mtime_ns == other.mtime_ns
    }

    pub fn dev(&self) -> Option<u64> {
        self.id.map(|id| id.dev)
    }
}

pub trait Fs: Send + Sync {
    /// Metadata of the entry itself (symlinks are not followed).
    fn stat(&self, path: &Path) -> io::Result<Identity>;
    fn read_dir(&self, path: &Path) -> io::Result<Vec<OsString>>;
    /// Renames without ever replacing an existing target (`AlreadyExists` instead).
    fn rename_noreplace(&self, from: &Path, to: &Path) -> io::Result<()>;
    fn create_dir(&self, path: &Path) -> io::Result<()>;
    /// Removes an empty directory.
    fn remove_dir(&self, path: &Path) -> io::Result<()>;

    /// Copies a file into a new file `to` (which must not exist), keeping its
    /// modification time, permissions and, where the target volume can store
    /// them, extended attributes; syncs it to disk. A symlink is copied as a
    /// link. Checks `cancel` between blocks (the error kind is then
    /// `Interrupted`); a cancelled or failed copy removes `to`.
    fn copy_file(&self, from: &Path, to: &Path, cancel: &std::sync::atomic::AtomicBool) -> io::Result<()>;
    /// Removes a file (never a directory).
    fn remove_file(&self, path: &Path) -> io::Result<()>;
    /// Makes renames inside `dir` durable (Unix: fsync of the directory).
    fn sync_dir(&self, _dir: &Path) -> io::Result<()> {
        Ok(())
    }
    /// Free bytes available to this user on the volume holding `path`.
    fn available_space(&self, _path: &Path) -> io::Result<u64> {
        Ok(u64::MAX)
    }
    /// Whether two files have identical content (copy verification).
    fn same_content(&self, a: &Path, b: &Path) -> io::Result<bool> {
        same_content_std(a, b)
    }

    /// Size and timestamps, for tokens such as `size` and `modified`.
    fn times(&self, path: &Path) -> io::Result<FileTimes> {
        let m = std::fs::symlink_metadata(path)?;
        Ok(FileTimes { len: m.len(), created: m.created().ok(), modified: m.modified().ok() })
    }
}

/// Size and timestamps of an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileTimes {
    pub len: u64,
    pub created: Option<std::time::SystemTime>,
    pub modified: Option<std::time::SystemTime>,
}

/// Small helper for readability.
pub trait ItemKindExt {
    fn is_file(&self) -> bool;
}

impl ItemKindExt for ItemKind {
    fn is_file(&self) -> bool {
        *self == ItemKind::File
    }
}

/// Byte-by-byte comparison of two files; links are compared by where they
/// point.
pub fn same_content_std(a: &Path, b: &Path) -> io::Result<bool> {
    use std::io::Read;
    if std::fs::symlink_metadata(a)?.is_symlink() || std::fs::symlink_metadata(b)?.is_symlink() {
        return Ok(std::fs::read_link(a)? == std::fs::read_link(b)?);
    }
    let (mut fa, mut fb) = (std::fs::File::open(a)?, std::fs::File::open(b)?);
    if fa.metadata()?.len() != fb.metadata()?.len() {
        return Ok(false);
    }
    let (mut ba, mut bb) = (vec![0u8; 1 << 20], vec![0u8; 1 << 20]);
    loop {
        let n = read_full(&mut fa, &mut ba)?;
        let m = read_full(&mut fb, &mut bb)?;
        if n != m || ba[..n] != bb[..m] {
            return Ok(false);
        }
        if n == 0 {
            return Ok(true);
        }
    }
    fn read_full(f: &mut std::fs::File, buf: &mut [u8]) -> io::Result<usize> {
        let mut n = 0;
        while n < buf.len() {
            match f.read(&mut buf[n..]) {
                Ok(0) => break,
                Ok(k) => n += k,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(n)
    }
}

/// `stat` that maps "not found" to `None`.
pub fn stat_opt(fs: &dyn Fs, path: &Path) -> io::Result<Option<Identity>> {
    match fs.stat(path) {
        Ok(id) => Ok(Some(id)),
        Err(e) if e.kind() == io::ErrorKind::NotFound || e.kind() == io::ErrorKind::NotADirectory => Ok(None),
        Err(e) => Err(e),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaseMode {
    Sensitive,
    /// Case-insensitive, or unknown (treated the same, conservatively).
    Insensitive,
}

/// Read-only probe: looks up an existing entry of `dir` under a case-swapped
/// name. Inconclusive results count as insensitive.
pub fn probe_case(fs: &dyn Fs, dir: &Path) -> CaseMode {
    let Ok(entries) = fs.read_dir(dir) else {
        return CaseMode::Insensitive;
    };
    for name in entries.iter().filter_map(|n| n.to_str()).take(16) {
        let upper = name.to_uppercase();
        let swapped = if upper != name { upper } else { name.to_lowercase() };
        if swapped == name || entries.iter().any(|e| e.to_str() == Some(swapped.as_str())) {
            continue;
        }
        let Ok(original) = fs.stat(&dir.join(name)) else { continue };
        return match fs.stat(&dir.join(&swapped)) {
            Ok(other) if original.same_file(&other) => CaseMode::Insensitive,
            Ok(_) => continue,
            Err(e) if e.kind() == io::ErrorKind::NotFound => CaseMode::Sensitive,
            Err(_) => continue,
        };
    }
    CaseMode::Insensitive
}

/// Cache of directory listings, for checks that must see exact on-disk names
/// (a case-insensitive `stat` cannot tell `a.txt` from `A.txt`).
pub struct DirCache<'a> {
    fs: &'a dyn Fs,
    dirs: HashMap<PathBuf, HashSet<OsString>>,
}

impl<'a> DirCache<'a> {
    pub fn new(fs: &'a dyn Fs) -> Self {
        Self { fs, dirs: HashMap::new() }
    }

    /// Whether an entry with exactly this name exists.
    pub fn exact_exists(&mut self, path: &Path) -> bool {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return false;
        };
        let fs = self.fs;
        let listing = self
            .dirs
            .entry(parent.to_path_buf())
            .or_insert_with(|| fs.read_dir(parent).unwrap_or_default().into_iter().collect());
        listing.contains(name)
    }
}
