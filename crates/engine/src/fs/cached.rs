use std::collections::HashMap;
use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use super::{FileTimes, Fs, Identity};

type Cached<T> = Result<T, (io::ErrorKind, String)>;

fn store<T: Clone>(r: &io::Result<T>) -> Cached<T> {
    match r {
        Ok(v) => Ok(v.clone()),
        Err(e) => Err((e.kind(), e.to_string())),
    }
}

fn load<T: Clone>(c: &Cached<T>) -> io::Result<T> {
    match c {
        Ok(v) => Ok(v.clone()),
        Err((kind, msg)) => Err(io::Error::new(*kind, msg.clone())),
    }
}

/// Read cache over another [`Fs`], for the live preview: once an entry has
/// been looked at, recomputing the preview costs no disk I/O. Negative results
/// (not found) are cached too; they are the most common lookup.
///
/// The cache can be stale. That is safe: the executor works on the real
/// filesystem and re-verifies every operation. Call [`CachedFs::invalidate_all`]
/// after a run, an undo, a rescan, or when the window regains focus.
pub struct CachedFs {
    inner: Arc<dyn Fs>,
    stats: RwLock<HashMap<OsString, Cached<Identity>>>,
    dirs: RwLock<HashMap<OsString, Cached<Vec<OsString>>>>,
    times: RwLock<HashMap<OsString, Cached<FileTimes>>>,
    /// Counts the invalidations: an answer fetched before one is not kept.
    epoch: AtomicU64,
}

impl CachedFs {
    pub fn new(inner: Arc<dyn Fs>) -> Self {
        Self {
            inner,
            stats: RwLock::default(),
            dirs: RwLock::default(),
            times: RwLock::default(),
            epoch: AtomicU64::new(0),
        }
    }

    pub fn invalidate_all(&self) {
        for_each_map(self, |m| m.clear(), |m| m.clear(), |m| m.clear());
    }

    /// Forgets `path`, everything below it, and its parent's listing.
    pub fn invalidate(&self, path: &Path) {
        let parent = path.parent();
        let gone = |k: &OsString| {
            let p = Path::new(k);
            p.starts_with(path) || Some(p) == parent
        };
        for_each_map(self, |m| m.retain(|k, _| !gone(k)), |m| m.retain(|k, _| !gone(k)), |m| m.retain(|k, _| !gone(k)));
    }

    fn cached<T: Clone>(
        &self,
        map: &RwLock<HashMap<OsString, Cached<T>>>,
        path: &Path,
        fetch: impl FnOnce() -> io::Result<T>,
    ) -> io::Result<T> {
        // Keyed by raw bytes: hashing a `Path` walks its components, which is slow.
        if let Some(hit) = map.read().unwrap_or_else(std::sync::PoisonError::into_inner).get(path.as_os_str()) {
            return load(hit);
        }
        let epoch = self.epoch.load(Ordering::SeqCst);
        let r = fetch();
        let mut map = map.write().unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.epoch.load(Ordering::SeqCst) == epoch {
            map.insert(path.as_os_str().to_os_string(), store(&r));
        }
        r
    }
}

fn for_each_map(
    c: &CachedFs,
    a: impl FnOnce(&mut HashMap<OsString, Cached<Identity>>),
    b: impl FnOnce(&mut HashMap<OsString, Cached<Vec<OsString>>>),
    t: impl FnOnce(&mut HashMap<OsString, Cached<FileTimes>>),
) {
    c.epoch.fetch_add(1, Ordering::SeqCst);
    a(&mut c.stats.write().unwrap_or_else(std::sync::PoisonError::into_inner));
    b(&mut c.dirs.write().unwrap_or_else(std::sync::PoisonError::into_inner));
    t(&mut c.times.write().unwrap_or_else(std::sync::PoisonError::into_inner));
}

impl Fs for CachedFs {
    fn stat(&self, path: &Path) -> io::Result<Identity> {
        self.cached(&self.stats, path, || self.inner.stat(path))
    }

    fn read_dir(&self, path: &Path) -> io::Result<Vec<OsString>> {
        self.cached(&self.dirs, path, || self.inner.read_dir(path))
    }

    fn times(&self, path: &Path) -> io::Result<FileTimes> {
        self.cached(&self.times, path, || self.inner.times(path))
    }

    fn rename_noreplace(&self, from: &Path, to: &Path) -> io::Result<()> {
        let r = self.inner.rename_noreplace(from, to);
        self.invalidate(from);
        self.invalidate(to);
        r
    }

    fn create_dir(&self, path: &Path) -> io::Result<()> {
        let r = self.inner.create_dir(path);
        self.invalidate(path);
        r
    }

    fn remove_dir(&self, path: &Path) -> io::Result<()> {
        let r = self.inner.remove_dir(path);
        self.invalidate(path);
        r
    }

    fn copy_file(&self, from: &Path, to: &Path, cancel: &std::sync::atomic::AtomicBool) -> io::Result<()> {
        let r = self.inner.copy_file(from, to, cancel);
        self.invalidate(to);
        r
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        let r = self.inner.remove_file(path);
        self.invalidate(path);
        r
    }

    fn sync_dir(&self, dir: &Path) -> io::Result<()> {
        self.inner.sync_dir(dir)
    }

    fn available_space(&self, path: &Path) -> io::Result<u64> {
        self.inner.available_space(path)
    }

    fn same_content(&self, a: &Path, b: &Path) -> io::Result<bool> {
        self.inner.same_content(a, b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::FakeFs;

    #[test]
    fn caches_hits_and_misses_until_invalidated() {
        let fake = Arc::new(FakeFs::new(false));
        fake.add_file("/r/a", 1);
        let c = CachedFs::new(fake.clone());
        assert!(c.stat(Path::new("/r/a")).is_ok());
        assert_eq!(c.stat(Path::new("/r/b")).unwrap_err().kind(), io::ErrorKind::NotFound);
        // Changes behind the cache's back are not seen...
        fake.add_file("/r/b", 2);
        assert!(c.stat(Path::new("/r/b")).is_err());
        // ...until invalidated.
        c.invalidate(Path::new("/r/b"));
        assert!(c.stat(Path::new("/r/b")).is_ok());
        fake.rename_noreplace(Path::new("/r/a"), Path::new("/r/z")).unwrap();
        assert!(c.stat(Path::new("/r/a")).is_ok());
        c.invalidate_all();
        assert!(c.stat(Path::new("/r/a")).is_err());
    }

    #[test]
    fn an_answer_from_before_an_invalidation_is_not_kept() {
        let fake = Arc::new(FakeFs::new(false));
        fake.add_file("/r/a", 1);
        let (a, b) = (Path::new("/r/a"), Path::new("/r/b"));
        let c = CachedFs::new(fake.clone());
        // Another thread renames the file while this one reads it.
        let read = c.cached(&c.stats, a, || {
            let before = fake.stat(a);
            fake.rename_noreplace(a, b).unwrap();
            c.invalidate_all();
            before
        });
        assert!(read.is_ok());
        assert!(c.stat(a).is_err());
    }
}
