//! Title, author, page count and creation date of documents: PDF (its XMP
//! packet, else the Info dictionary), EPUB, Office (docx, xlsx, pptx) and
//! OpenDocument files. The last three are ZIP archives holding small XML
//! files; only those entries are unpacked, with fixed size limits.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::xmp;

/// Most bytes read from either end of a PDF, and from one unpacked entry.
const CAP: u64 = 2 * 1024 * 1024;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Doc {
    pub title: Option<String>,
    pub author: Option<String>,
    pub pages: Option<i64>,
    /// ISO date and time, as far as given: `2024-07-14T10:22:33`.
    pub date: Option<String>,
}

fn clean(s: Option<String>) -> Option<String> {
    s.map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|s| !s.is_empty())
}

// ---- PDF ---------------------------------------------------------------

/// A PDF string that starts at `b`: `(literal)` or `<hex>`; UTF-16 with a
/// byte order mark is decoded, anything else is read as Latin-1.
fn pdf_string(b: &[u8]) -> Option<String> {
    let mut raw = Vec::new();
    match *b.first()? {
        b'(' => {
            let mut depth = 1;
            let mut i = 1;
            while let Some(&c) = b.get(i) {
                i += 1;
                match c {
                    b'\\' => {
                        let e = *b.get(i)?;
                        i += 1;
                        match e {
                            b'n' => raw.push(b'\n'),
                            b'r' => raw.push(b'\r'),
                            b't' => raw.push(b'\t'),
                            b'0'..=b'7' => {
                                let mut v = u32::from(e - b'0');
                                for _ in 0..2 {
                                    match b.get(i) {
                                        Some(d @ b'0'..=b'7') => {
                                            v = v * 8 + u32::from(d - b'0');
                                            i += 1;
                                        }
                                        _ => break,
                                    }
                                }
                                raw.push(v as u8);
                            }
                            other => raw.push(other),
                        }
                    }
                    b'(' => {
                        depth += 1;
                        raw.push(c);
                    }
                    b')' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                        raw.push(c);
                    }
                    _ => raw.push(c),
                }
                if raw.len() > 4096 {
                    return None;
                }
            }
            // Ran out of bytes before the closing bracket: not a string.
            if depth != 0 {
                return None;
            }
        }
        b'<' if b.get(1) != Some(&b'<') => {
            let end = b.iter().position(|c| *c == b'>')?;
            let hex: Vec<u8> = b[1..end].iter().copied().filter(u8::is_ascii_hexdigit).take(8192).collect();
            for pair in hex.chunks(2) {
                let s = std::str::from_utf8(pair).ok()?;
                raw.push(u8::from_str_radix(&format!("{s:0<2}"), 16).ok()?);
            }
        }
        _ => return None,
    }
    Some(if raw.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = raw[2..].as_chunks::<2>().0.iter().map(|p| u16::from_be_bytes(*p)).collect();
        String::from_utf16_lossy(&units)
    } else {
        raw.iter().map(|b| *b as char).collect()
    })
}

/// The value of `/Key` in an Info dictionary somewhere in `b`.
fn info(b: &[u8], key: &[u8]) -> Option<String> {
    let mut from = 0;
    while let Some(at) = xmp::find(&b[from..], key) {
        let after = &b[from + at + key.len()..];
        let skip = after.iter().take_while(|c| c.is_ascii_whitespace()).count();
        // "/Title" must not match "/TitleFont".
        if after.first().is_some_and(|c| c.is_ascii_whitespace() || *c == b'(' || *c == b'<')
            && let Some(s) = pdf_string(&after[skip..])
        {
            return Some(s);
        }
        from += at + key.len();
    }
    None
}

/// `D:20240714102233+02'00'` as `2024-07-14T10:22:33`.
fn pdf_date(s: &str) -> Option<String> {
    let d: String = s.trim_start_matches("D:").chars().take_while(char::is_ascii_digit).collect();
    if d.len() < 8 {
        return None;
    }
    let part = |a: usize, b: usize, default: &str| d.get(a..b).unwrap_or(default).to_owned();
    Some(format!(
        "{}-{}-{}T{}:{}:{}",
        &d[..4],
        &d[4..6],
        &d[6..8],
        part(8, 10, "00"),
        part(10, 12, "00"),
        part(12, 14, "00")
    ))
}

/// The largest `/Count` of a page-tree node: the document's page count.
fn pdf_pages(b: &[u8]) -> Option<i64> {
    let mut best = None;
    let mut from = 0;
    while let Some(at) = xmp::find(&b[from..], b"/Pages") {
        let start = from + at;
        from = start + 6;
        // Only "/Type /Pages" dictionaries, not references like "/Pages 2 0 R".
        if !b[..start].trim_ascii_end().ends_with(b"/Type") {
            continue;
        }
        let lo = start.saturating_sub(300);
        let window = &b[lo..(start + 300).min(b.len())];
        if let Some(c) = xmp::find(window, b"/Count") {
            let digits: String = window[c + 6..]
                .iter()
                .skip_while(|x| x.is_ascii_whitespace())
                .take_while(|x| x.is_ascii_digit())
                .map(|x| *x as char)
                .collect();
            if let Ok(n) = digits.parse::<i64>() {
                best = best.max(Some(n));
            }
        }
    }
    best.filter(|n| *n > 0)
}

/// Newer PDFs pack their dictionaries (the Info dictionary and the page
/// tree among them) into compressed "object streams". This unpacks the ones
/// in `b`, up to a fixed total, so they can be searched like plain text.
fn object_streams(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = xmp::find(&b[from..], b"stream") {
        let start = from + at;
        from = start + 6;
        // Not "endstream", and the dictionary before it must say ObjStm.
        if b[..start].ends_with(b"end") {
            continue;
        }
        let dict = &b[start.saturating_sub(400)..start];
        let dict = &dict[xmp::find(dict, b"<<").unwrap_or(0)..];
        if xmp::find(dict, b"/ObjStm").is_none() || xmp::find(dict, b"/FlateDecode").is_none() {
            continue;
        }
        let data = match b.get(from..) {
            Some(d) if d.starts_with(b"\r\n") => &d[2..],
            Some(d) if d.starts_with(b"\n") => &d[1..],
            _ => continue,
        };
        let data = &data[..xmp::find(data, b"endstream").unwrap_or(data.len())];
        let room = (CAP as usize).saturating_sub(out.len()) as u64;
        if room == 0 {
            break;
        }
        // A stream that doesn't unpack is skipped; what came out so far stays.
        let _ = flate2::read::ZlibDecoder::new(data).take(room).read_to_end(&mut out);
        out.push(b'\n');
    }
    out
}

/// Reads a PDF from its first and last bytes.
pub fn parse_pdf(head: &[u8], tail: &[u8]) -> Doc {
    let x = xmp::packet(head).or_else(|| xmp::packet(tail));
    let from_xmp = |name: &str| x.and_then(|x| xmp::property(x, name));
    let mut packed = object_streams(head);
    packed.extend(object_streams(tail));
    let from_info = |key: &[u8]| info(tail, key).or_else(|| info(head, key)).or_else(|| info(&packed, key));
    Doc {
        title: clean(from_xmp("dc:title").or_else(|| from_info(b"/Title"))),
        author: clean(from_xmp("dc:creator").or_else(|| from_info(b"/Author"))),
        pages: pdf_pages(head).max(pdf_pages(tail)).max(pdf_pages(&packed)),
        date: from_xmp("xmp:CreateDate")
            .map(|d| d.chars().take(19).collect())
            .or_else(|| from_info(b"/CreationDate").and_then(|d| pdf_date(&d))),
    }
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
fn zip_entry(f: &mut File, name: &str) -> Option<String> {
    let len = f.metadata().ok()?.len();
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

fn iso(d: Option<String>) -> Option<String> {
    d.map(|d| d.chars().take(19).collect::<String>()).filter(|d| d.len() >= 10)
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
        date: iso(xmp::property(core, "dcterms:created")),
    }
}

/// OpenDocument: `meta.xml`.
pub fn parse_odf(meta: &str) -> Doc {
    Doc {
        title: clean(xmp::property(meta, "dc:title")),
        author: clean(xmp::property(meta, "meta:initial-creator").or_else(|| xmp::property(meta, "dc:creator"))),
        pages: number(meta, "meta:page-count"),
        date: iso(xmp::property(meta, "meta:creation-date")),
    }
}

/// EPUB: the package document named by `META-INF/container.xml`.
pub fn parse_epub(opf: &str) -> Doc {
    Doc {
        title: clean(xmp::property(opf, "dc:title")),
        author: clean(xmp::property(opf, "dc:creator")),
        pages: None,
        date: iso(xmp::property(opf, "dc:date")),
    }
}

/// Reads a document by its extension.
pub fn read(path: &Path) -> Option<Doc> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let mut f = File::open(path).ok()?;
    match ext.as_str() {
        "pdf" => {
            let len = f.metadata().ok()?.len();
            let mut head = Vec::new();
            (&mut f).take(CAP).read_to_end(&mut head).ok()?;
            let mut tail = Vec::new();
            if len > CAP {
                f.seek(SeekFrom::Start(len - CAP.min(len))).ok()?;
                (&mut f).take(CAP).read_to_end(&mut tail).ok()?;
            }
            head.starts_with(b"%PDF").then(|| parse_pdf(&head, &tail))
        }
        "docx" | "xlsx" | "pptx" => {
            let core = zip_entry(&mut f, "docProps/core.xml").unwrap_or_default();
            let app = zip_entry(&mut f, "docProps/app.xml").unwrap_or_default();
            Some(parse_office(&core, &app))
        }
        "odt" | "ods" | "odp" => Some(parse_odf(&zip_entry(&mut f, "meta.xml")?)),
        "epub" => {
            let container = zip_entry(&mut f, "META-INF/container.xml")?;
            let opf = xmp::property(&container, "full-path")?;
            Some(parse_epub(&zip_entry(&mut f, &opf)?))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    #[test]
    fn pdf_info_dictionary_and_page_count() {
        let pdf = b"%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
            2 0 obj << /Type /Pages /Kids [3 0 R] /Count 12 >> endobj\n\
            5 0 obj << /Title (Annual \\(final\\) Report) /Author <FEFF0041006E0061> /TitleFont (x)\n\
            /CreationDate (D:20240714102233+02'00') >> endobj\ntrailer << /Info 5 0 R >>";
        let d = parse_pdf(pdf, &[]);
        assert_eq!(d.title.as_deref(), Some("Annual (final) Report"));
        assert_eq!(d.author.as_deref(), Some("Ana"));
        assert_eq!(d.pages, Some(12));
        assert_eq!(d.date.as_deref(), Some("2024-07-14T10:22:33"));
    }

    #[test]
    fn pdf_xmp_wins_and_garbage_is_harmless() {
        let pdf =
            b"%PDF-1.7 /Title (Old) <x:xmpmeta><dc:title><rdf:Alt><rdf:li>New title</rdf:li></rdf:Alt></dc:title>\
            <xmp:CreateDate>2023-01-02T03:04:05+01:00</xmp:CreateDate></x:xmpmeta>";
        let d = parse_pdf(pdf, &[]);
        assert_eq!(d.title.as_deref(), Some("New title"));
        assert_eq!(d.date.as_deref(), Some("2023-01-02T03:04:05"));
        assert_eq!(parse_pdf(b"%PDF /Title (unclosed", &[]), Doc::default());
        assert_eq!(parse_pdf(b"/Title <<", b"/Count /Pages /Type"), Doc::default());
    }

    #[test]
    fn pdf_values_inside_compressed_object_streams() {
        let inner = b"5 0 7 60 << /Title (Packed title) /Author (Rui) >> << /Type /Pages /Count 42 /Kids [] >>";
        let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        enc.write_all(inner).unwrap();
        let data = enc.finish().unwrap();
        let mut pdf = b"%PDF-1.5\n9 0 obj << /Type /ObjStm /N 2 /First 10 /Filter /FlateDecode /Length ".to_vec();
        pdf.extend(data.len().to_string().bytes());
        pdf.extend(b" >>\nstream\n");
        pdf.extend(&data);
        pdf.extend(b"\nendstream endobj\n10 0 obj << /Filter /FlateDecode >> stream\nnot an object stream\nendstream");
        let d = parse_pdf(&pdf, &[]);
        assert_eq!((d.title.as_deref(), d.author.as_deref(), d.pages), (Some("Packed title"), Some("Rui"), Some(42)));
        // A stream that claims to be packed but isn't: nothing, no panic.
        let d = parse_pdf(b"%PDF << /Type /ObjStm /Filter /FlateDecode >> stream\ngarbage endstream", &[]);
        assert_eq!(d, Doc::default());
    }

    /// A ZIP archive with deflated entries, written by hand.
    fn zip(entries: &[(&str, &str)]) -> Vec<u8> {
        let (mut out, mut dir) = (Vec::new(), Vec::new());
        for (name, text) in entries {
            let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            enc.write_all(text.as_bytes()).unwrap();
            let data = enc.finish().unwrap();
            let at = out.len() as u32;
            let mut common = vec![20, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0];
            common.extend((data.len() as u32).to_le_bytes());
            common.extend((text.len() as u32).to_le_bytes());
            common.extend((name.len() as u16).to_le_bytes());
            common.extend([0, 0]);
            out.extend(b"PK\x03\x04");
            out.extend(&common);
            out.extend(name.as_bytes());
            out.extend(&data);
            dir.extend(b"PK\x01\x02\x14\x00");
            dir.extend(&common);
            dir.extend([0; 10]);
            dir.extend(at.to_le_bytes());
            dir.extend(name.as_bytes());
        }
        let dir_at = out.len() as u32;
        out.extend(&dir);
        out.extend(b"PK\x05\x06\0\0\0\0");
        out.extend((entries.len() as u16).to_le_bytes());
        out.extend((entries.len() as u16).to_le_bytes());
        out.extend((dir.len() as u32).to_le_bytes());
        out.extend(dir_at.to_le_bytes());
        out.extend([0, 0]);
        out
    }

    #[test]
    fn office_opendocument_and_epub_files() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, bytes: Vec<u8>| {
            let p = dir.path().join(name);
            std::fs::write(&p, bytes).unwrap();
            p
        };
        let core = "<cp:coreProperties><dc:title>Budget &amp; Plan</dc:title><dc:creator>Ana Sousa</dc:creator>\
            <dcterms:created xsi:type=\"dcterms:W3CDTF\">2024-07-14T10:22:33Z</dcterms:created></cp:coreProperties>";
        let docx = file(
            "a.docx",
            zip(&[("docProps/core.xml", core), ("docProps/app.xml", "<Properties><Pages>7</Pages></Properties>")]),
        );
        let d = read(&docx).unwrap();
        assert_eq!(
            (d.title.as_deref(), d.author.as_deref(), d.pages),
            (Some("Budget & Plan"), Some("Ana Sousa"), Some(7))
        );
        assert_eq!(d.date.as_deref(), Some("2024-07-14T10:22:33"));

        let meta = "<office:meta><dc:title>Notes</dc:title><meta:initial-creator>Rui</meta:initial-creator>\
            <meta:document-statistic meta:page-count=\"3\" meta:word-count=\"900\"/></office:meta>";
        let d = read(&file("b.odt", zip(&[("meta.xml", meta)]))).unwrap();
        assert_eq!((d.title.as_deref(), d.author.as_deref(), d.pages), (Some("Notes"), Some("Rui"), Some(3)));

        let container = "<container><rootfiles><rootfile full-path=\"OEBPS/content.opf\"/></rootfiles></container>";
        let opf = "<package><metadata><dc:title>Os Maias</dc:title><dc:creator opf:role=\"aut\">Eça de Queirós</dc:creator>\
            <dc:date>1888-01-01</dc:date></metadata></package>";
        let d =
            read(&file("c.epub", zip(&[("META-INF/container.xml", container), ("OEBPS/content.opf", opf)]))).unwrap();
        assert_eq!(
            (d.title.as_deref(), d.author.as_deref(), d.date.as_deref()),
            (Some("Os Maias"), Some("Eça de Queirós"), Some("1888-01-01"))
        );

        // Not an archive, or without the entry: nothing, no panic.
        assert_eq!(read(&file("d.epub", b"not a zip".to_vec())), None);
        assert_eq!(read(&file("e.odt", zip(&[("other.xml", "x")]))), None);
        assert_eq!(read(&file("f.pdf", b"not a pdf".to_vec())), None);
    }
}
