//! Technical data of a video (codec, frame rate, HDR, audio codec) read
//! from the container's own tables: the `moov` box of MP4/MOV files and the
//! `Tracks` element of Matroska/WebM files. Only headers are read, never
//! picture data, and never more than a fixed number of bytes.

use std::io::{Read, Seek, SeekFrom};

use crate::source::Source;

/// Most bytes read of the box or element that holds the tracks.
const CAP: usize = 8 * 1024 * 1024;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Tech {
    pub codec: Option<String>,
    pub audio: Option<String>,
    pub fps: Option<f64>,
    pub hdr: Option<&'static str>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub header: Option<Header>,
    /// The file has QuickTime's creation date, which carries its UTC offset.
    pub own_offset: bool,
}

/// An MP4 or MOV movie header. Either value is `None` where the recorder
/// left it unknown.
#[derive(Debug, Clone, PartialEq)]
pub struct Header {
    pub created: Option<jiff::Timestamp>,
    /// In seconds, rounded up.
    pub duration: Option<i64>,
}

fn be64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn be16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

/// "HDR10" for PQ, "HLG" for hybrid log-gamma, by transfer characteristic.
fn hdr(transfer: u64) -> Option<&'static str> {
    match transfer {
        16 => Some("HDR10"),
        18 => Some("HLG"),
        _ => None,
    }
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

// ---- MP4 / MOV ---------------------------------------------------------

/// The child boxes of an MP4 box body: (type, body).
fn boxes(mut b: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    while b.len() >= 8 {
        let (Some(size), Ok(kind)) = (be32(b, 0), <[u8; 4]>::try_from(&b[4..8])) else { break };
        let (header, size) = match size {
            0 => (8, b.len()),
            1 => match be64(b, 8) {
                Some(s) => (16, usize::try_from(s).unwrap_or(usize::MAX)),
                None => break,
            },
            n => (8, n as usize),
        };
        if size < header || size > b.len() {
            break;
        }
        out.push((kind, &b[header..size]));
        b = &b[size..];
    }
    out
}

fn child<'a>(b: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(b).into_iter().find(|(k, _)| k == kind).map(|(_, body)| body)
}

fn mp4_codec(fourcc: &[u8; 4]) -> String {
    match fourcc {
        b"avc1" | b"avc3" => "H.264",
        b"hvc1" | b"hev1" | b"dvh1" | b"dvhe" => "HEVC",
        b"av01" => "AV1",
        b"vp09" => "VP9",
        b"vp08" => "VP8",
        b"mp4v" => "MPEG-4",
        b"apch" | b"apcn" | b"apcs" | b"apco" | b"ap4h" | b"ap4x" => "ProRes",
        b"mp4a" => "AAC",
        b"ac-3" => "AC-3",
        b"ec-3" => "E-AC-3",
        b"Opus" => "Opus",
        b"fLaC" => "FLAC",
        b"alac" => "ALAC",
        other => return String::from_utf8_lossy(other).trim().to_owned(),
    }
    .to_owned()
}

/// Reads an `mvhd` box body; version 1 stores 64-bit times.
fn movie_header(b: &[u8]) -> Option<Header> {
    /// From 1904, where MP4 times start, to 1970.
    const EPOCH: i64 = 2_082_844_800;
    let (created, timescale, duration) = match b.first()? {
        1 => (be64(b, 4)?, be32(b, 20)?, be64(b, 24)?),
        _ => (be32(b, 4)?.into(), be32(b, 12)?, be32(b, 16).map(|d| if d == u32::MAX { u64::MAX } else { d.into() })?),
    };
    // Writers that don't know the time store zero, counted from 1904 or 1970.
    let created = i64::try_from(created).ok().map(|s| s - EPOCH).filter(|s| *s > 0);
    // All ones: unknown.
    let known = Some(duration).filter(|d| *d != u64::MAX);
    let ms = known.and_then(|d| (u128::from(d) * 1000).checked_div(timescale.into()));
    Some(Header {
        created: created.and_then(|s| jiff::Timestamp::from_second(s).ok()),
        duration: ms.and_then(|ms| i64::try_from(ms.div_ceil(1000)).ok()).filter(|s| *s > 0),
    })
}

/// Reads the tracks of a `moov` box body.
pub fn parse_moov(moov: &[u8]) -> Tech {
    let mut t = Tech {
        header: child(moov, b"mvhd").and_then(movie_header),
        own_offset: child(moov, b"meta")
            .is_some_and(|m| crate::xmp::find(m, b"com.apple.quicktime.creationdate").is_some()),
        ..Tech::default()
    };
    for (_, trak) in boxes(moov).into_iter().filter(|(k, _)| k == b"trak") {
        let Some(mdia) = child(trak, b"mdia") else { continue };
        let handler = child(mdia, b"hdlr").and_then(|h| h.get(8..12));
        let Some(stbl) = child(mdia, b"minf").and_then(|m| child(m, b"stbl")) else { continue };
        // stsd: version/flags (4), entry count (4), then the first entry.
        let entry = child(stbl, b"stsd").and_then(|s| boxes(s.get(8..)?).into_iter().next());
        let Some((fourcc, body)) = entry else { continue };
        match handler {
            Some(b"vide") if t.codec.is_none() => {
                t.codec = Some(mp4_codec(&fourcc));
                // Visual sample entry: 8 bytes, 16 predefined, width, height.
                t.width = be16(body, 24).map(u32::from).filter(|w| *w > 0);
                t.height = be16(body, 26).map(u32::from).filter(|h| *h > 0);
                // Colour information, where the entry carries it.
                if let Some(at) = body.windows(8).position(|w| w == b"colrnclx") {
                    t.hdr = be16(body, at + 10).and_then(|tr| hdr(u64::from(tr)));
                }
                // Frame rate: samples per second over the whole track.
                let timescale = child(mdia, b"mdhd").and_then(|m| match m.first()? {
                    1 => be32(m, 20),
                    _ => be32(m, 12),
                });
                let stts = child(stbl, b"stts");
                let (mut samples, mut ticks) = (0u64, 0u64);
                if let Some(s) = stts {
                    for i in 0..be32(s, 4).unwrap_or(0).min(100_000) as usize {
                        let (Some(n), Some(d)) = (be32(s, 8 + i * 8), be32(s, 12 + i * 8)) else { break };
                        samples += u64::from(n);
                        ticks += u64::from(n) * u64::from(d);
                    }
                }
                if let (Some(ts), true) = (timescale, ticks > 0 && samples > 1) {
                    let fps = samples as f64 * f64::from(ts) / ticks as f64;
                    t.fps = (fps.is_finite() && fps > 0.0 && fps < 1000.0).then(|| round3(fps));
                }
            }
            Some(b"soun") if t.audio.is_none() => t.audio = Some(mp4_codec(&fourcc)),
            _ => {}
        }
    }
    t
}

/// Finds and reads the `moov` box of an MP4/MOV file, wherever it sits.
fn read_mp4(f: &mut Source) -> Option<Tech> {
    let len = f.len()?;
    let mut pos = 0u64;
    // A well-formed file has a handful of top-level boxes.
    for _ in 0..64 {
        if pos + 8 > len {
            return None;
        }
        f.seek(SeekFrom::Start(pos)).ok()?;
        let mut head = [0u8; 16];
        f.read_exact(&mut head[..8]).ok()?;
        let mut size = u64::from(be32(&head, 0)?);
        let mut header = 8u64;
        if size == 1 {
            f.read_exact(&mut head[8..]).ok()?;
            size = u64::from_be_bytes(head[8..16].try_into().ok()?);
            header = 16;
        } else if size == 0 {
            size = len - pos;
        }
        if size < header {
            return None;
        }
        if &head[4..8] == b"moov" {
            let mut body = vec![0u8; usize::try_from(size - header).ok()?.min(CAP)];
            f.read_exact(&mut body).ok()?;
            return Some(parse_moov(&body));
        }
        pos = pos.checked_add(size)?;
    }
    None
}

// ---- Matroska / WebM ---------------------------------------------------

/// Most bytes an EBML element's ID and size take.
const ELEMENT_HEAD: usize = 12;

/// The head of the EBML element at the start of `b`: (id, length of the head,
/// size of the body). A live stream leaves the size unknown.
fn element_head(b: &[u8]) -> Option<(u32, usize, Option<u64>)> {
    let first = *b.first()?;
    let id_len = first.leading_zeros() as usize + 1;
    if id_len > 4 {
        return None;
    }
    let id = b.get(..id_len)?.iter().fold(0u32, |a, x| (a << 8) | u32::from(*x));
    let s0 = *b.get(id_len)?;
    let size_len = s0.leading_zeros() as usize + 1;
    if size_len > 8 {
        return None;
    }
    let raw = b.get(id_len..id_len + size_len)?;
    let mut size = u64::from(s0) & (0xFF >> size_len);
    for x in &raw[1..] {
        size = (size << 8) | u64::from(*x);
    }
    // All ones: unknown.
    let known = size != (1u64 << (7 * size_len)) - 1;
    Some((id, id_len + size_len, known.then_some(size)))
}

/// One EBML element at the start of `b`: (id, body, bytes used). A body
/// that runs past the buffer, or of unknown size, is cut at its end.
fn element(b: &[u8]) -> Option<(u32, &[u8], usize)> {
    let (id, start, size) = element_head(b)?;
    let size = size.and_then(|s| usize::try_from(s).ok()).unwrap_or(usize::MAX);
    let end = start.saturating_add(size).min(b.len());
    Some((id, &b[start..end], end))
}

fn elements(mut b: &[u8]) -> Vec<(u32, &[u8])> {
    let mut out = Vec::new();
    while let Some((id, body, used)) = element(b) {
        out.push((id, body));
        if used == 0 || used >= b.len() {
            break;
        }
        b = &b[used..];
    }
    out
}

fn uint(b: &[u8]) -> u64 {
    b.iter().take(8).fold(0, |a, x| (a << 8) | u64::from(*x))
}

fn mkv_codec(id: &str) -> String {
    let known = [
        ("V_MPEG4/ISO/AVC", "H.264"),
        ("V_MPEGH/ISO/HEVC", "HEVC"),
        ("V_AV1", "AV1"),
        ("V_VP9", "VP9"),
        ("V_VP8", "VP8"),
        ("V_MPEG2", "MPEG-2"),
        ("A_AAC", "AAC"),
        ("A_EAC3", "E-AC-3"),
        ("A_AC3", "AC-3"),
        ("A_DTS", "DTS"),
        ("A_OPUS", "Opus"),
        ("A_FLAC", "FLAC"),
        ("A_VORBIS", "Vorbis"),
        ("A_TRUEHD", "TrueHD"),
        ("A_MPEG/L3", "MP3"),
    ];
    known.iter().find(|(prefix, _)| id.starts_with(prefix)).map_or_else(
        || id.trim_start_matches(['V', 'A']).trim_start_matches('_').to_owned(),
        |(_, name)| (*name).to_owned(),
    )
}

/// Finds and reads the `Tracks` element of a Matroska/WebM file, going from
/// element to element.
fn read_mkv(f: &mut Source) -> Option<Tech> {
    const SEGMENT: u32 = 0x1853_8067;
    const TRACKS: u32 = 0x1654_AE6B;
    let mut at = 0u64;
    // The tracks come before the picture data, after a few other elements.
    for _ in 0..256 {
        let (id, head, size) = element_head(&f.read_at(at, ELEMENT_HEAD)?)?;
        at += head as u64;
        match (id, size) {
            // The rest of the file sits inside it.
            (SEGMENT, _) => {}
            (TRACKS, _) => {
                let size = size.and_then(|s| usize::try_from(s).ok()).unwrap_or(usize::MAX);
                return Some(parse_tracks(&f.read_at(at, size.min(CAP))?));
            }
            (_, size) => at = at.checked_add(size?)?,
        }
    }
    None
}

/// Reads the body of a `Tracks` element.
fn parse_tracks(tracks: &[u8]) -> Tech {
    let mut t = Tech::default();
    for (_, entry) in elements(tracks).into_iter().filter(|(id, _)| *id == 0xAE) {
        let parts = elements(entry);
        let get = |id: u32| parts.iter().find(|(k, _)| *k == id).map(|(_, b)| *b);
        let codec = get(0x86).map(|b| mkv_codec(String::from_utf8_lossy(b).trim_end_matches('\0')));
        match get(0x83).map(uint) {
            Some(1) if t.codec.is_none() => {
                t.codec = codec;
                // DefaultDuration: nanoseconds per frame.
                t.fps = get(0x23_E383)
                    .map(uint)
                    .filter(|ns| *ns > 0)
                    .map(|ns| round3(1e9 / ns as f64))
                    .filter(|f| *f < 1000.0);
                if let Some(video) = get(0xE0) {
                    let v = elements(video);
                    let vget = |id: u32| v.iter().find(|(k, _)| *k == id).map(|(_, b)| *b);
                    let pixels = |id| vget(id).map(uint).and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0);
                    t.width = pixels(0xB0);
                    t.height = pixels(0xBA);
                    t.hdr = vget(0x55B0)
                        .and_then(|colour| elements(colour).into_iter().find(|(k, _)| *k == 0x55BA))
                        .and_then(|(_, tr)| hdr(uint(tr)));
                }
            }
            Some(2) if t.audio.is_none() => t.audio = codec,
            _ => {}
        }
    }
    t
}

/// The technical data of a video file, by its container.
pub fn read(src: &mut Source) -> Option<Tech> {
    src.restart(crate::READ_CAP);
    if src.read_at(0, 4)? == [0x1A, 0x45, 0xDF, 0xA3] {
        return read_mkv(src);
    }
    read_mp4(src)
}

/// "4K", "1080p" and so on: the largest 16:9 class that one side of the
/// picture fills, so a cropped or upright video keeps its class.
pub fn resolution_label(width: u32, height: u32) -> String {
    const CLASSES: [(u32, u32, &str); 6] = [
        (7680, 4320, "8K"),
        (3840, 2160, "4K"),
        (2560, 1440, "1440p"),
        (1920, 1080, "1080p"),
        (1280, 720, "720p"),
        (848, 480, "480p"),
    ];
    let (long, short) = (width.max(height), width.min(height));
    CLASSES
        .iter()
        .find(|(l, s, _)| long >= *l || short >= *s)
        .map_or_else(|| format!("{short}p"), |(_, _, name)| (*name).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::tests::source;

    fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend(kind);
        v.extend(body);
        v
    }

    fn trak(handler: &[u8; 4], fourcc: &[u8; 4], entry: &[u8], timescale: u32, stts: &[(u32, u32)]) -> Vec<u8> {
        let mut hdlr = vec![0; 8];
        hdlr.extend(handler);
        let mut mdhd = vec![0; 12];
        mdhd.extend(timescale.to_be_bytes());
        mdhd.extend([0; 8]);
        let mut stsd = vec![0, 0, 0, 0, 0, 0, 0, 1];
        stsd.extend(bx(fourcc, entry));
        let mut table = vec![0, 0, 0, 0];
        table.extend((stts.len() as u32).to_be_bytes());
        for (n, d) in stts {
            table.extend(n.to_be_bytes());
            table.extend(d.to_be_bytes());
        }
        let stbl = [bx(b"stsd", &stsd), bx(b"stts", &table)].concat();
        let mdia = [bx(b"mdhd", &mdhd), bx(b"hdlr", &hdlr), bx(b"minf", &bx(b"stbl", &stbl))].concat();
        bx(b"trak", &bx(b"mdia", &mdia))
    }

    #[test]
    fn mp4_tracks_give_codec_frame_rate_and_hdr() {
        // Visual entry: 24 bytes, width, height, then a colr box (BT.2020, PQ).
        let mut visual = vec![0u8; 24];
        visual.extend(3840u16.to_be_bytes());
        visual.extend(2160u16.to_be_bytes());
        visual.extend([0; 50]);
        let mut colr = b"nclx".to_vec();
        colr.extend([0, 9, 0, 16, 0, 9, 0]);
        visual.extend(bx(b"colr", &colr));
        let moov = [
            trak(b"vide", b"hvc1", &visual, 24000, &[(240, 1001)]),
            trak(b"soun", b"ec-3", &[0; 28], 48000, &[(100, 1536)]),
        ]
        .concat();
        let t = parse_moov(&moov);
        assert_eq!(t.codec.as_deref(), Some("HEVC"));
        assert_eq!(t.audio.as_deref(), Some("E-AC-3"));
        assert_eq!(t.fps, Some(23.976));
        assert_eq!(t.hdr, Some("HDR10"));
        assert_eq!(t.height, Some(2160));
        // Plain H.264 without colour information.
        let t = parse_moov(&trak(b"vide", b"avc1", &[0; 78], 30000, &[(300, 1000)]));
        assert_eq!((t.codec.as_deref(), t.fps, t.hdr), (Some("H.264"), Some(30.0), None));
    }

    fn el(id: &[u8], body: &[u8]) -> Vec<u8> {
        let mut v = id.to_vec();
        assert!(body.len() < 0x4000);
        v.extend([0x40 | (body.len() >> 8) as u8, body.len() as u8]);
        v.extend(body);
        v
    }

    #[test]
    fn matroska_tracks_give_codec_frame_rate_and_hdr() {
        let colour = el(&[0x55, 0xB0], &el(&[0x55, 0xBA], &[18]));
        let video = [el(&[0xBA], &[0x04, 0x38]), colour].concat();
        let v = [
            el(&[0x83], &[1]),
            el(&[0x86], b"V_AV1"),
            el(&[0x23, 0xE3, 0x83], &41_708_333u32.to_be_bytes()),
            el(&[0xE0], &video),
        ]
        .concat();
        let a = [el(&[0x83], &[2]), el(&[0x86], b"A_OPUS")].concat();
        let tracks = el(&[0x16, 0x54, 0xAE, 0x6B], &[el(&[0xAE], &v), el(&[0xAE], &a)].concat());
        let file = [el(&[0x1A, 0x45, 0xDF, 0xA3], &[]), el(&[0x18, 0x53, 0x80, 0x67], &tracks)].concat();
        let t = read(&mut source(&file)).unwrap();
        assert_eq!(t.codec.as_deref(), Some("AV1"));
        assert_eq!(t.audio.as_deref(), Some("Opus"));
        assert_eq!(t.fps, Some(23.976));
        assert_eq!(t.hdr, Some("HLG"));
        assert_eq!(t.height, Some(1080));
    }

    #[test]
    fn broken_input_is_harmless() {
        assert_eq!(parse_moov(&[0xFF; 64]), Tech::default());
        assert_eq!(parse_moov(&bx(b"trak", &[1, 2, 3])), Tech::default());
        assert_eq!(parse_tracks(&[0xAE, 0xFF, 0xFF]), Tech::default());
        assert_eq!(read(&mut source(&[0x1A, 0x45, 0xDF, 0xA3, 0xFF, 0xFF])), None);
        assert_eq!(read(&mut source(&[])), None);
    }

    #[test]
    fn resolution_by_both_sides() {
        for (width, height, label) in [
            (3840, 2160, "4K"),
            (1920, 1080, "1080p"),
            (1920, 800, "1080p"),
            (1080, 1920, "1080p"),
            (1440, 1080, "1080p"),
            (4096, 1716, "4K"),
            (720, 576, "480p"),
            (640, 360, "360p"),
        ] {
            assert_eq!(resolution_label(width, height), label, "{width}x{height}");
        }
    }

    #[test]
    fn movie_headers_with_32_and_64_bit_times() {
        let created = 2_082_844_800u64 + 1_720_952_553;
        let head = |version: u8, created: u64, timescale: u32, duration: u64| {
            let mut b = vec![version, 0, 0, 0];
            if version == 1 {
                b.extend([created.to_be_bytes(), created.to_be_bytes()].concat());
                b.extend(timescale.to_be_bytes());
                b.extend(duration.to_be_bytes());
            } else {
                for v in [created as u32, created as u32, timescale, duration as u32] {
                    b.extend(v.to_be_bytes());
                }
            }
            parse_moov(&bx(b"mvhd", &b)).header.unwrap()
        };
        for version in [0, 1] {
            let h = head(version, created, 1000, 94_001);
            assert_eq!((h.created.unwrap().as_second(), h.duration), (1_720_952_553, Some(95)));
            assert_eq!(head(version, 0, 0, 5), Header { created: None, duration: None });
            let unknown = head(version, created, 1000, u64::MAX);
            assert_eq!((unknown.created, unknown.duration), (h.created, None));
        }
        assert_eq!(head(1, created, 1, 1 << 33).duration, Some(1 << 33));
    }
}
