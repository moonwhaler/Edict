use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

use unicode_normalization::UnicodeNormalization;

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

/// The names in a folder.
struct Listing {
    names: Vec<OsString>,
    /// The names as [`fold`] writes them, made at the first question.
    folded: OnceLock<HashSet<String>>,
}

impl Listing {
    fn new(names: Vec<OsString>) -> Self {
        Self { names, folded: OnceLock::new() }
    }

    /// Whether an entry might answer to `name`. A wrong "yes" costs a look at
    /// the disk; a "no" is final.
    fn may_have(&self, name: &str) -> bool {
        // A short Windows name (`PROGRA~1`) is never listed.
        if name.contains('~') {
            return true;
        }
        let folded = self.folded.get_or_init(|| self.names.iter().filter_map(|n| n.to_str()).map(fold).collect());
        folded.contains(&fold(name))
    }
}

/// The same text for all spellings of a name that some filesystem takes for
/// one: whatever their case, their accents' encoding, `ß` or `ss`, dots and
/// spaces at the end or characters that show nothing.
fn fold(name: &str) -> String {
    let name = name.trim_end_matches(['.', ' ']);
    if name.is_ascii() {
        return name.to_ascii_uppercase();
    }
    let plain: String = name.nfkd().filter(|c| !is_ignorable(*c)).collect();
    plain.to_lowercase().to_uppercase().nfkd().collect()
}

/// The characters that Unicode calls default ignorable, such as soft hyphens,
/// joiners and variation selectors.
fn is_ignorable(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}'..='\u{1160}' | '\u{17b4}'..='\u{17b5}' | '\u{180b}'..='\u{180f}'
        | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{3164}'
        | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fff8}' | '\u{1bca0}'..='\u{1bca3}'
        | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
}

/// Read cache over another [`Fs`], for the live preview: once the folders
/// have been listed, recomputing the preview costs no disk I/O. Names a
/// listing rules out are not looked up and not kept, so new names (they change
/// with every keystroke) cost neither time nor memory.
///
/// The cache can be stale. That is safe: the executor works on the real
/// filesystem and re-verifies every operation. Call [`CachedFs::invalidate_all`]
/// after a run, an undo, a rescan, or when the window regains focus.
pub struct CachedFs {
    inner: Arc<dyn Fs>,
    stats: RwLock<HashMap<OsString, Cached<Identity>>>,
    dirs: RwLock<HashMap<OsString, Cached<Arc<Listing>>>>,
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

    /// Whether a listing read before shows that nothing is at `path`: its
    /// folder has no such name, or the folder itself is missing.
    fn ruled_out(&self, path: &Path) -> bool {
        let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else { return false };
        match kept(&self.dirs, dir) {
            Some(Ok(listing)) => name.to_str().is_some_and(|n| !listing.may_have(n)),
            _ => self.ruled_out(dir),
        }
    }

    fn cached<T: Clone>(
        &self,
        map: &RwLock<HashMap<OsString, Cached<T>>>,
        path: &Path,
        fetch: impl FnOnce() -> io::Result<T>,
    ) -> io::Result<T> {
        if let Some(hit) = kept(map, path) {
            return hit;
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

/// What is known about `path`. Keyed by raw bytes: hashing a `Path` walks its
/// components, which is slow.
fn kept<T: Clone>(map: &RwLock<HashMap<OsString, Cached<T>>>, path: &Path) -> Option<io::Result<T>> {
    map.read().unwrap_or_else(std::sync::PoisonError::into_inner).get(path.as_os_str()).map(load)
}

fn for_each_map(
    c: &CachedFs,
    a: impl FnOnce(&mut HashMap<OsString, Cached<Identity>>),
    b: impl FnOnce(&mut HashMap<OsString, Cached<Arc<Listing>>>),
    t: impl FnOnce(&mut HashMap<OsString, Cached<FileTimes>>),
) {
    c.epoch.fetch_add(1, Ordering::SeqCst);
    a(&mut c.stats.write().unwrap_or_else(std::sync::PoisonError::into_inner));
    b(&mut c.dirs.write().unwrap_or_else(std::sync::PoisonError::into_inner));
    t(&mut c.times.write().unwrap_or_else(std::sync::PoisonError::into_inner));
}

impl Fs for CachedFs {
    fn stat(&self, path: &Path) -> io::Result<Identity> {
        if let Some(known) = kept(&self.stats, path) {
            return known;
        }
        if self.ruled_out(path) {
            return Err(io::Error::from(io::ErrorKind::NotFound));
        }
        self.cached(&self.stats, path, || self.inner.stat(path))
    }

    fn read_dir(&self, path: &Path) -> io::Result<Vec<OsString>> {
        let listing = self.cached(&self.dirs, path, || self.inner.read_dir(path).map(|n| Arc::new(Listing::new(n))))?;
        Ok(listing.names.clone())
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

    fn renumbers_files(&self, dir: &Path) -> bool {
        self.inner.renumbers_files(dir)
    }

    fn link_target(&self, path: &Path) -> Option<PathBuf> {
        self.inner.link_target(path)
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

    #[test]
    fn a_name_the_listing_rules_out_is_neither_looked_up_nor_kept() {
        let fake = Arc::new(FakeFs::new(true));
        fake.add_file("/r/Straße.txt", 1);
        fake.add_file("/r/sub/a", 1);
        let c = CachedFs::new(fake.clone());
        c.read_dir(Path::new("/r")).unwrap();
        // The listing is the state the preview shows until it is forgotten.
        fake.add_file("/r/new.txt", 1);
        fake.add_file("/r/gone/deep/x", 1);
        for free in ["/r/new.txt", "/r/gone", "/r/gone/deep/x"] {
            assert_eq!(c.stat(Path::new(free)).unwrap_err().kind(), io::ErrorKind::NotFound, "{free}");
        }
        assert!(c.stats.read().unwrap().is_empty());
        // Spellings the disk may take for a listed name are looked up, and so
        // is what lies in a listed folder.
        assert!(c.stat(Path::new("/r/STRAßE.TXT")).is_ok());
        assert!(c.stat(Path::new("/r/sub/a")).is_ok());
        c.invalidate_all();
        assert!(c.stat(Path::new("/r/new.txt")).is_ok());
    }

    /// Linux on FAT, and Windows, leave dots and spaces off the end; folders
    /// that ignore case on ext4 and f2fs skip characters that show nothing.
    #[test]
    fn what_a_drive_leaves_out_of_a_name_rules_nothing_out() {
        let listing = Listing::new(vec!["Notes".into(), "\u{2764}\u{fe0f}.jpg".into(), "co\u{ad}op".into()]);
        for name in ["notes.", "Notes .", "\u{2764}.jpg", "coop", "No\u{200b}tes"] {
            assert!(listing.may_have(name), "{name:?}");
        }
        assert!(!listing.may_have(".Notes"));
    }

    #[test]
    fn a_name_that_may_be_a_short_one_is_looked_up() {
        let listing = Listing::new(vec!["Program Files".into()]);
        assert!(listing.may_have("PROGRA~1"));
        assert!(!listing.may_have("Programs"));
    }

    /// Wherever the planner sees one name, the listing does too.
    #[test]
    fn folding_joins_every_spelling_of_a_letter() {
        for c in (0..0x2_0000).filter_map(char::from_u32) {
            let name = c.to_string();
            for other in [name.to_lowercase(), name.to_uppercase(), name.nfc().collect(), name.nfd().collect()] {
                assert_eq!(fold(&name), fold(&other), "{c:?} {other:?}");
            }
        }
        for (a, b) in [("straße", "STRASSE"), ("Cafe\u{301}", "CAFÉ"), ("\u{212a}", "k"), ("ẞ", "ss")] {
            assert_eq!(fold(a), fold(b));
        }
    }
}
