//! Title, author, page count and creation date of documents: PDF, EPUB,
//! Office (docx, xlsx, pptx) and OpenDocument files. The last three are ZIP
//! archives holding small XML files; only those entries are unpacked, with
//! fixed size limits.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use edict_engine::metadata::MetaValue;
use edict_engine::value::Value;
use jiff::fmt::temporal::{Pieces, PiecesOffset};
use jiff::tz::TimeZone;

use crate::source::Source;
use crate::{pdf, xmp};

/// Most bytes read from an archive's directory or one of its entries.
const CAP: u64 = 2 * 1024 * 1024;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Doc {
    pub title: Option<String>,
    pub author: Option<String>,
    pub pages: Option<i64>,
    pub date: Option<MetaValue>,
}

/// An ISO date: `Z` is a moment in UTC, a numeric offset is the author's
/// local time, none is a local date. Without a time it is the start of that
/// day; what follows a readable date or time is ignored.
pub(crate) fn date(s: &str) -> Option<MetaValue> {
    let s = s.trim();
    let p = [s.len(), 19, 10].into_iter().find_map(|n| Pieces::parse(s.get(..n)?).ok())?;
    let local = p.date().to_datetime(p.time().unwrap_or_default());
    match p.offset() {
        None => Some(MetaValue::Naive(local)),
        Some(PiecesOffset::Zulu) => Some(MetaValue::Instant(local.to_zoned_datetime(TimeZone::UTC).ok()?.timestamp())),
        Some(offset) => {
            let zone = TimeZone::fixed(offset.to_numeric_offset());
            Some(MetaValue::Value(Value::DateTime(local.to_zoned_datetime(zone).ok()?)))
        }
    }
}

pub(crate) fn clean(s: Option<String>) -> Option<String> {
    s.map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|s| !s.is_empty())
}

// ---- ZIP-based formats -------------------------------------------------

fn le16(b: &[u8], at: usize) -> Option<usize> {
    Some(usize::from(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?)))
}

fn le32(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?)))
}

/// Unpacks one entry of a ZIP archive, as text. `None` when it is missing,
/// encrypted, too large or stored in a way this reader doesn't know.
fn zip_entry(f: &mut Source, name: &str) -> Option<String> {
    let len = f.len()?;
    // The directory's end record sits in the last 64 KiB.
    let tail_len = len.min(66_000);
    f.seek(SeekFrom::Start(len - tail_len)).ok()?;
    let mut tail = vec![0u8; tail_len as usize];
    f.read_exact(&mut tail).ok()?;
    let eocd = tail.windows(4).rposition(|w| w == b"PK\x05\x06")?;
    let (dir_size, dir_at) = (le32(&tail, eocd + 12)?, le32(&tail, eocd + 16)?);
    if dir_size > CAP || dir_at.checked_add(dir_size)? > len {
        return None;
    }
    f.seek(SeekFrom::Start(dir_at)).ok()?;
    let mut dir = vec![0u8; dir_size as usize];
    f.read_exact(&mut dir).ok()?;
    let mut at = 0;
    while dir.get(at..at + 4) == Some(b"PK\x01\x02") {
        let (flags, method) = (le16(&dir, at + 8)?, le16(&dir, at + 10)?);
        let (packed, unpacked) = (le32(&dir, at + 20)?, le32(&dir, at + 24)?);
        let (n, extra, comment) = (le16(&dir, at + 28)?, le16(&dir, at + 30)?, le16(&dir, at + 32)?);
        let local = le32(&dir, at + 42)?;
        if dir.get(at + 46..at + 46 + n)? == name.as_bytes() {
            if flags & 1 != 0 || packed > CAP || unpacked > CAP {
                return None;
            }
            // The local header repeats the name and has its own extra field.
            f.seek(SeekFrom::Start(local)).ok()?;
            let mut head = [0u8; 30];
            f.read_exact(&mut head).ok()?;
            let skip = le16(&head, 26)? + le16(&head, 28)?;
            f.seek(SeekFrom::Current(skip as i64)).ok()?;
            let mut data = vec![0u8; packed as usize];
            f.read_exact(&mut data).ok()?;
            let bytes = match method {
                0 => data,
                8 => {
                    let mut out = Vec::new();
                    flate2::read::DeflateDecoder::new(&data[..]).take(CAP).read_to_end(&mut out).ok()?;
                    out
                }
                _ => return None,
            };
            return String::from_utf8(bytes).ok();
        }
        at += 46 + n + extra + comment;
    }
    None
}

fn number(xml: &str, name: &str) -> Option<i64> {
    xmp::property(xml, name).and_then(|n| n.trim().parse().ok()).filter(|n| *n > 0)
}

/// Word, Excel, PowerPoint: `docProps/core.xml` and `docProps/app.xml`.
pub fn parse_office(core: &str, app: &str) -> Doc {
    Doc {
        title: clean(xmp::property(core, "dc:title")),
        author: clean(xmp::property(core, "dc:creator")),
        pages: number(app, "Pages").or_else(|| number(app, "Slides")),
        date: xmp::property(core, "dcterms:created").and_then(|d| date(&d)),
    }
}

/// OpenDocument: `meta.xml`.
pub fn parse_odf(meta: &str) -> Doc {
    Doc {
        title: clean(xmp::property(meta, "dc:title")),
        author: clean(xmp::property(meta, "meta:initial-creator").or_else(|| xmp::property(meta, "dc:creator"))),
        pages: number(meta, "meta:page-count"),
        date: xmp::property(meta, "meta:creation-date").and_then(|d| date(&d)),
    }
}

/// EPUB: the package document named by `META-INF/container.xml`.
pub fn parse_epub(opf: &str) -> Doc {
    Doc {
        title: clean(xmp::property(opf, "dc:title")),
        author: clean(xmp::property(opf, "dc:creator")),
        pages: None,
        // The publication day as the publisher wrote it, in any time zone.
        date: xmp::property(opf, "dc:date").and_then(|d| date(d.get(..10)?)),
    }
}

/// Reads a document by its extension.
pub fn read(f: &mut Source, path: &Path) -> Option<Doc> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "pdf" => pdf::read(f),
        "docx" | "xlsx" | "pptx" => {
            let core = zip_entry(f, "docProps/core.xml").unwrap_or_default();
            let app = zip_entry(f, "docProps/app.xml").unwrap_or_default();
            Some(parse_office(&core, &app))
        }
        "odt" | "ods" | "odp" => Some(parse_odf(&zip_entry(f, "meta.xml")?)),
        "epub" => {
            let container = zip_entry(f, "META-INF/container.xml")?;
            let opf = xmp::property(&container, "full-path")?;
            Some(parse_epub(&zip_entry(f, &opf)?))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The document's date in a batch whose time zone is UTC-5.
    fn shown(d: &Doc) -> String {
        let Some(Value::DateTime(z)) = d.date.as_ref().map(|d| d.to_value(&TimeZone::fixed(jiff::tz::offset(-5))))
        else {
            panic!("no date: {d:?}")
        };
        z.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string()
    }

    #[test]
    fn dates_keep_their_offset_and_utc_becomes_local() {
        let created = |s: &str| shown(&parse_office(&format!("<dcterms:created>{s}</dcterms:created>"), ""));
        assert_eq!(created("2024-07-14T02:30:00Z"), "2024-07-13T21:30:00-05:00");
        assert_eq!(created("2024-07-14T02:30:00+00:00"), "2024-07-14T02:30:00+00:00");
        assert_eq!(created("2024-07-14T02:30:00.123"), "2024-07-14T02:30:00-05:00");
        assert_eq!(created("2024-07-14T02:30:00+99:99"), "2024-07-14T02:30:00-05:00");
        assert_eq!(created("2024-07-14"), "2024-07-14T00:00:00-05:00");
        assert_eq!(parse_office("<dcterms:created>1888</dcterms:created>", "").date, None);
    }
}
