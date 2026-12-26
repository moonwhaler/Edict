//! Files that are large, or claim to be: what they say is found wherever it
//! sits, and a reader never goes through a whole file.

#![allow(clippy::unwrap_used)]

use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use edict_engine::metadata::{Family, MetaRecord};
use edict_engine::value::Value;
use edict_meta::read_family;

const MB: u64 = 1024 * 1024;

const XMP: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF><rdf:Description xmp:Rating="4">
 <dc:title><rdf:Alt><rdf:li xml:lang="x-default">Tram 28</rdf:li></rdf:Alt></dc:title>
 </rdf:Description></rdf:RDF></x:xmpmeta>"#;

/// EXIF data holding only the date the picture was taken.
fn exif() -> Vec<u8> {
    let entry = |tag: u16, kind: u16, count: u32, value: u32| {
        let mut ifd = 1u16.to_le_bytes().to_vec();
        ifd.extend([tag.to_le_bytes(), kind.to_le_bytes()].concat());
        ifd.extend([count, value, 0].map(u32::to_le_bytes).concat());
        ifd
    };
    let mut v = b"II*\0\x08\0\0\0".to_vec();
    v.extend(entry(0x8769, 4, 1, 26));
    v.extend(entry(0x9003, 2, 20, 44));
    v.extend(b"2024:07:14 10:22:33\0");
    v
}

/// A file made of byte strings and of gaps that take no room on the disk.
enum Part {
    Bytes(Vec<u8>),
    Gap(u64),
}
use Part::{Bytes, Gap};

fn build(path: &Path, parts: impl IntoIterator<Item = Part>) {
    let mut f = std::fs::File::create(path).unwrap();
    for part in parts {
        match part {
            Bytes(b) => f.write_all(&b).unwrap(),
            Gap(n) => {
                f.seek(SeekFrom::Current(n as i64)).unwrap();
            }
        }
    }
    let end = f.stream_position().unwrap();
    f.set_len(end).unwrap();
}

fn png_chunk(kind: &[u8; 4], body: &[u8]) -> [Part; 2] {
    let head = [&(body.len() as u32).to_be_bytes()[..], kind, body].concat();
    [Bytes(head), Bytes(vec![0; 4])]
}

fn png(size: (u32, u32), chunks: impl IntoIterator<Item = Part>) -> Vec<Part> {
    let head = [&size.0.to_be_bytes()[..], &size.1.to_be_bytes(), &[8, 2, 0, 0, 0]].concat();
    let mut v = vec![Bytes(b"\x89PNG\r\n\x1a\n".to_vec())];
    v.extend(png_chunk(b"IHDR", &head));
    v.extend(chunks);
    v.extend(png_chunk(b"IEND", &[]));
    v
}

/// Picture data that fills `len` bytes, in the 8 KB pieces most programs write.
fn pixels(len: u64) -> impl Iterator<Item = Part> {
    let head = [&8192u32.to_be_bytes()[..], b"IDAT"].concat();
    (0..len / 8204).flat_map(move |_| [Bytes(head.clone()), Gap(8196)])
}

fn webp(chunks: Vec<(&[u8; 4], Part)>) -> Vec<Part> {
    let mut body = Vec::new();
    let mut size = 4;
    for (kind, part) in chunks {
        let len = match &part {
            Bytes(b) => b.len() as u64,
            Gap(n) => *n,
        };
        body.push(Bytes([&kind[..], &(len as u32).to_le_bytes()].concat()));
        body.push(part);
        body.push(Bytes(vec![0; (len % 2) as usize]));
        size += 8 + len + len % 2;
    }
    let mut v = vec![Bytes([b"RIFF", &(size as u32).to_le_bytes()[..], b"WEBP"].concat())];
    v.extend(body);
    v
}

fn read(path: &Path, family: Family) -> Arc<MetaRecord> {
    read_family(path, family).unwrap().unwrap_or_else(|| panic!("{}: nothing for {family:?}", path.display()))
}

fn get(r: &MetaRecord, name: &str) -> Value {
    r.get(name).map_or(Value::Missing, |v| v.to_value(&jiff::tz::TimeZone::UTC))
}

#[test]
fn pictures_are_described_before_and_after_large_picture_data() {
    let dir = tempfile::tempdir().unwrap();
    let text = [b"XML:com.adobe.xmp\0\0\0\0\0", XMP.as_bytes()].concat();
    let path = dir.path().join("before.png");
    build(&path, png((800, 600), png_chunk(b"eXIf", &exif()).into_iter().chain(pixels(45 * MB))));
    assert_eq!(get(&read(&path, Family::Image), "exif.date").to_string(), "2024-07-14");

    let path = dir.path().join("after.png");
    let after = png_chunk(b"iTXt", &text).into_iter().chain(png_chunk(b"eXIf", &exif()));
    build(&path, png((800, 600), pixels(45 * MB).chain(after)));
    assert_eq!(get(&read(&path, Family::Image), "exif.date").to_string(), "2024-07-14");
    assert_eq!(get(&read(&path, Family::Xmp), "xmp.title"), Value::Str("Tram 28".into()));

    let path = dir.path().join("a.webp");
    let head = Bytes(vec![0x0C, 0, 0, 0, 0x1F, 3, 0, 0x57, 2, 0]);
    let parts =
        vec![(b"VP8X", head), (b"VP8 ", Gap(14 * MB + 1)), (b"EXIF", Bytes(exif())), (b"XMP ", Bytes(XMP.into()))];
    build(&path, webp(parts));
    let r = read(&path, Family::Xmp);
    assert_eq!((get(&r, "xmp.title"), get(&r, "xmp.rating")), (Value::Str("Tram 28".into()), Value::Int(4)));
    assert_eq!(get(&read(&path, Family::Image), "exif.date").to_string(), "2024-07-14");
}

#[test]
fn a_picture_without_exif_has_its_size() {
    let dir = tempfile::tempdir().unwrap();
    // A progressive picture after a segment that only looks like a size.
    let jpeg = b"\xff\xd8\xff\xe0\0\x09\xff\xc0\0\0\x01\0\x01\xff\xc2\0\x0b\x08\x02\x58\x03\x20\x01\0\0\0\xff\xd9";
    let lossy = b"\0\0\0\x9d\x01\x2a\x20\x43\x58\x42";
    // Width and height less one, 14 bits each.
    let lossless = [&[0x2F][..], &(799u32 | 599 << 14).to_le_bytes()].concat();
    let extended = vec![0, 0, 0, 0, 0x1F, 3, 0, 0x57, 2, 0];
    let files = [
        ("a.jpg", vec![Bytes(jpeg.to_vec())]),
        ("a.png", png((800, 600), pixels(9000))),
        ("lossy.webp", webp(vec![(b"VP8 ", Bytes(lossy.to_vec()))])),
        ("lossless.webp", webp(vec![(b"VP8L", Bytes(lossless))])),
        ("extended.webp", webp(vec![(b"VP8X", Bytes(extended))])),
    ];
    for (name, parts) in files {
        let path = dir.path().join(name);
        build(&path, parts);
        let r = read(&path, Family::Image);
        assert_eq!((get(&r, "exif.width"), get(&r, "exif.height")), (Value::Int(800), Value::Int(600)), "{name}");
    }
}

/// Zeros all the way, like a download that has only reserved its room.
#[test]
fn an_empty_song_of_a_terabyte_is_soon_given_up() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["a.mp3", "a.aac"] {
        let path = dir.path().join(name);
        build(&path, [Gap(1024 * 1024 * MB)]);
        let (done, finished) = std::sync::mpsc::channel();
        let started = Instant::now();
        std::thread::spawn(move || done.send(read_family(&path, Family::Audio).unwrap()));
        let read = finished.recv_timeout(Duration::from_secs(60)).unwrap_or_else(|_| panic!("{name}: still reading"));
        assert!(read.is_none(), "{name}");
        eprintln!("{name}: {:?}", started.elapsed());
    }
}

/// The length of a long ADTS stream comes from its first part.
#[test]
fn a_long_aac_file_keeps_its_length() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.aac");
    // 44.1 kHz, stereo, 371 bytes a frame: 128 kbit/s.
    const FRAME: usize = 371;
    let mut frame =
        vec![0xFF, 0xF1, 0x50, 0x80 | (FRAME >> 11) as u8, (FRAME >> 3) as u8, (FRAME << 5) as u8 | 0x1F, 0xFC];
    frame.resize(FRAME, 0);
    build(&path, [Bytes(frame.repeat(110_000))]);
    let r = read(&path, Family::Audio);
    let Value::Int(seconds) = get(&r, "audio.duration") else { panic!("{r:?}") };
    let real = 110_000 * 1024 / 44_100;
    assert!((seconds - real).abs() < real / 20, "{seconds} s, not {real} s");
}

/// A length field of eight bytes, as an element of any size may have.
fn element(id: &[u8], len: u64) -> Vec<u8> {
    [id, &(len | 1 << 56).to_be_bytes()].concat()
}

#[test]
fn a_matroska_file_is_read_past_what_does_not_matter() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.mkv");
    let small = |id: &[u8], body: &[u8]| [id, &[0x80 | body.len() as u8], body].concat();
    let track = [small(&[0x83], &[1]), small(&[0x86], b"V_AV1")].concat();
    let tracks = small(&[0x16, 0x54, 0xAE, 0x6B], &small(&[0xAE], &track));
    let cover = 20 * MB;
    build(
        &path,
        [
            Bytes(small(&[0x1A, 0x45, 0xDF, 0xA3], &small(&[0x42, 0x82], b"matroska"))),
            Bytes(element(&[0x18, 0x53, 0x80, 0x67], 12 + cover + tracks.len() as u64)),
            // Attachments: a cover picture.
            Bytes(element(&[0x19, 0x41, 0xA4, 0x69], cover)),
            Gap(cover),
            Bytes(tracks),
        ],
    );
    assert_eq!(get(&read(&path, Family::Video), "video.codec"), Value::Str("AV1".into()));
}
