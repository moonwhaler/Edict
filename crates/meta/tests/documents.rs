//! Documents generated here: PDF files with their cross-reference tables,
//! and the ZIP archives of EPUB, Office and OpenDocument files.

#![allow(clippy::unwrap_used)]

use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use edict_engine::metadata::{Family, MetaRecord};
use edict_engine::value::Value;
use edict_meta::read_family;
use proptest::prelude::*;

fn read(dir: &Path, name: &str, bytes: &[u8]) -> Option<Arc<MetaRecord>> {
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    read_family(&p, Family::Document).unwrap()
}

/// Title, author, pages and date (as in a time zone five hours behind UTC),
/// "-" for a missing one.
fn shown(r: Option<Arc<MetaRecord>>) -> [String; 4] {
    let tz = jiff::tz::TimeZone::fixed(jiff::tz::offset(-5));
    ["doc.title", "doc.author", "doc.pages", "doc.date"].map(|k| {
        match r.as_ref().and_then(|r| r.get(k)).map(|v| v.to_value(&tz)) {
            None => "-".into(),
            Some(Value::DateTime(z)) => z.strftime("%Y-%m-%d %H:%M %:z").to_string(),
            Some(v) => v.to_string(),
        }
    })
}

fn pdf_values(bytes: &[u8]) -> [String; 4] {
    shown(read(tempfile::tempdir().unwrap().path(), "a.pdf", bytes))
}

const NOTHING: [&str; 4] = ["-"; 4];

// ---- PDF ---------------------------------------------------------------

/// Appends objects, given by number, and a cross-reference table for them.
fn append(file: &mut Vec<u8>, objects: &[(usize, &str)], trailer: &str) {
    let mut table = String::from("xref\n");
    for (n, body) in objects {
        table += &format!("{n} 1\n{:010} 00000 n \n", file.len());
        file.extend(format!("{n} 0 obj\n{body}\nendobj\n").bytes());
    }
    let start = file.len();
    file.extend(format!("{table}trailer\n<< {trailer} >>\nstartxref\n{start}\n%%EOF\n").bytes());
}

/// A PDF with these objects, numbered from 1.
fn pdf(objects: &[&str], trailer: &str) -> Vec<u8> {
    let mut file = b"%PDF-1.4\n".to_vec();
    let numbered: Vec<(usize, &str)> = objects.iter().enumerate().map(|(i, o)| (i + 1, *o)).collect();
    append(&mut file, &numbered, trailer);
    file
}

const CATALOG: &str = "<< /Type /Catalog /Pages 2 0 R >>";
const PAGES: &str = "<< /Type /Pages /Kids [] /Count 12 >>";
const INFO: &str = "<< /Title (Report) /Author (Ana) /CreationDate (D:20240714102233+02'00') >>";
const TRAILER: &str = "/Root 1 0 R /Info 3 0 R";

#[test]
fn pdf_values_come_from_the_objects_the_trailer_names() {
    let report = ["Report", "Ana", "12", "2024-07-14 10:22 +02:00"];
    assert_eq!(pdf_values(&pdf(&[CATALOG, PAGES, INFO], TRAILER)), report);
    // Bookmarks have titles and counts too.
    let bookmark = "<< /Title (Introduction) /Parent 5 0 R >>";
    let outlines = "<< /Type /Outlines /First 4 0 R /Count 35 >>";
    let with_bookmarks = pdf(&[CATALOG, PAGES, INFO, bookmark, outlines], TRAILER);
    assert_eq!(pdf_values(&with_bookmarks), report);
    assert_eq!(pdf_values(&pdf(&[CATALOG, PAGES, "<< >>", bookmark], TRAILER)), ["-", "-", "12", "-"]);
    // A value in an object of its own, and a long list of pages before the count.
    let pages = format!("<< /Kids [{}] /Count 5000 /Type /Pages >>", "3 0 R ".repeat(5000));
    let values = pdf_values(&pdf(&[CATALOG, &pages, "<< /Title 4 0 R >>", "(Apart)"], TRAILER));
    assert_eq!(values, ["Apart", "-", "5000", "-"]);
}

#[test]
fn an_updated_pdf_gives_its_newest_values() {
    let mut file = pdf(&[CATALOG, PAGES, INFO], TRAILER);
    let before = file.windows(5).rposition(|w| w == b"xref\n").unwrap();
    let before = file[..before].windows(5).rposition(|w| w == b"xref\n").unwrap();
    append(&mut file, &[(3, "<< /Title (Second edition) >>")], &format!("{TRAILER} /Prev {before}"));
    assert_eq!(pdf_values(&file), ["Second edition", "-", "12", "-"]);
}

#[test]
fn the_xmp_packet_of_the_pdf_wins_over_its_info() {
    let stream = |title: &str| {
        let xmp = format!(
            "<x:xmpmeta><dc:title><rdf:Alt><rdf:li>{title}</rdf:li></rdf:Alt></dc:title>\
             <xmp:CreateDate>2023-01-02T03:04:05Z</xmp:CreateDate></x:xmpmeta>"
        );
        format!("<< /Length {} >>\nstream\n{xmp}\nendstream", xmp.len())
    };
    let (photo, own) = (stream("A photo"), stream("New title"));
    let catalog = "<< /Type /Catalog /Pages 2 0 R /Metadata 5 0 R >>";
    let file = pdf(&[catalog, PAGES, INFO, &photo, &own], TRAILER);
    assert_eq!(pdf_values(&file), ["New title", "Ana", "12", "2023-01-01 22:04 -05:00"]);
    // The packet of a picture in the document says nothing about it.
    assert_eq!(pdf_values(&pdf(&[CATALOG, PAGES, INFO, &photo], TRAILER))[0], "Report");
}

#[test]
fn the_placeholder_title_of_ghostscript_is_no_title() {
    let file = |packet_title: &str, info: &str| {
        let xmp =
            format!("<x:xmpmeta><dc:title><rdf:Alt><rdf:li>{packet_title}</rdf:li></rdf:Alt></dc:title></x:xmpmeta>");
        let packet = format!("<< /Length {} >>\nstream\n{xmp}\nendstream", xmp.len());
        let catalog = "<< /Type /Catalog /Pages 2 0 R /Metadata 4 0 R >>";
        pdf_values(&pdf(&[catalog, PAGES, info, &packet], TRAILER))[0].clone()
    };
    let producer = "/Producer (GPL Ghostscript 10.05.1)";
    assert_eq!(file("'Untitled'", &format!("<< {producer} >>")), "-");
    assert_eq!(file("Untitled", &format!("<< {producer} >>")), "-");
    assert_eq!(file("Untitled", &format!("<< {producer} /Title (Untitled) >>")), "-");
    assert_eq!(file("Untitled", &format!("<< {producer} /Title (Report) >>")), "Report");
    assert_eq!(file("Report", &format!("<< {producer} >>")), "Report");
    assert_eq!(file("Untitled", "<< /Producer (cairo) >>"), "Untitled");
}

fn zlib(data: &[u8]) -> Vec<u8> {
    let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(data).unwrap();
    enc.finish().unwrap()
}

/// A PDF 1.5 file: the catalogue, page tree and Info dictionary packed into
/// object stream 4, found through cross-reference stream 5.
fn packed_pdf() -> Vec<u8> {
    let (mut index, mut bodies) = (String::new(), String::new());
    for (i, body) in [CATALOG, PAGES, INFO].iter().enumerate() {
        index += &format!("{} {} ", i + 1, bodies.len());
        bodies += &format!("{body} ");
    }
    let stream = |file: &mut Vec<u8>, n: usize, dict: &str, data: &[u8]| {
        let start = file.len();
        let data = zlib(data);
        let len = data.len();
        file.extend(format!("{n} 0 obj\n<< {dict} /Filter /FlateDecode /Length {len} >>\nstream\r\n").bytes());
        file.extend(data);
        file.extend(b"\nendstream\nendobj\n");
        start
    };
    let mut file = b"%PDF-1.5\n".to_vec();
    let dict = format!("/Type /ObjStm /N 3 /First {}", index.len());
    let objects = stream(&mut file, 4, &dict, (index + &bodies).as_bytes());
    let mut rows: Vec<[u8; 4]> = (0..3).map(|i| [2, 0, 4, i]).collect();
    rows.push([1, (objects >> 8) as u8, objects as u8, 0]);
    // Each row as its difference to the one above (PNG filter 2).
    let mut above = [0u8; 4];
    let mut data = Vec::new();
    for row in rows {
        data.push(2);
        data.extend(row.iter().zip(above).map(|(a, b)| a.wrapping_sub(b)));
        above = row;
    }
    let dict =
        format!("/Type /XRef /W [1 2 1] /Index [1 4] /Size 6 {TRAILER} /DecodeParms << /Predictor 12 /Columns 4 >>");
    let start = stream(&mut file, 5, &dict, &data);
    file.extend(format!("startxref\n{start}\n%%EOF").bytes());
    file
}

#[test]
fn pdf_values_packed_into_streams() {
    assert_eq!(pdf_values(&packed_pdf()), ["Report", "Ana", "12", "2024-07-14 10:22 +02:00"]);
}

#[test]
fn an_encrypted_or_broken_pdf_gives_nothing() {
    assert_eq!(pdf_values(&pdf(&[CATALOG, PAGES, INFO], &format!("{TRAILER} /Encrypt 9 0 R"))), NOTHING);
    let whole = pdf(&[CATALOG, PAGES, INFO], TRAILER);
    assert_eq!(pdf_values(&whole[..whole.len() - 40]), NOTHING, "cut off");
    assert_eq!(pdf_values(&whole[1..]), NOTHING);
    // Every offset is wrong.
    let shifted = [b"%PDF-1.4\n%%%%%%%%%%%\n", &whole[9..]].concat();
    assert_eq!(pdf_values(&shifted), NOTHING);
}

#[test]
fn crafted_pdfs_take_bounded_time() {
    let size = 8 * 1024 * 1024;
    let filled = |pattern: &str| [b"%PDF-1.4\n", pattern.repeat(size / pattern.len()).as_bytes()].concat();
    let with_end = |mut file: Vec<u8>, start: usize| {
        file.extend(format!("\nstartxref\n{start}\n%%EOF").bytes());
        file
    };
    let chain = {
        let mut file = b"%PDF-1.4\n".to_vec();
        let mut last = 0;
        while file.len() < size {
            let start = file.len();
            file.extend(format!("xref\n0 0\ntrailer\n<< /Root 1 0 R /Prev {last} >>\n").bytes());
            last = start;
        }
        with_end(file, last)
    };
    let own_length = "1 0 obj << /Type /XRef /W [1 1 1] /Size 2 /Length 1 0 R >> stream\n";
    for (what, file) in [
        ("unclosed strings", filled("/Title<")),
        ("object streams", filled("<</ObjStm/FlateDecode>>stream\n")),
        ("table of open arrays", with_end(filled("["), 9)),
        ("chain of tables", chain),
        ("table runs", with_end(filled("xref\n0 0\n"), 9)),
        ("stream that is its own length", with_end([b"%PDF-1.4\n", own_length.as_bytes()].concat(), 9)),
        ("tables that unpack to a lot", {
            let data = zlib(&vec![0; 20 * 1024 * 1024]);
            let mut file = b"%PDF-1.5\n".to_vec();
            let mut last = 0;
            for _ in 0..300 {
                let start = file.len();
                let dict =
                    format!("/Type /XRef /W [1 1 1] /Size 9 /Prev {last} /Filter /FlateDecode /Length {}", data.len());
                file.extend(format!("1 0 obj << {dict} >> stream\n").bytes());
                file.extend(&data);
                last = start;
            }
            with_end(file, last)
        }),
    ] {
        let start = Instant::now();
        assert_eq!(pdf_values(&file), NOTHING, "{what}");
        assert!(start.elapsed() < Duration::from_secs(5), "{what}: {:?}", start.elapsed());
    }
}

// ---- ZIP-based formats -------------------------------------------------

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

const CONTAINER: &str = "<container><rootfiles><rootfile full-path='OEBPS/content.opf'/></rootfiles></container>";
const OPF: &str = "<package><metadata><dc:title>Os Maias</dc:title>\
    <dc:creator opf:role=\"aut\">E&#231;a de Queir&#xF3;s</dc:creator>\
    <dc:date>1888-01-01T00:00:00Z</dc:date></metadata></package>";

fn epub() -> Vec<u8> {
    zip(&[("META-INF/container.xml", CONTAINER), ("OEBPS/content.opf", OPF)])
}

#[test]
fn office_opendocument_and_epub_files() {
    let dir = tempfile::tempdir().unwrap();
    let values = |name: &str, entries: &[(&str, &str)]| shown(read(dir.path(), name, &zip(entries)));
    let core = "<cp:coreProperties><dc:title>Budget &amp; Plan</dc:title><dc:creator>Ana Sousa</dc:creator>\
        <dcterms:created xsi:type=\"dcterms:W3CDTF\">2024-07-14T10:22:33Z</dcterms:created></cp:coreProperties>";
    let app = "<Properties><Pages>7</Pages></Properties>";
    assert_eq!(
        values("a.docx", &[("docProps/core.xml", core), ("docProps/app.xml", app)]),
        ["Budget & Plan", "Ana Sousa", "7", "2024-07-14 05:22 -05:00"]
    );
    let meta = "<office:meta><dc:title>Notes</dc:title><meta:initial-creator>Rui</meta:initial-creator>\
        <meta:document-statistic meta:page-count=\"3\" meta:word-count=\"900\"/></office:meta>";
    assert_eq!(values("b.odt", &[("meta.xml", meta)]), ["Notes", "Rui", "3", "-"]);
    assert_eq!(
        shown(read(dir.path(), "c.epub", &epub())),
        ["Os Maias", "Eça de Queirós", "-", "1888-01-01 00:00 -05:00"]
    );
    // Not an archive, or without the entry.
    assert!(read(dir.path(), "d.epub", b"not a zip").is_none());
    assert!(read(dir.path(), "e.odt", &zip(&[("other.xml", "x")])).is_none());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Damaged documents never panic through, hang or crash.
    #[test]
    fn damaged_documents_are_harmless(
        base in proptest::sample::select(vec![pdf(&[CATALOG, PAGES, INFO], TRAILER), packed_pdf(), epub(), Vec::new()]),
        changes in proptest::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 0..12),
        cut in any::<prop::sample::Index>(),
        tail in proptest::collection::vec(any::<u8>(), 0..256),
        ext in proptest::sample::select(vec!["pdf", "epub", "docx", "odt"]),
    ) {
        let mut data = base;
        if !data.is_empty() {
            for (at, byte) in &changes {
                let at = at.index(data.len());
                data[at] = *byte;
            }
            // Most cases keep the whole file, whose end is what counts.
            if changes.len() % 4 == 3 {
                data.truncate(cut.index(data.len()));
                data.extend(&tail);
            }
        } else {
            data = tail;
        }
        let start = Instant::now();
        read(tempfile::tempdir().unwrap().path(), &format!("f.{ext}"), &data);
        prop_assert!(start.elapsed() < Duration::from_secs(5));
    }
}
