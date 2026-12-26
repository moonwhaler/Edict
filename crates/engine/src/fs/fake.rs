use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};

use unicode_normalization::UnicodeNormalization;

use super::{FileId, FileTimes, Fs, Identity};
use crate::model::ItemKind;

/// In-memory filesystem for tests.
///
/// - optional case-insensitivity and Unicode normalisation (NTFS / APFS-like)
/// - per-subtree device numbers, so cross-device renames fail like on disk
/// - fault injection: fail the n-th mutating operation
pub struct FakeFs {
    state: RwLock<State>,
}

struct State {
    case_insensitive: bool,
    entries: BTreeMap<String, Entry>,
    mounts: Vec<(String, u64)>,
    next_ino: u64,
    mutations: usize,
    fail_at: Option<usize>,
    space: u64,
    renumbers: bool,
}

#[derive(Clone, Debug)]
struct Entry {
    path: PathBuf,
    kind: ItemKind,
    ino: u64,
    len: u64,
    mtime: i64,
}

impl State {
    fn key(&self, path: &Path) -> String {
        let mut key = String::new();
        for c in path.components() {
            if let Component::Normal(s) = c {
                let s: String = s.to_string_lossy().nfc().collect();
                key.push('/');
                if self.case_insensitive {
                    key.push_str(&s.to_lowercase());
                } else {
                    key.push_str(&s);
                }
            }
        }
        key
    }

    fn dev_for(&self, key: &str) -> u64 {
        self.mounts
            .iter()
            .filter(|(m, _)| key == m || key.starts_with(&format!("{m}/")))
            .max_by_key(|(m, _)| m.len())
            .map_or(1, |(_, d)| *d)
    }

    fn parent_ok(&self, path: &Path) -> io::Result<()> {
        let Some(parent) = path.parent() else { return Ok(()) };
        let key = self.key(parent);
        if key.is_empty() {
            return Ok(());
        }
        match self.entries.get(&key) {
            Some(e) if e.kind == ItemKind::Dir => Ok(()),
            Some(_) => Err(io::Error::from(io::ErrorKind::NotADirectory)),
            None => Err(io::Error::from(io::ErrorKind::NotFound)),
        }
    }

    fn mutate(&mut self) -> io::Result<()> {
        let n = self.mutations;
        self.mutations += 1;
        if self.fail_at == Some(n) {
            self.fail_at = None;
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "injected failure"));
        }
        Ok(())
    }

    fn insert(&mut self, path: &Path, kind: ItemKind, len: u64) {
        let key = self.key(path);
        self.next_ino += 1;
        self.entries.insert(key, Entry { path: path.to_path_buf(), kind, ino: self.next_ino, len, mtime: 0 });
    }
}

impl FakeFs {
    pub fn new(case_insensitive: bool) -> Self {
        Self {
            state: RwLock::new(State {
                case_insensitive,
                entries: BTreeMap::new(),
                mounts: Vec::new(),
                next_ino: 0,
                mutations: 0,
                fail_at: None,
                space: u64::MAX,
                renumbers: false,
            }),
        }
    }

    fn lock(&self) -> RwLockWriteGuard<'_, State> {
        self.state.write().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn read(&self) -> RwLockReadGuard<'_, State> {
        self.state.read().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Creates a directory and its missing parents.
    pub fn add_dir(&self, path: impl AsRef<Path>) {
        let path = path.as_ref();
        let mut st = self.lock();
        let mut cur = PathBuf::new();
        for c in path.components() {
            cur.push(c);
            if matches!(c, Component::Normal(_)) && !st.entries.contains_key(&st.key(&cur)) {
                st.insert(&cur, ItemKind::Dir, 0);
            }
        }
    }

    /// Creates a file (and missing parent directories) with the given size.
    pub fn add_file(&self, path: impl AsRef<Path>, len: u64) {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            self.add_dir(parent);
        }
        self.lock().insert(path, ItemKind::File, len);
    }

    /// Creates a file with a given modification time (copies keep it).
    pub fn add_file_mtime(&self, path: impl AsRef<Path>, len: u64, mtime: i64) {
        let path = path.as_ref();
        self.add_file(path, len);
        let mut st = self.lock();
        let key = st.key(path);
        if let Some(e) = st.entries.get_mut(&key) {
            e.mtime = mtime;
        }
    }

    /// Changes a file's size and modification time in place.
    pub fn edit_file(&self, path: impl AsRef<Path>, len: u64, mtime: i64) {
        let mut st = self.lock();
        let key = st.key(path.as_ref());
        if let Some(e) = st.entries.get_mut(&key) {
            (e.len, e.mtime) = (len, mtime);
        }
    }

    /// Free space reported for every volume.
    pub fn set_space(&self, bytes: u64) {
        self.lock().space = bytes;
    }

    /// Everything below `path` gets device number `dev`.
    pub fn mount(&self, path: impl AsRef<Path>, dev: u64) {
        let mut st = self.lock();
        let key = st.key(path.as_ref());
        st.mounts.push((key, dev));
    }

    /// Mounts the drive again, on a filesystem that then gives its files other
    /// inode numbers.
    pub fn renumber(&self) {
        let mut st = self.lock();
        st.renumbers = true;
        let first = st.next_ino + 1;
        st.next_ino += st.entries.len() as u64;
        for (ino, e) in (first..).zip(st.entries.values_mut()) {
            e.ino = ino;
        }
    }

    /// Gives the file `from` a second name.
    pub fn hard_link(&self, from: impl AsRef<Path>, to: impl AsRef<Path>) {
        let mut st = self.lock();
        let (from, to) = (st.key(from.as_ref()), (st.key(to.as_ref()), to.as_ref()));
        if let Some(e) = st.entries.get(&from).cloned() {
            st.entries.insert(to.0, Entry { path: to.1.to_path_buf(), ..e });
        }
    }

    /// The n-th mutating operation from now (0-based) fails once.
    pub fn fail_after(&self, n: usize) {
        let mut st = self.lock();
        st.fail_at = Some(st.mutations + n);
    }

    /// Snapshot: every entry's exact path with its inode, sorted.
    pub fn snapshot(&self) -> Vec<(PathBuf, u64)> {
        let st = self.read();
        let mut v: Vec<_> = st.entries.values().map(|e| (e.path.clone(), e.ino)).collect();
        v.sort();
        v
    }
}

impl Fs for FakeFs {
    fn stat(&self, path: &Path) -> io::Result<Identity> {
        let st = self.read();
        st.parent_ok(path)?;
        let key = st.key(path);
        if key.is_empty() {
            // The root always exists.
            return Ok(Identity {
                id: Some(FileId { dev: 1, ino: 0 }),
                kind: ItemKind::Dir,
                len: 0,
                mtime_ns: Some(0),
            });
        }
        let e = st.entries.get(&key).ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        Ok(Identity {
            id: Some(FileId { dev: st.dev_for(&key), ino: e.ino }),
            kind: e.kind,
            len: e.len,
            mtime_ns: Some(e.mtime),
        })
    }

    fn read_dir(&self, path: &Path) -> io::Result<Vec<OsString>> {
        let st = self.read();
        let key = st.key(path);
        if !key.is_empty() {
            match st.entries.get(&key) {
                Some(e) if e.kind == ItemKind::Dir => {}
                Some(_) => return Err(io::Error::from(io::ErrorKind::NotADirectory)),
                None => return Err(io::Error::from(io::ErrorKind::NotFound)),
            }
        }
        let prefix = format!("{key}/");
        Ok(st
            .entries
            .iter()
            .filter(|(k, _)| k.starts_with(&prefix) && !k[prefix.len()..].contains('/'))
            .filter_map(|(_, e)| e.path.file_name().map(|n| n.to_os_string()))
            .collect())
    }

    fn rename_noreplace(&self, from: &Path, to: &Path) -> io::Result<()> {
        let mut st = self.lock();
        st.mutate()?;
        st.parent_ok(from)?;
        st.parent_ok(to)?;
        let from_key = st.key(from);
        let to_key = st.key(to);
        let entry = st.entries.get(&from_key).cloned().ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        if st.entries.contains_key(&to_key) {
            // Like renameat2(RENAME_NOREPLACE): even a case-only rename of the
            // same file reports "exists" on a case-insensitive filesystem.
            return Err(io::Error::from(io::ErrorKind::AlreadyExists));
        }
        if to_key.starts_with(&format!("{from_key}/")) {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        if st.dev_for(&to_key) != st.dev_for(&from_key) {
            return Err(io::Error::from(io::ErrorKind::CrossesDevices));
        }
        st.entries.remove(&from_key);
        st.entries.insert(to_key.clone(), Entry { path: to.to_path_buf(), ..entry.clone() });
        if entry.kind == ItemKind::Dir {
            let prefix = format!("{from_key}/");
            let moved: Vec<String> = st.entries.keys().filter(|k| k.starts_with(&prefix)).cloned().collect();
            for k in moved {
                let Some(mut e) = st.entries.remove(&k) else { continue };
                let rest = e.path.strip_prefix(&entry.path).map(Path::to_path_buf).unwrap_or_default();
                e.path = to.join(rest);
                st.entries.insert(format!("{to_key}{}", &k[from_key.len()..]), e);
            }
        }
        Ok(())
    }

    fn times(&self, path: &Path) -> io::Result<FileTimes> {
        let st = self.read();
        let e = st.entries.get(&st.key(path)).ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        Ok(FileTimes { len: e.len, created: None, modified: None, changed: None })
    }

    fn copy_file(&self, from: &Path, to: &Path, cancel: &std::sync::atomic::AtomicBool) -> io::Result<()> {
        let mut st = self.lock();
        st.mutate()?;
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        st.parent_ok(from)?;
        st.parent_ok(to)?;
        let src = st.entries.get(&st.key(from)).cloned().ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        if src.kind != ItemKind::File {
            return Err(io::Error::from(io::ErrorKind::IsADirectory));
        }
        let to_key = st.key(to);
        if st.entries.contains_key(&to_key) {
            return Err(io::Error::from(io::ErrorKind::AlreadyExists));
        }
        st.next_ino += 1;
        let ino = st.next_ino;
        st.entries.insert(
            to_key,
            Entry { path: to.to_path_buf(), kind: ItemKind::File, ino, len: src.len, mtime: src.mtime },
        );
        Ok(())
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        let mut st = self.lock();
        st.mutate()?;
        let key = st.key(path);
        match st.entries.get(&key) {
            Some(e) if e.kind == ItemKind::File => {}
            Some(_) => return Err(io::Error::from(io::ErrorKind::IsADirectory)),
            None => return Err(io::Error::from(io::ErrorKind::NotFound)),
        }
        st.entries.remove(&key);
        Ok(())
    }

    fn renumbers_files(&self, _dir: &Path) -> bool {
        self.read().renumbers
    }

    fn available_space(&self, _path: &Path) -> io::Result<u64> {
        Ok(self.read().space)
    }

    fn same_content(&self, a: &Path, b: &Path) -> io::Result<bool> {
        let st = self.read();
        let get = |p: &Path| st.entries.get(&st.key(p)).map(|e| e.len);
        match (get(a), get(b)) {
            (Some(x), Some(y)) => Ok(x == y),
            _ => Err(io::Error::from(io::ErrorKind::NotFound)),
        }
    }

    fn create_dir(&self, path: &Path) -> io::Result<()> {
        let mut st = self.lock();
        st.mutate()?;
        st.parent_ok(path)?;
        if st.entries.contains_key(&st.key(path)) {
            return Err(io::Error::from(io::ErrorKind::AlreadyExists));
        }
        st.insert(path, ItemKind::Dir, 0);
        Ok(())
    }

    fn remove_dir(&self, path: &Path) -> io::Result<()> {
        let mut st = self.lock();
        st.mutate()?;
        let key = st.key(path);
        match st.entries.get(&key) {
            Some(e) if e.kind == ItemKind::Dir => {}
            Some(_) => return Err(io::Error::from(io::ErrorKind::NotADirectory)),
            None => return Err(io::Error::from(io::ErrorKind::NotFound)),
        }
        let prefix = format!("{key}/");
        if st.entries.keys().any(|k| k.starts_with(&prefix)) {
            return Err(io::Error::from(io::ErrorKind::DirectoryNotEmpty));
        }
        st.entries.remove(&key);
        Ok(())
    }
}
