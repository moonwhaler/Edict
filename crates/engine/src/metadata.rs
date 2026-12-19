//! The seam between the engine and metadata readers (audio tags, EXIF,
//! video, hashes). The engine owns the token catalogue; the `edict-meta`
//! crate implements [`MetaSource`].

use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::sync::Arc;

use jiff::tz::TimeZone;

use crate::value::Value;

/// Hash algorithms for `hash.*` tokens. Each is read (and cached) on its own,
/// but a prefetch computes all wanted algorithms in one pass over the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum HashAlg {
    Crc32,
    Md5,
    Sha1,
    Sha256,
    Blake3,
}

impl HashAlg {
    pub const ALL: [HashAlg; 5] = [HashAlg::Crc32, HashAlg::Md5, HashAlg::Sha1, HashAlg::Sha256, HashAlg::Blake3];

    pub fn token(self) -> &'static str {
        match self {
            HashAlg::Crc32 => "hash.crc32",
            HashAlg::Md5 => "hash.md5",
            HashAlg::Sha1 => "hash.sha1",
            HashAlg::Sha256 => "hash.sha256",
            HashAlg::Blake3 => "hash.blake3",
        }
    }
}

/// Where a token's value comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Family {
    /// Name, path and filesystem metadata: always available.
    File,
    Audio,
    /// EXIF.
    Image,
    /// Caption data (XMP, IPTC) and place of an image.
    Xmp,
    Video,
    /// Title, author and pages of PDF, EPUB and office documents.
    Document,
    /// `media.*`: the first of image, video and audio that has a value.
    Media,
    Hash(HashAlg),
}

impl Family {
    pub fn title(self) -> &'static str {
        match self {
            Family::File => "File",
            Family::Audio => "Audio",
            Family::Image | Family::Xmp => "Image (EXIF)",
            Family::Video => "Video",
            Family::Document => "Document",
            Family::Media => "Media",
            Family::Hash(_) => "Hash",
        }
    }

    /// The families that are actually read for this one (`Media` reads
    /// image, video and audio; `File` needs no reader).
    pub fn readable(self) -> &'static [Family] {
        match self {
            Family::File => &[],
            Family::Media => &[Family::Image, Family::Video, Family::Audio],
            Family::Audio => &[Family::Audio],
            Family::Image => &[Family::Image],
            Family::Xmp => &[Family::Xmp],
            Family::Video => &[Family::Video],
            Family::Document => &[Family::Document],
            Family::Hash(HashAlg::Crc32) => &[Family::Hash(HashAlg::Crc32)],
            Family::Hash(HashAlg::Md5) => &[Family::Hash(HashAlg::Md5)],
            Family::Hash(HashAlg::Sha1) => &[Family::Hash(HashAlg::Sha1)],
            Family::Hash(HashAlg::Sha256) => &[Family::Hash(HashAlg::Sha256)],
            Family::Hash(HashAlg::Blake3) => &[Family::Hash(HashAlg::Blake3)],
        }
    }

    /// Values of this family are read from the file's content by one reader
    /// (not the name or file system, not a mix of readers, not a checksum).
    pub fn slot_is_read(self) -> bool {
        matches!(self, Family::Audio | Family::Image | Family::Xmp | Family::Video | Family::Document)
    }

    /// Slot of a readable family in per-item caches.
    pub(crate) fn slot(self) -> Option<usize> {
        Some(match self {
            Family::Audio => 0,
            Family::Image => 1,
            Family::Video => 2,
            Family::Document => 3,
            Family::Xmp => 4,
            Family::Hash(a) => 5 + a as usize,
            Family::File | Family::Media => return None,
        })
    }
}

pub(crate) const SLOTS: usize = 10;

/// A value as read from a file. A date whose own UTC offset is stored with it
/// is a [`Value::DateTime`]; the other dates get the batch's time zone when a
/// template uses them.
#[derive(Debug, Clone, PartialEq)]
pub enum MetaValue {
    Value(Value),
    /// A local date without a time zone (most EXIF dates).
    Naive(jiff::civil::DateTime),
    /// A moment stored in UTC (video headers).
    Instant(jiff::Timestamp),
}

impl MetaValue {
    pub fn to_value(&self, tz: &TimeZone) -> Value {
        match self {
            MetaValue::Value(v) => v.clone(),
            MetaValue::Naive(dt) => match dt.to_zoned_datetime(tz.clone()) {
                Ok(z) => Value::DateTime(z),
                Err(_) => Value::Missing,
            },
            MetaValue::Instant(ts) => Value::DateTime(ts.to_zoned_datetime(tz.clone())),
        }
    }
}

impl From<Value> for MetaValue {
    fn from(v: Value) -> Self {
        MetaValue::Value(v)
    }
}

/// Values read for one family of one file, keyed by full token name
/// (`"audio.title"`). An empty record means "nothing found".
pub type MetaRecord = HashMap<&'static str, MetaValue>;

/// Reads metadata. Implementations cache and must be cheap on repeated calls.
pub trait MetaSource: Send + Sync {
    /// `None` when the file has nothing of this family; an error when that
    /// can't be told because the file can't be read.
    fn read(&self, path: &Path, family: Family) -> io::Result<Option<Arc<MetaRecord>>>;

    /// Reads `families` for all `items` ahead of evaluation (in parallel,
    /// cancellable). Returns `false` when cancelled. The default does nothing:
    /// values are then read on first use.
    fn prefetch(
        &self,
        _items: &[crate::model::Item],
        _families: &std::collections::BTreeSet<Family>,
        _cancel: &std::sync::atomic::AtomicBool,
        _progress: &(dyn Fn(usize, usize) + Sync),
    ) -> bool {
        true
    }
}
