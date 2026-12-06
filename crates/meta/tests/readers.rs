//! Readers against fixtures generated here (no third-party media checked in).

#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use edict_engine::fs::RealFs;
use edict_engine::metadata::{Family, HashAlg, MetaSource, MetaValue};
use edict_engine::value::Value;
use edict_engine::{Item, ItemKind};
use edict_meta::{MetaCache, read_family};
use lofty::config::WriteOptions;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::tag::{Accessor, ItemKey, Tag, TagType};
use proptest::prelude::*;

fn le16(v: u16) -> [u8; 2] {
    v.to_le_bytes()
}
fn le32(v: u32) -> [u8; 4] {
    v.to_le_bytes()
}

/// A short silent PCM WAV file.
fn wav() -> Vec<u8> {
    let data = vec![0u8; 44100 * 4]; // one second, 16-bit stereo
    let mut v = Vec::new();
    v.extend(b"RIFF");
    v.extend(le32(36 + data.len() as u32));
    v.extend(b"WAVEfmt ");
    v.extend(le32(16));
    v.extend(le16(1));
    v.extend(le16(2));
    v.extend(le32(44100));
    v.extend(le32(44100 * 4));
    v.extend(le16(4));
    v.extend(le16(16));
    v.extend(b"data");
    v.extend(le32(data.len() as u32));
    v.extend(data);
    v
}

fn tag_file(path: &Path, tag_type: TagType) {
    let mut f = lofty::read_from_path(path).unwrap();
    let mut tag = Tag::new(tag_type);
    tag.set_title("Blue in Green".into());
    tag.set_artist("Miles Davis".into());
    tag.set_album("Kind of Blue".into());
    tag.set_track(3);
    tag.set_track_total(5);
    tag.set_disk(1);
    tag.insert_text(ItemKey::AlbumArtist, "Miles Davis Sextet".into());
    tag.set_date(lofty::tag::items::Timestamp { year: 1959, month: Some(8), day: Some(17), ..Default::default() });
    tag.set_genre("Jazz".into());
    tag.insert_text(ItemKey::Publisher, "Columbia".into());
    tag.insert_text(ItemKey::CatalogNumber, "CL 1355".into());
    // ID3 stores the tempo as a whole number, Vorbis comments as "BPM".
    tag.insert_text(ItemKey::IntegerBpm, "56".into());
    tag.insert_text(ItemKey::Bpm, "56".into());
    tag.insert_text(ItemKey::InitialKey, "Dm".into());
    tag.insert_text(ItemKey::OriginalReleaseDate, "1959-08-17".into());
    tag.insert_text(ItemKey::FlagCompilation, "1".into());
    tag.insert_text(ItemKey::MusicBrainzReleaseType, "album".into());
    f.insert_tag(tag);
    f.save_to_path(path, WriteOptions::default()).unwrap();
}

struct Tiff {
    entries0: Vec<(u16, u16, Vec<u8>, u32)>,
    exif: Vec<(u16, u16, Vec<u8>, u32)>,
}

/// Little-endian TIFF with IFD0 and an Exif sub-IFD. Entry: (tag, type, data, count).
fn tiff(t: &Tiff) -> Vec<u8> {
    fn ifd(out: &mut Vec<u8>, entries: &[(u16, u16, Vec<u8>, u32)], base: usize, next_ptr: Option<(u16, u32)>) {
        let n = entries.len() + usize::from(next_ptr.is_some());
        let start = out.len();
        let data_start = start + 2 + n * 12 + 4;
        let mut data: Vec<u8> = Vec::new();
        out.extend(le16(n as u16));
        let mut all: Vec<(u16, u16, Vec<u8>, u32)> = entries.to_vec();
        if let Some((tag, off)) = next_ptr {
            all.push((tag, 4, le32(off).to_vec(), 1));
        }
        all.sort_by_key(|e| e.0);
        for (tag, ty, bytes, count) in &all {
            out.extend(le16(*tag));
            out.extend(le16(*ty));
            out.extend(le32(*count));
            if bytes.len() <= 4 {
                let mut b = bytes.clone();
                b.resize(4, 0);
                out.extend(b);
            } else {
                out.extend(le32((data_start + data.len() - base) as u32));
                data.extend(bytes);
                if data.len() % 2 == 1 {
                    data.push(0);
                }
            }
        }
        out.extend(le32(0));
        out.extend(data);
    }
    let ascii = |s: &str| {
        let mut b = s.as_bytes().to_vec();
        b.push(0);
        b
    };
    let _ = ascii;
    let mut out = Vec::new();
    out.extend(b"II*\0");
    out.extend(le32(8));
    // IFD0 first with a placeholder pointer, then the Exif IFD.
    let mut probe = out.clone();
    ifd(&mut probe, &t.entries0, 0, Some((0x8769, 0)));
    let exif_off = probe.len() as u32;
    ifd(&mut out, &t.entries0, 0, Some((0x8769, exif_off)));
    assert_eq!(out.len() as u32, exif_off);
    ifd(&mut out, &t.exif, 0, None);
    out
}

fn ascii(s: &str) -> (Vec<u8>, u32) {
    let mut b = s.as_bytes().to_vec();
    b.push(0);
    let n = b.len() as u32;
    (b, n)
}

fn rational(n: u32, d: u32) -> Vec<u8> {
    let mut v = le32(n).to_vec();
    v.extend(le32(d));
    v
}

fn jpeg() -> Vec<u8> {
    let (make, mk) = ascii("Canon");
    let (model, md) = ascii("EOS R6");
    let (date, dl) = ascii("2024:07:14 10:22:33");
    let t = Tiff {
        entries0: vec![(0x010f, 2, make, mk), (0x0110, 2, model, md), (0x0112, 3, le16(1).to_vec(), 1)],
        exif: vec![
            (0x9003, 2, date, dl),
            (0x8827, 3, le16(400).to_vec(), 1),
            (0x829d, 5, rational(4, 1), 1),
            (0x829a, 5, rational(1, 250), 1),
            (0x920a, 5, rational(50, 1), 1),
            (0xa002, 4, le32(6000).to_vec(), 1),
            (0xa003, 4, le32(4000).to_vec(), 1),
        ],
    };
    let tiff = tiff(&t);
    let mut v = vec![0xFF, 0xD8, 0xFF, 0xE1];
    let len = (2 + 6 + tiff.len()) as u16;
    v.extend(len.to_be_bytes());
    v.extend(b"Exif\0\0");
    v.extend(tiff);
    v.extend([0xFF, 0xD9]);
    v
}

fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut v = ((8 + body.len()) as u32).to_be_bytes().to_vec();
    v.extend(kind);
    v.extend(body);
    v
}

/// MP4 with mvhd (date, duration) and one video track header (size).
fn mp4() -> Vec<u8> {
    // 2024-07-14T10:22:33Z in seconds since 1904-01-01.
    let created: u32 = (1_720_952_553u64 + 2_082_844_800) as u32;
    let mut mvhd = vec![0u8; 4]; // version 0, flags
    mvhd.extend(created.to_be_bytes());
    mvhd.extend(created.to_be_bytes());
    mvhd.extend(1000u32.to_be_bytes()); // timescale
    mvhd.extend(95_000u32.to_be_bytes()); // duration
    mvhd.extend(0x0001_0000u32.to_be_bytes()); // rate
    mvhd.extend(0x0100u16.to_be_bytes()); // volume
    mvhd.extend([0u8; 10]);
    for m in [0x0001_0000u32, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000] {
        mvhd.extend(m.to_be_bytes());
    }
    mvhd.extend([0u8; 24]);
    mvhd.extend(2u32.to_be_bytes()); // next track id
    let mut tkhd = vec![0, 0, 0, 3];
    tkhd.extend(created.to_be_bytes());
    tkhd.extend(created.to_be_bytes());
    tkhd.extend(1u32.to_be_bytes());
    tkhd.extend([0u8; 4]);
    tkhd.extend(95_000u32.to_be_bytes());
    tkhd.extend([0u8; 8]);
    tkhd.extend([0u8; 4]); // layer, alternate group
    tkhd.extend([0u8; 4]); // volume, reserved
    for m in [0x0001_0000u32, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000] {
        tkhd.extend(m.to_be_bytes());
    }
    tkhd.extend((3840u32 << 16).to_be_bytes());
    tkhd.extend((2160u32 << 16).to_be_bytes());
    let mut hdlr = vec![0u8; 8];
    hdlr.extend(b"vide");
    hdlr.extend([0u8; 12]);
    hdlr.extend(b"Video\0");
    let mdia = bx(b"mdia", &bx(b"hdlr", &hdlr));
    let mut trak_body = bx(b"tkhd", &tkhd);
    trak_body.extend(mdia);
    let mut moov_body = bx(b"mvhd", &mvhd);
    moov_body.extend(bx(b"trak", &trak_body));
    let mut v = bx(b"ftyp", b"isom\0\0\x02\0isomiso2mp41");
    v.extend(bx(b"moov", &moov_body));
    v.extend(bx(b"mdat", &[0u8; 16]));
    v
}

fn get(rec: &edict_engine::metadata::MetaRecord, k: &str) -> Value {
    rec.get(k).map_or(Value::Missing, |v| v.to_value(&jiff::tz::TimeZone::UTC))
}

fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    p
}

/// The smallest FLAC file: the marker and one STREAMINFO block (44.1 kHz,
/// stereo, 16 bit, one second), no audio frames.
fn flac() -> Vec<u8> {
    let mut v = b"fLaC".to_vec();
    v.extend([0x80, 0, 0, 34]); // last block, STREAMINFO, 34 bytes
    v.extend([0x10, 0x00, 0x10, 0x00]); // block size 4096
    v.extend([0; 6]); // frame sizes unknown
    let packed: u64 = (44_100u64 << 44) | (1 << 41) | (15 << 36) | 44_100;
    v.extend(packed.to_be_bytes());
    v.extend([0; 16]); // MD5 not set
    v
}

/// Ten silent MPEG-1 Layer III frames (128 kbit/s, 44.1 kHz).
fn mp3() -> Vec<u8> {
    let mut v = Vec::new();
    for _ in 0..10 {
        v.extend([0xFF, 0xFB, 0x90, 0x64]);
        v.extend([0u8; 413]);
    }
    v
}

#[test]
fn audio_tags_from_mp3_and_flac() {
    let dir = tempfile::tempdir().unwrap();
    for (name, bytes, tag, codec) in
        [("a.mp3", mp3(), TagType::Id3v2, "MP3"), ("b.flac", flac(), TagType::VorbisComments, "FLAC")]
    {
        let p = write(dir.path(), name, &bytes);
        tag_file(&p, tag);
        let r = read_family(&p, Family::Audio).unwrap_or_else(|| panic!("{name}: nothing read"));
        assert_eq!(get(&r, "audio.title"), Value::Str("Blue in Green".into()), "{name}");
        assert_eq!(get(&r, "audio.albumartist"), Value::Str("Miles Davis Sextet".into()), "{name}");
        assert_eq!(get(&r, "audio.track"), Value::Int(3), "{name}");
        assert_eq!(get(&r, "audio.year"), Value::Int(1959), "{name}");
        assert_eq!(get(&r, "audio.label"), Value::Str("Columbia".into()), "{name}");
        assert_eq!(get(&r, "audio.bpm"), Value::Int(56), "{name}");
        assert_eq!(get(&r, "audio.codec"), Value::Str(codec.into()), "{name}");
        assert_eq!(get(&r, "audio.samplerate"), Value::Int(44100), "{name}");
    }
}

#[test]
fn audio_tags_from_wav() {
    let dir = tempfile::tempdir().unwrap();
    let p = write(dir.path(), "a.wav", &wav());
    tag_file(&p, TagType::Id3v2);
    let r = read_family(&p, Family::Audio).unwrap();
    assert_eq!(get(&r, "audio.title"), Value::Str("Blue in Green".into()));
    assert_eq!(get(&r, "audio.artist"), Value::Str("Miles Davis".into()));
    assert_eq!(get(&r, "audio.albumartist"), Value::Str("Miles Davis Sextet".into()));
    assert_eq!(get(&r, "audio.track"), Value::Int(3));
    assert_eq!(get(&r, "audio.tracktotal"), Value::Int(5));
    assert_eq!(get(&r, "audio.disc"), Value::Int(1));
    assert_eq!(get(&r, "audio.year"), Value::Int(1959));
    assert_eq!(get(&r, "audio.genre"), Value::Str("Jazz".into()));
    assert_eq!(get(&r, "audio.date").to_string(), "1959-08-17");
    assert_eq!(get(&r, "audio.duration"), Value::Int(1));
    assert_eq!(get(&r, "audio.samplerate"), Value::Int(44100));
    assert_eq!(get(&r, "audio.channels"), Value::Int(2));
    assert_eq!(get(&r, "audio.codec"), Value::Str("WAV".into()));
    // The fuller set: label (stored as publisher), catalogue number, tempo, key.
    assert_eq!(get(&r, "audio.label"), Value::Str("Columbia".into()));
    assert_eq!(get(&r, "audio.catalog"), Value::Str("CL 1355".into()));
    assert_eq!(get(&r, "audio.bpm"), Value::Int(56));
    assert_eq!(get(&r, "audio.key"), Value::Str("Dm".into()));
    assert_eq!(get(&r, "audio.originalyear"), Value::Int(1959));
    assert_eq!(get(&r, "audio.compilation"), Value::Int(1));
    assert_eq!(get(&r, "audio.releasetype"), Value::Str("album".into()));
    assert_eq!(get(&r, "audio.bitdepth"), Value::Int(16));
    assert!(get(&r, "audio.mood").is_missing(), "tags the file lacks stay missing");
    // Not an image: the image reader doesn't even open it.
    assert!(read_family(&p, Family::Image).is_none());
}

#[test]
fn exif_from_jpeg() {
    let dir = tempfile::tempdir().unwrap();
    let p = write(dir.path(), "IMG_1.JPG", &jpeg());
    let r = read_family(&p, Family::Image).unwrap_or_else(|| panic!("no exif"));
    assert_eq!(get(&r, "exif.make"), Value::Str("Canon".into()));
    assert_eq!(get(&r, "exif.model"), Value::Str("EOS R6".into()));
    assert_eq!(get(&r, "exif.iso"), Value::Int(400));
    assert_eq!(get(&r, "exif.fnumber"), Value::Float(4.0));
    assert_eq!(get(&r, "exif.exposure"), Value::Str("1/250".into()));
    assert_eq!(get(&r, "exif.focal"), Value::Float(50.0));
    assert_eq!(get(&r, "exif.width"), Value::Int(6000));
    assert_eq!(get(&r, "exif.orientation"), Value::Int(1));
    // Naive EXIF date: interpreted in the batch time zone.
    assert!(matches!(r.get("exif.date"), Some(MetaValue::Naive(_))));
    let Value::DateTime(z) = get(&r, "exif.date") else { panic!("date") };
    assert_eq!(z.strftime("%Y-%m-%d %H:%M:%S").to_string(), "2024-07-14 10:22:33");
    // Unknown extension: sniffed by its first bytes.
    let q = write(dir.path(), "photo.bin", &jpeg());
    assert!(read_family(&q, Family::Image).is_some());
}

const XMP: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF>
 <rdf:Description rdf:about="" xmp:Rating="5" photoshop:City="Lisboa" photoshop:Country="Portugal">
  <dc:title><rdf:Alt><rdf:li xml:lang="x-default">Tram 28</rdf:li></rdf:Alt></dc:title>
  <dc:subject><rdf:Bag><rdf:li>tram</rdf:li><rdf:li>street</rdf:li></rdf:Bag></dc:subject>
 </rdf:Description></rdf:RDF></x:xmpmeta>"#;

#[test]
fn captions_keywords_and_place_from_xmp() {
    let dir = tempfile::tempdir().unwrap();
    // A JPEG with EXIF and an XMP packet: both are read into one record.
    let mut bytes = jpeg();
    let end = bytes.len() - 2;
    bytes.splice(end..end, XMP.bytes());
    let p = write(dir.path(), "a.jpg", &bytes);
    let r = read_family(&p, Family::Image).unwrap();
    assert_eq!(get(&r, "exif.model"), Value::Str("EOS R6".into()));
    assert_eq!(get(&r, "xmp.title"), Value::Str("Tram 28".into()));
    assert_eq!(get(&r, "xmp.keywords"), Value::Str("tram, street".into()));
    assert_eq!(get(&r, "xmp.rating"), Value::Int(5));
    assert_eq!(get(&r, "place.city"), Value::Str("Lisboa".into()));
    assert_eq!(get(&r, "place.country"), Value::Str("Portugal".into()));
    assert!(get(&r, "xmp.creator").is_missing());
    // A picture without EXIF still gives its XMP.
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend(XMP.bytes());
    let q = write(dir.path(), "b.png", &png);
    let r = read_family(&q, Family::Image).unwrap();
    assert_eq!(get(&r, "xmp.title"), Value::Str("Tram 28".into()));
    // Neither EXIF nor XMP: nothing.
    let plain = write(dir.path(), "c.png", b"\x89PNG\r\n\x1a\nnothing");
    assert!(read_family(&plain, Family::Image).is_none());
}

#[test]
fn document_values_from_a_pdf() {
    let dir = tempfile::tempdir().unwrap();
    let pdf = b"%PDF-1.4\n2 0 obj << /Type /Pages /Count 3 >> endobj\n5 0 obj << /Title (Report) /Author (Ana) /CreationDate (D:20240714) >> endobj";
    let p = write(dir.path(), "r.pdf", pdf);
    let r = read_family(&p, Family::Document).unwrap();
    assert_eq!(get(&r, "doc.title"), Value::Str("Report".into()));
    assert_eq!(get(&r, "doc.author"), Value::Str("Ana".into()));
    assert_eq!(get(&r, "doc.pages"), Value::Int(3));
    assert_eq!(get(&r, "doc.date").to_string(), "2024-07-14");
    // Other readers leave a document alone, and a document reader other files.
    assert!(read_family(&p, Family::Image).is_none());
    assert!(read_family(&write(dir.path(), "a.wav", &wav()), Family::Document).is_none());
}

#[test]
fn track_from_mp4() {
    let dir = tempfile::tempdir().unwrap();
    let p = write(dir.path(), "clip.mp4", &mp4());
    let r = read_family(&p, Family::Video).unwrap_or_else(|| panic!("no track info"));
    assert_eq!(get(&r, "video.duration"), Value::Int(95));
    assert_eq!(get(&r, "video.width"), Value::Int(3840));
    assert_eq!(get(&r, "video.height"), Value::Int(2160));
    assert_eq!(get(&r, "video.resolution"), Value::Str("4K".into()));
    assert!(get(&r, "video.codec").is_missing(), "this clip has no sample table");
    let Value::DateTime(z) = get(&r, "video.date") else { panic!("date: {r:?}") };
    assert_eq!(z.timestamp().as_second(), 1_720_952_553);
}

#[test]
fn cache_prefetch_and_media_tokens() {
    let dir = tempfile::tempdir().unwrap();
    let jpg = write(dir.path(), "a.jpg", &jpeg());
    let mov = write(dir.path(), "b.mp4", &mp4());
    let txt = write(dir.path(), "c.txt", b"hello");
    let items: Vec<Item> =
        [&jpg, &mov, &txt].iter().map(|p| Item::new((*p).clone(), dir.path().into(), ItemKind::File)).collect();
    let cache = Arc::new(MetaCache::new(Arc::new(RealFs)));
    let fams: BTreeSet<Family> = [Family::Media, Family::Hash(HashAlg::Crc32), Family::Hash(HashAlg::Md5)].into();
    let seen = std::sync::Mutex::new(Vec::new());
    assert!(cache.prefetch(&items, &fams, &AtomicBool::new(false), &|d, t| seen.lock().unwrap().push((d, t))));
    assert_eq!(seen.lock().unwrap().last(), Some(&(3, 3)));
    let crc = cache.read(&txt, Family::Hash(HashAlg::Crc32)).unwrap();
    assert_eq!(get(&crc, "hash.crc32"), Value::Str("3610a686".into()));

    let batch =
        edict_engine::steps::Batch { tz: jiff::tz::TimeZone::UTC, meta: Some(cache.clone()), ..Default::default() };
    let tz = jiff::tz::TimeZone::UTC;
    let date = |i: &Item| batch.tokens(i).resolve("media.date", None, &tz).to_string();
    assert_eq!(date(&items[0]), "2024-07-14");
    assert_eq!(date(&items[1]), "2024-07-14");
    assert!(batch.tokens(&items[2]).resolve("media.date", None, &tz).is_missing());
    assert_eq!(batch.tokens(&items[1]).resolve("media.width", None, &tz), Value::Int(3840));

    // A changed file is read again.
    std::fs::write(&txt, "other").unwrap();
    let crc2 = cache.read(&txt, Family::Hash(HashAlg::Crc32)).unwrap();
    assert_ne!(get(&crc2, "hash.crc32"), Value::Str("3610a686".into()));
    // Cancelled prefetch reports it.
    cache.clear();
    assert!(!cache.prefetch(&items, &fams, &AtomicBool::new(true), &|_, _| {}));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Garbage and truncated media never panic through, hang or crash.
    #[test]
    fn hostile_bytes_are_harmless(
        bytes in proptest::collection::vec(any::<u8>(), 0..4096),
        cut in 0usize..4096,
        ext in proptest::sample::select(vec!["mp3", "flac", "wav", "jpg", "heic", "cr3", "mp4", "mov", "mkv", "bin"]),
        prefix in proptest::sample::select(vec![0usize, 1, 2, 3]),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let mut data = match prefix {
            1 => jpeg(),
            2 => mp4(),
            3 => wav(),
            _ => Vec::new(),
        };
        let keep = cut.min(data.len());
        data.truncate(keep);
        data.extend(&bytes);
        let p = dir.path().join(format!("f.{ext}"));
        std::fs::write(&p, &data).unwrap();
        let start = std::time::Instant::now();
        for f in [Family::Audio, Family::Image, Family::Video] {
            let _ = read_family(&p, f);
        }
        prop_assert!(start.elapsed() < std::time::Duration::from_secs(5));
    }
}

/// Cold and warm prefetch of audio tags (run with --release --ignored).
#[test]
#[ignore = "performance check, needs a release build"]
fn prefetch_speed() {
    let dir = tempfile::tempdir().unwrap();
    let template = dir.path().join("t.wav");
    let mut small = wav();
    small.truncate(44 + 4096);
    small[40..44].copy_from_slice(&4096u32.to_le_bytes());
    let riff_len = (small.len() - 8) as u32;
    small[4..8].copy_from_slice(&riff_len.to_le_bytes());
    std::fs::write(&template, &small).unwrap();
    tag_file(&template, TagType::Id3v2);
    let bytes = std::fs::read(&template).unwrap();
    let n = 5000;
    let items: Vec<Item> = (0..n)
        .map(|i| {
            let p = dir.path().join(format!("{i:05}.wav"));
            std::fs::write(&p, &bytes).unwrap();
            Item::new(p, dir.path().into(), ItemKind::File)
        })
        .collect();
    let cache = MetaCache::new(Arc::new(RealFs));
    let fams: BTreeSet<Family> = [Family::Audio].into();
    let t = std::time::Instant::now();
    assert!(cache.prefetch(&items, &fams, &AtomicBool::new(false), &|_, _| {}));
    let cold = t.elapsed();
    let t = std::time::Instant::now();
    assert!(cache.prefetch(&items, &fams, &AtomicBool::new(false), &|_, _| {}));
    let warm = t.elapsed();
    eprintln!("{n} files: cold {cold:?}, warm {warm:?}");
    let r = cache.read(&items[n - 1].path, Family::Audio).unwrap();
    assert_eq!(get(&r, "audio.title"), Value::Str("Blue in Green".into()));
    assert!(cold.as_secs_f64() < 5.0 && warm.as_millis() < 500, "cold {cold:?}, warm {warm:?}");
}
