//! Metadata readers for the rename engine: audio tags (lofty), EXIF and
//! video track data (nom-exif) and content hashes, behind the engine's
//! [`MetaSource`] trait, with a cache and a parallel, cancellable prefetch.
//!
//! Reading never crashes the caller and never reads without bound: readers
//! are picked by file type, take only regular files, see a limited number of
//! bytes and run inside `catch_unwind`.

mod audio;
mod document;
mod hash;
mod image;
mod iptc;
mod kind;
mod pdf;
mod place;
mod source;
mod video;
mod xmp;

use std::collections::{BTreeSet, HashMap};
use std::io;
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
use source::Source;

/// Most bytes an EXIF or track parser may read from one file.
pub const READ_CAP: u64 = 16 * 1024 * 1024;

#[derive(Clone)]
struct Entry {
    len: u64,
    mtime: Option<SystemTime>,
    record: Option<Arc<MetaRecord>>,
}

/// Cached metadata, keyed by path and family. An entry is used only while
/// the file's size and modification time are unchanged. Failed reads are not
/// kept: a permission or a drive can come back without changing either.
pub struct MetaCache {
    fs: Arc<dyn Fs>,
    map: RwLock<HashMap<(PathBuf, Family), Entry>>,
}

impl MetaCache {
    /// `fs` provides size and modification time (the app passes its cache).
    pub fn new(fs: Arc<dyn Fs>) -> Self {
        Self { fs, map: RwLock::new(HashMap::new()) }
    }

    fn stamp(&self, path: &Path) -> io::Result<(u64, Option<SystemTime>)> {
        let t = self.fs.times(path)?;
        Ok((t.len, t.modified))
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
}

impl MetaSource for MetaCache {
    /// Reads every family in `families` for every file in `items` into the
    /// cache, in parallel. `progress(done, total)` is called now and then.
    /// Returns `false` when cancelled.
    fn prefetch(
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
            if let Ok(stamp) = self.stamp(path) {
                for &fam in &readers {
                    if self.cached(path, fam, stamp).is_none()
                        && let Ok(rec) = read_family(path, fam)
                    {
                        self.store(path, fam, stamp, rec);
                    }
                }
                let missing: Vec<HashAlg> =
                    algs.iter().copied().filter(|a| self.cached(path, Family::Hash(*a), stamp).is_none()).collect();
                if !missing.is_empty()
                    && let Ok(digests) = digests(path, &missing, cancel)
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

    fn read(&self, path: &Path, family: Family) -> io::Result<Option<Arc<MetaRecord>>> {
        let stamp = self.stamp(path)?;
        if let Some(hit) = self.cached(path, family, stamp) {
            return Ok(hit);
        }
        let rec = match family {
            Family::Hash(alg) => {
                digests(path, &[alg], &AtomicBool::new(false))?.pop().map(|(alg, hex)| Arc::new(hash::record(alg, hex)))
            }
            other => read_family(path, other)?,
        };
        self.store(path, family, stamp, rec.clone());
        Ok(rec)
    }
}

/// Digests of a file; none when it isn't a regular file or `cancel` was set.
fn digests(path: &Path, algs: &[HashAlg], cancel: &AtomicBool) -> io::Result<Vec<(HashAlg, String)>> {
    let Some(mut src) = Source::open(path)? else { return Ok(Vec::new()) };
    let digests = hash::digest(&mut src, algs, cancel);
    src.finish()?;
    Ok(digests.unwrap_or_default())
}

/// A video's values: what the recorder stored (date, size, device), plus the
/// technical data from the container's own tables.
fn read_video(src: &mut Source) -> Option<MetaRecord> {
    use edict_engine::metadata::MetaValue;
    use edict_engine::value::Value;
    let tech = video::read(src).unwrap_or_default();
    let mut r = image::read_track(src, tech.own_offset).unwrap_or_default();
    // The container's own header wins over the parser, which knows only
    // 32-bit times, but not over a date with the recorder's UTC offset.
    if let Some(header) = &tech.header {
        r.remove("video.duration");
        if !tech.own_offset {
            r.remove("video.date");
            r.extend(header.created.map(|t| ("video.date", MetaValue::Instant(t))));
        }
    }
    let mut put = |k: &'static str, v: Option<Value>| {
        if let Some(v) = v {
            r.insert(k, MetaValue::Value(v));
        }
    };
    put("video.duration", tech.header.and_then(|h| h.duration).map(Value::Int));
    put("video.codec", tech.codec.map(Value::Str));
    put("video.audio", tech.audio.map(Value::Str));
    put("video.fps", tech.fps.map(Value::Float));
    put("video.hdr", tech.hdr.map(|h| Value::Str(h.to_owned())));
    let side = |key: &str, stored: Option<u32>| match r.get(key) {
        Some(MetaValue::Value(Value::Int(n))) => u32::try_from(*n).ok(),
        _ => stored,
    };
    if let (Some(w @ 1..), Some(h @ 1..)) = (side("video.width", tech.width), side("video.height", tech.height)) {
        r.insert("video.resolution", MetaValue::Value(Value::Str(video::resolution_label(w, h))));
    }
    Some(r)
}

fn read_document(src: &mut Source, path: &Path) -> Option<MetaRecord> {
    use edict_engine::metadata::MetaValue;
    use edict_engine::value::Value;
    let doc = document::read(src, path)?;
    let mut r = MetaRecord::new();
    if let Some(t) = doc.title {
        r.insert("doc.title", MetaValue::Value(Value::Str(t)));
    }
    if let Some(a) = doc.author {
        r.insert("doc.author", MetaValue::Value(Value::Str(a)));
    }
    if let Some(p) = doc.pages {
        r.insert("doc.pages", MetaValue::Value(Value::Int(p)));
    }
    if let Some(d) = doc.date {
        r.insert("doc.date", d);
    }
    Some(r)
}

/// Runs a reader, turning a panic inside a parser into "no metadata".
fn guarded<T>(f: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(f)).ok()
}

/// Reads one family without caching. `None` when the file is not of a
/// matching type or says nothing; an error when it can't be read.
pub fn read_family(path: &Path, family: Family) -> io::Result<Option<Arc<MetaRecord>>> {
    let named = kind::by_extension(path);
    if named.is_some_and(|kind| !has(kind, family)) {
        return Ok(None);
    }
    let Some(mut src) = Source::open(path)? else { return Ok(None) };
    let record = guarded(|| {
        let kind = named.or_else(|| kind::sniff(&mut src)).filter(|kind| has(*kind, family));
        match (kind?, family) {
            (MediaKind::Audio, _) => audio::read(&mut src, path),
            (MediaKind::Image, Family::Xmp) => image::read_xmp(&mut src),
            (MediaKind::Image, _) => image::read_exif(&mut src),
            (MediaKind::Video, _) => read_video(&mut src),
            (MediaKind::Document, _) => read_document(&mut src, path),
        }
    });
    src.finish()?;
    Ok(record.flatten().filter(|r| !r.is_empty()).map(Arc::new))
}

/// Whether files of this kind can have values of `family`.
fn has(kind: MediaKind, family: Family) -> bool {
    match kind {
        MediaKind::Audio => family == Family::Audio,
        MediaKind::Image => matches!(family, Family::Image | Family::Xmp),
        MediaKind::Video => family == Family::Video,
        MediaKind::Document => family == Family::Document,
    }
}
