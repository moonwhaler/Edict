//! Metadata readers for the rename engine: audio tags (lofty), EXIF and
//! video track data (nom-exif) and content hashes, behind the engine's
//! [`MetaSource`] trait, with a cache and a parallel, cancellable prefetch.
//!
//! Reading never crashes the caller and never reads without bound: readers
//! are picked by file type, EXIF and track parsing see at most
//! [`READ_CAP`] bytes, and every read runs inside `catch_unwind`.

mod audio;
mod capped;
mod hash;
mod image;
mod kind;

use std::collections::{BTreeSet, HashMap};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::time::SystemTime;

use edict_engine::fs::Fs;
use edict_engine::metadata::{Family, HashAlg, MetaRecord, MetaSource};
use edict_engine::{Item, ItemKind};
use rayon::prelude::*;

pub use kind::{MediaKind, media_kind};

/// Most bytes an EXIF or track parser may read from one file.
pub const READ_CAP: u64 = 16 * 1024 * 1024;

#[derive(Clone)]
struct Entry {
    len: u64,
    mtime: Option<SystemTime>,
    record: Option<Arc<MetaRecord>>,
}

/// Cached metadata, keyed by path and family. An entry is used only while
/// the file's size and modification time are unchanged.
pub struct MetaCache {
    fs: Arc<dyn Fs>,
    map: RwLock<HashMap<(PathBuf, Family), Entry>>,
}

impl MetaCache {
    /// `fs` provides size and modification time (the app passes its cache).
    pub fn new(fs: Arc<dyn Fs>) -> Self {
        Self { fs, map: RwLock::new(HashMap::new()) }
    }

    pub fn clear(&self) {
        self.map.write().unwrap_or_else(|e| e.into_inner()).clear();
    }

    fn stamp(&self, path: &Path) -> Option<(u64, Option<SystemTime>)> {
        let t = self.fs.times(path).ok()?;
        Some((t.len, t.modified))
    }

    fn cached(&self, path: &Path, family: Family, stamp: (u64, Option<SystemTime>)) -> Option<Option<Arc<MetaRecord>>> {
        let map = self.map.read().unwrap_or_else(|e| e.into_inner());
        let e = map.get(&(path.to_path_buf(), family))?;
        (e.len == stamp.0 && e.mtime == stamp.1).then(|| e.record.clone())
    }

    fn store(&self, path: &Path, family: Family, stamp: (u64, Option<SystemTime>), record: Option<Arc<MetaRecord>>) {
        self.map
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert((path.to_path_buf(), family), Entry { len: stamp.0, mtime: stamp.1, record });
    }

    /// Reads every family in `families` for every file in `items` into the
    /// cache, in parallel. `progress(done, total)` is called now and then.
    /// Returns `false` when cancelled.
    pub fn prefetch(
        &self,
        items: &[Item],
        families: &BTreeSet<Family>,
        cancel: &AtomicBool,
        progress: &(dyn Fn(usize, usize) + Sync),
    ) -> bool {
        let mut readers: BTreeSet<Family> = BTreeSet::new();
        let mut algs: Vec<HashAlg> = Vec::new();
        for f in families {
            for r in f.readable() {
                match r {
                    Family::Hash(a) => {
                        if !algs.contains(a) {
                            algs.push(*a);
                        }
                    }
                    other => {
                        readers.insert(*other);
                    }
                }
            }
        }
        if readers.is_empty() && algs.is_empty() {
            return true;
        }
        let files: Vec<&Item> = items.iter().filter(|i| i.kind == ItemKind::File).collect();
        let total = files.len();
        let done = AtomicUsize::new(0);
        progress(0, total);
        files.par_iter().for_each(|item| {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let path = item.path.as_path();
            if let Some(stamp) = self.stamp(path) {
                for &fam in &readers {
                    if self.cached(path, fam, stamp).is_none() {
                        let rec = read_family(path, fam);
                        self.store(path, fam, stamp, rec);
                    }
                }
                let missing: Vec<HashAlg> =
                    algs.iter().copied().filter(|a| self.cached(path, Family::Hash(*a), stamp).is_none()).collect();
                if !missing.is_empty()
                    && let Some(digests) = guarded(|| hash::digest(path, &missing, cancel)).flatten()
                {
                    for (alg, hex) in digests {
                        self.store(path, Family::Hash(alg), stamp, Some(Arc::new(hash::record(alg, hex))));
                    }
                }
            }
            let n = done.fetch_add(1, Ordering::Relaxed) + 1;
            if n.is_multiple_of(64) || n == total {
                progress(n, total);
            }
        });
        !cancel.load(Ordering::Relaxed)
    }
}

impl MetaSource for MetaCache {
    fn prefetch(
        &self,
        items: &[Item],
        families: &BTreeSet<Family>,
        cancel: &AtomicBool,
        progress: &(dyn Fn(usize, usize) + Sync),
    ) -> bool {
        MetaCache::prefetch(self, items, families, cancel, progress)
    }

    fn read(&self, path: &Path, family: Family) -> Option<Arc<MetaRecord>> {
        let stamp = self.stamp(path)?;
        if let Some(hit) = self.cached(path, family, stamp) {
            return hit;
        }
        let rec = match family {
            Family::Hash(alg) => guarded(|| hash::digest(path, &[alg], &AtomicBool::new(false)))
                .flatten()
                .and_then(|mut d| d.pop())
                .map(|(alg, hex)| Arc::new(hash::record(alg, hex))),
            other => read_family(path, other),
        };
        self.store(path, family, stamp, rec.clone());
        rec
    }
}

/// Runs a reader, turning a panic inside a parser into "no metadata".
fn guarded<T>(f: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(f)).ok()
}

/// Reads one family without caching. `None` when the file is not of a
/// matching type or nothing could be read.
pub fn read_family(path: &Path, family: Family) -> Option<Arc<MetaRecord>> {
    let kind = media_kind(path)?;
    let rec = match (family, kind) {
        (Family::Audio, MediaKind::Audio) => guarded(|| audio::read(path))?,
        (Family::Image, MediaKind::Image) => guarded(|| image::read_exif(path))?,
        (Family::Video, MediaKind::Video) => guarded(|| image::read_track(path))?,
        _ => return None,
    }?;
    (!rec.is_empty()).then(|| Arc::new(rec))
}
