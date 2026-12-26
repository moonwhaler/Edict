//! Tokens: named values a template can use. The catalogue lists every
//! token of every family; values of metadata families come from a
//! [`MetaSource`] (the `edict-meta` crate).

use std::io;
use std::sync::{Arc, OnceLock};

use jiff::tz::TimeZone;

use crate::fs::{FileTimes, Fs};
use crate::metadata::{Family, HashAlg, MetaRecord, MetaSource, SLOTS};
use crate::model::{Item, ItemKind, NameParts};
use crate::problem::Problem;
use crate::value::{Value, ValueKind};

pub struct TokenInfo {
    pub name: &'static str,
    pub kind: ValueKind,
    pub family: Family,
    pub doc: &'static str,
    pub example: &'static str,
}

const fn t(name: &'static str, kind: ValueKind, doc: &'static str, example: &'static str) -> TokenInfo {
    TokenInfo { name, kind, family: Family::File, doc, example }
}

const fn m(family: Family, name: &'static str, kind: ValueKind, doc: &'static str, example: &'static str) -> TokenInfo {
    TokenInfo { name, kind, family, doc, example }
}

use Family::{Audio, Document, Hash, Image, Media, Video, Xmp};
use ValueKind::{DateTime, Float, Int, Str};

/// Every token this version knows. `name`, `stem`, `ext` and `dir` are the
/// *current* name (after earlier steps); `orig.*` is the name before any step.
pub const TOKENS: &[TokenInfo] = &[
    t("name", Str, "Current file name with extension.", "holiday.jpg"),
    t("stem", Str, "Current name without extension.", "holiday"),
    t("ext", Str, "Current extension without the dot (empty if none).", "jpg"),
    t("dir", Str, "Current folders below the root, joined with /.", "2024/summer"),
    t("orig.name", Str, "Original file name.", "IMG_0042.JPG"),
    t("orig.stem", Str, "Original name without extension.", "IMG_0042"),
    t("orig.ext", Str, "Original extension.", "JPG"),
    t("orig.episode", Int, "Episode number in the original name (S01E02, 1x02, Show - 02).", "2"),
    t("parent", Str, "Name of the folder the item is in.", "Summer"),
    t("parent2", Str, "Name of the folder above that.", "2024"),
    t("path", Str, "Original path below the root, with /.", "2024/Summer/IMG_0042.JPG"),
    t("depth", Int, "Number of folders between the root and the item.", "2"),
    t("kind", Str, "\"file\" or \"folder\".", "file"),
    t("size", Int, "Size in bytes (files only).", "2483991"),
    t("created", DateTime, "Creation time (where the filesystem records it).", "2024-07-14"),
    t("modified", DateTime, "Last modification time.", "2024-07-15"),
    m(Audio, "audio.title", Str, "Track title tag.", "Blue in Green"),
    m(Audio, "audio.artist", Str, "Track artist tag.", "Miles Davis"),
    m(Audio, "audio.album", Str, "Album tag.", "Kind of Blue"),
    m(Audio, "audio.albumartist", Str, "Album artist tag.", "Miles Davis"),
    m(Audio, "audio.track", Int, "Track number.", "3"),
    m(Audio, "audio.tracktotal", Int, "Number of tracks on the disc.", "5"),
    m(Audio, "audio.disc", Int, "Disc number.", "1"),
    m(Audio, "audio.disctotal", Int, "Number of discs.", "1"),
    m(Audio, "audio.year", Int, "Release year.", "1959"),
    m(Audio, "audio.date", DateTime, "Full release date, when the tag has one.", "1959-08-17"),
    m(Audio, "audio.genre", Str, "Genre tag.", "Jazz"),
    m(Audio, "audio.composer", Str, "Composer tag.", "Bill Evans"),
    m(Audio, "audio.comment", Str, "Comment tag.", "Remastered"),
    m(Audio, "audio.label", Str, "Record label.", "Blue Note"),
    m(Audio, "audio.catalog", Str, "Catalogue number of the release.", "BLP 1577"),
    m(Audio, "audio.isrc", Str, "ISRC of the recording.", "USSM15900113"),
    m(Audio, "audio.key", Str, "Musical key.", "Dm"),
    m(Audio, "audio.mood", Str, "Mood tag.", "Calm"),
    m(Audio, "audio.language", Str, "Language of the lyrics.", "eng"),
    m(Audio, "audio.conductor", Str, "Conductor.", "Herbert von Karajan"),
    m(Audio, "audio.work", Str, "The work a movement belongs to.", "Symphony No. 5"),
    m(Audio, "audio.subtitle", Str, "Track subtitle or version.", "Live"),
    m(Audio, "audio.releasetype", Str, "Release type: album, single, ep, compilation.", "album"),
    m(Audio, "audio.mb.recording", Str, "MusicBrainz recording id.", "b9ad642e-b012-41c7-b72a-42cf4911f9ff"),
    m(Audio, "audio.mb.release", Str, "MusicBrainz release id.", "d6e0c8f8-0f1c-4d7c-9a7e-3b0d4c1d4c5a"),
    m(Audio, "audio.bpm", Int, "Tempo in beats per minute.", "128"),
    m(Audio, "audio.originalyear", Int, "Year of the original release.", "1959"),
    m(Audio, "audio.compilation", Int, "1 when the file is marked as part of a compilation; missing otherwise.", "1"),
    m(Audio, "audio.bitdepth", Int, "Bits per sample (lossless formats).", "24"),
    m(Audio, "audio.duration", Int, "Length in seconds.", "337"),
    m(Audio, "audio.bitrate", Int, "Audio bitrate in kbit/s.", "320"),
    m(Audio, "audio.samplerate", Int, "Sample rate in Hz.", "44100"),
    m(Audio, "audio.channels", Int, "Number of channels.", "2"),
    m(Audio, "audio.codec", Str, "File format, e.g. FLAC, MP3, AAC.", "FLAC"),
    m(Image, "exif.date", DateTime, "When the photo was taken (DateTimeOriginal, else CreateDate).", "2024-07-14"),
    m(Image, "exif.make", Str, "Camera maker.", "Canon"),
    m(Image, "exif.model", Str, "Camera model.", "EOS R6"),
    m(Image, "exif.lens", Str, "Lens model.", "RF24-105mm F4 L IS USM"),
    m(Image, "exif.iso", Int, "ISO speed.", "400"),
    m(Image, "exif.fnumber", Float, "Aperture (f-number).", "4"),
    m(Image, "exif.exposure", Str, "Exposure time.", "1/250"),
    m(Image, "exif.focal", Float, "Focal length in mm.", "50"),
    m(Image, "exif.width", Int, "Image width in pixels.", "6000"),
    m(Image, "exif.height", Int, "Image height in pixels.", "4000"),
    m(Image, "exif.orientation", Int, "EXIF orientation (1 to 8).", "1"),
    m(Image, "exif.gps.lat", Float, "GPS latitude in degrees (south is negative).", "48.1372"),
    m(Image, "exif.gps.lon", Float, "GPS longitude in degrees (west is negative).", "11.5756"),
    m(Xmp, "xmp.title", Str, "Title written into the picture (XMP).", "Tram 28"),
    m(Xmp, "xmp.description", Str, "Caption or description (XMP).", "Morning in Alfama"),
    m(Xmp, "xmp.creator", Str, "Photographer or creator (XMP).", "Ana Sousa"),
    m(Xmp, "xmp.keywords", Str, "Keywords, joined with a comma (XMP).", "tram, street"),
    m(Xmp, "xmp.rating", Int, "Star rating, 0 to 5 (XMP).", "4"),
    m(Xmp, "place.city", Str, "City: as written in the picture, else the nearest city to its GPS position.", "Lisbon"),
    m(Xmp, "place.region", Str, "State or region of that place.", "Lisbon"),
    m(Xmp, "place.country", Str, "Country of that place.", "Portugal"),
    m(Video, "video.date", DateTime, "When the video was recorded.", "2024-07-14"),
    m(Video, "video.duration", Int, "Length in seconds.", "95"),
    m(Video, "video.width", Int, "Frame width in pixels.", "3840"),
    m(Video, "video.height", Int, "Frame height in pixels.", "2160"),
    m(Video, "video.codec", Str, "Video codec: H.264, HEVC, AV1, VP9, ProRes, …", "HEVC"),
    m(Video, "video.audio", Str, "Codec of the first audio track: AAC, AC-3, Opus, …", "AAC"),
    m(Video, "video.fps", Float, "Frames per second.", "23.976"),
    m(Video, "video.hdr", Str, "HDR10 or HLG; missing for standard dynamic range.", "HDR10"),
    m(
        Video,
        "video.resolution",
        Str,
        "Resolution class of the frame, wide, upright or cropped: 480p, 720p, 1080p, 1440p, 4K, 8K.",
        "1080p",
    ),
    m(Video, "video.make", Str, "Device maker, when the recorder stores it.", "Apple"),
    m(Video, "video.model", Str, "Device model, when the recorder stores it.", "iPhone 15"),
    m(Document, "doc.title", Str, "Title stored in a PDF, EPUB or office document.", "Annual Report 2024"),
    m(Document, "doc.author", Str, "Author stored in the document.", "Ana Sousa"),
    m(Document, "doc.pages", Int, "Number of pages (slides for presentations), where the document says.", "12"),
    m(Document, "doc.date", DateTime, "When the document was created, as stored in it.", "2024-07-14"),
    m(
        Media,
        "media.date",
        DateTime,
        "First of exif.date, video.date, audio.date. No file-time fallback.",
        "2024-07-14",
    ),
    m(
        Media,
        "best.date",
        DateTime,
        "The best date there is: media.date, else the file's modification time. Missing for songs tagged with a year alone.",
        "2024-07-14",
    ),
    m(Media, "best.artist", Str, "audio.albumartist, else audio.artist.", "Miles Davis"),
    m(Media, "media.width", Int, "First of exif.width, video.width.", "6000"),
    m(Media, "media.height", Int, "First of exif.height, video.height.", "4000"),
    m(Hash(HashAlg::Crc32), "hash.crc32", Str, "CRC-32 of the content, 8 hex digits.", "3610a686"),
    m(Hash(HashAlg::Md5), "hash.md5", Str, "MD5 of the content (hex).", "5d41402abc4b2a76b9719d911017c592"),
    m(Hash(HashAlg::Sha1), "hash.sha1", Str, "SHA-1 of the content (hex).", "aaf4c61ddcc5e8a2dabede0f3b482cd9aea9434d"),
    m(Hash(HashAlg::Sha256), "hash.sha256", Str, "SHA-256 of the content (hex).", "2cf24dba5fb0a30e…"),
    m(
        Hash(HashAlg::Blake3),
        "hash.blake3",
        Str,
        "BLAKE3 of the content (hex). Use [0..8] for a short form.",
        "ea8f163db38682925e…",
    ),
];

pub fn find(name: &str) -> Option<&'static TokenInfo> {
    TOKENS.iter().find(|t| t.name == name)
}

/// Per-item token source. Metadata is read lazily, at most once, and only
/// when a token needs it.
pub struct ItemTokens<'a> {
    item: &'a Item,
    fs: &'a dyn Fs,
    source: Option<&'a dyn MetaSource>,
    original: Option<NameParts>,
    meta: OnceLock<Option<FileTimes>>,
    records: [OnceLock<io::Result<Option<Arc<MetaRecord>>>>; SLOTS],
}

impl<'a> ItemTokens<'a> {
    pub fn new(item: &'a Item, fs: &'a dyn Fs) -> Self {
        Self {
            item,
            fs,
            source: None,
            original: NameParts::from_item(item).ok(),
            meta: OnceLock::new(),
            records: Default::default(),
        }
    }

    /// Adds a metadata source for the audio, image, video and hash tokens.
    pub fn with_meta(mut self, source: Option<&'a dyn MetaSource>) -> Self {
        self.source = source;
        self
    }

    fn record(&self, family: Family) -> Option<&MetaRecord> {
        let slot = family.slot()?;
        let source = self.source?;
        if self.item.kind != ItemKind::File {
            return None;
        }
        self.records[slot].get_or_init(|| source.read(&self.item.path, family)).as_ref().ok()?.as_deref()
    }

    /// The problem of a file whose content could not be read for a value
    /// asked for so far. Such a value resolves as missing, so whatever was
    /// made with it (a fallback, say) must not be used.
    pub fn read_problem(&self) -> Option<Problem> {
        self.records.iter().find_map(|r| r.get()?.as_ref().err()).map(Problem::io)
    }

    fn meta_value(&self, family: Family, name: &str, tz: &TimeZone) -> Value {
        self.record(family).and_then(|r| r.get(name)).map_or(Value::Missing, |v| v.to_value(tz))
    }

    pub fn item(&self) -> &'a Item {
        self.item
    }

    pub fn original(&self) -> Option<&NameParts> {
        self.original.as_ref()
    }

    fn meta(&self) -> Option<&FileTimes> {
        self.meta.get_or_init(|| self.fs.times(&self.item.path).ok()).as_ref()
    }

    fn component(&self, up: usize) -> Value {
        let mut p = self.item.path.parent();
        for _ in 0..up {
            p = p.and_then(std::path::Path::parent);
        }
        match p.and_then(|p| p.file_name()).and_then(|n| n.to_str()) {
            Some(s) => Value::Str(s.to_owned()),
            None => Value::Missing,
        }
    }

    /// Resolves a token. `current` is the name as edited by earlier steps.
    pub fn resolve(&self, name: &str, current: Option<&NameParts>, tz: &TimeZone) -> Value {
        if let Some(info) = find(name) {
            match info.family {
                Family::File => {}
                Media => {
                    let sources: &[(Family, &str)] = match name {
                        "media.date" | "best.date" => {
                            &[(Image, "exif.date"), (Video, "video.date"), (Audio, "audio.date")]
                        }
                        "media.width" => &[(Image, "exif.width"), (Video, "video.width")],
                        "media.height" => &[(Image, "exif.height"), (Video, "video.height")],
                        "best.artist" => &[(Audio, "audio.albumartist"), (Audio, "audio.artist")],
                        _ => &[],
                    };
                    let found = sources.iter().map(|(f, n)| self.meta_value(*f, n, tz)).find(|v| !v.is_missing());
                    return match found {
                        Some(v) => v,
                        // A song tagged with a year alone is known not to be
                        // from the day its file was written.
                        None if name == "best.date" && self.meta_value(Audio, "audio.year", tz).is_missing() => {
                            self.resolve("modified", current, tz)
                        }
                        None => Value::Missing,
                    };
                }
                f => return self.meta_value(f, name, tz),
            }
        }
        let cur = current.or(self.original.as_ref());
        let s = |v: &str| Value::Str(v.to_owned());
        match name {
            "name" => cur.map_or(Value::Missing, |p| Value::Str(p.file_name())),
            "stem" => cur.map_or(Value::Missing, |p| s(&p.stem)),
            "ext" => cur.map_or(Value::Missing, |p| s(p.ext.as_deref().unwrap_or(""))),
            "dir" => cur.map_or(Value::Missing, |p| Value::Str(p.dir.join("/"))),
            "orig.name" => self.original.as_ref().map_or(Value::Missing, |p| Value::Str(p.file_name())),
            "orig.stem" => self.original.as_ref().map_or(Value::Missing, |p| s(&p.stem)),
            "orig.ext" => self.original.as_ref().map_or(Value::Missing, |p| s(p.ext.as_deref().unwrap_or(""))),
            "orig.episode" => self
                .original
                .as_ref()
                .and_then(|p| crate::steps::episode::find(&p.stem))
                .map_or(Value::Missing, |e| e.episode),
            "parent" => self.component(0),
            "parent2" => self.component(1),
            "path" => self.original.as_ref().map_or(Value::Missing, |p| {
                let mut parts = p.dir.clone();
                parts.push(p.file_name());
                Value::Str(parts.join("/"))
            }),
            "depth" => self.original.as_ref().map_or(Value::Missing, |p| Value::Int(p.dir.len() as i64)),
            "kind" => s(if self.item.kind == ItemKind::Dir { "folder" } else { "file" }),
            "size" if self.item.kind == ItemKind::File => {
                self.meta().map_or(Value::Missing, |m| Value::Int(i64::try_from(m.len).unwrap_or(i64::MAX)))
            }
            "created" => self.meta().and_then(|m| m.created).map_or(Value::Missing, |t| Value::from_system_time(t, tz)),
            "modified" => {
                self.meta().and_then(|m| m.modified).map_or(Value::Missing, |t| Value::from_system_time(t, tz))
            }
            _ => Value::Missing,
        }
    }
}
