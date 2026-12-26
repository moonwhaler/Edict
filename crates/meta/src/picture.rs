//! How pictures are laid out as files: the chunks of PNG and WebP and the
//! segments of JPEG. Finds what describes a picture, and its size, without
//! reading the picture data.

use crate::source::Source;

/// Most bytes kept of what describes a picture.
const CAP: usize = 4 * 1024 * 1024;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
/// A closing PNG chunk, with its checksum.
const PNG_END: &[u8] = b"\0\0\0\0IEND\xae\x42\x60\x82";

/// Chunks of PNG and WebP that hold the picture itself.
const PIXELS: [&[u8; 4]; 6] = [b"IDAT", b"fdAT", b"VP8 ", b"VP8L", b"ALPH", b"ANMF"];

fn le16(b: &[u8], at: usize) -> Option<u32> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?).into())
}

fn le24(b: &[u8], at: usize) -> Option<u32> {
    Some(le16(b, at)? | u32::from(*b.get(at + 2)?) << 16)
}

fn be16(b: &[u8], at: usize) -> Option<u32> {
    Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?).into())
}

/// Copies the chunks from `at` on that don't hold the picture. `layout` gives
/// a chunk's kind and its length on the disk by its first eight bytes.
fn copy_chunks(src: &mut Source, mut at: u64, out: &mut Vec<u8>, layout: fn([u8; 8]) -> ([u8; 4], u64)) -> Option<()> {
    let end = src.len()?;
    while let Ok(head) = <[u8; 8]>::try_from(src.read_at(at, 8)?) {
        let (kind, len) = layout(head);
        if &kind == b"IEND" || at + len > end {
            break;
        }
        if !PIXELS.contains(&&kind) && out.len() as u64 + len <= CAP as u64 {
            out.extend(src.read_at(at, len as usize)?);
        }
        at += len;
    }
    Some(())
}

/// A PNG or WebP file without its picture data. `None` for any other file.
pub fn without_pixels(src: &mut Source) -> Option<Vec<u8>> {
    let mut out = src.read_at(0, 16)?;
    if out.starts_with(PNG) && out.ends_with(b"IHDR") {
        out.truncate(PNG.len());
        copy_chunks(src, PNG.len() as u64, &mut out, |[a, b, c, d, kind @ ..]| {
            (kind, u64::from(u32::from_be_bytes([a, b, c, d])) + 12)
        })?;
        out.extend(PNG_END);
    } else if out.starts_with(b"RIFF") && out.get(8..12) == Some(b"WEBP") {
        out.truncate(12);
        // Chunks have an even length.
        copy_chunks(src, 12, &mut out, |[a, b, c, d, len @ ..]| {
            ([a, b, c, d], u64::from(u32::from_le_bytes(len)).next_multiple_of(2) + 8)
        })?;
        let size = out.len() as u32 - 8;
        out[4..8].copy_from_slice(&size.to_le_bytes());
    } else {
        return None;
    }
    Some(out)
}

/// A JPEG segment: its marker and where its content is.
pub struct Segment {
    pub marker: u8,
    pub at: u64,
    pub len: usize,
}

/// The segments of a JPEG file up to its picture data. A file that ends early
/// has those before its end; any other file has none.
pub fn jpeg_segments(src: &mut Source) -> Vec<Segment> {
    let mut out = Vec::new();
    if src.read_at(0, 2).is_none_or(|b| b != [0xFF, 0xD8]) {
        return out;
    }
    let mut at = 2;
    while let Some([0xFF, marker, len @ ..]) = src.read_at(at, 4).as_deref() {
        match (marker, len) {
            // Start of picture data, end of image.
            (0xDA | 0xD9, _) => break,
            // A fill byte.
            (0xFF, _) => at += 1,
            // Markers without content.
            (0x01 | 0xD0..=0xD7, _) => at += 2,
            (_, &[a, b]) => {
                let len = u16::from_be_bytes([a, b]).max(2);
                out.push(Segment { marker: *marker, at: at + 4, len: usize::from(len) - 2 });
                at += 2 + u64::from(len);
            }
            _ => break,
        }
    }
    out
}

/// Width and height as a JPEG, PNG or WebP file's own header states them.
pub fn size(src: &mut Source) -> Option<(u32, u32)> {
    let head = src.read_at(0, 32)?;
    if head.starts_with(PNG) {
        return Some((be16(&head, 16)? << 16 | be16(&head, 18)?, be16(&head, 20)? << 16 | be16(&head, 22)?));
    }
    match head.get(12..16) {
        Some(b"VP8X") => return Some((le24(&head, 24)? + 1, le24(&head, 27)? + 1)),
        // 14 bits each, less one, after a signature byte.
        Some(b"VP8L") => {
            let bits = le16(&head, 21)? | le16(&head, 23)? << 16;
            return Some(((bits & 0x3FFF) + 1, (bits >> 14 & 0x3FFF) + 1));
        }
        // The two highest bits ask for scaling.
        Some(b"VP8 ") => return Some((le16(&head, 26)? & 0x3FFF, le16(&head, 28)? & 0x3FFF)),
        _ => {}
    }
    // The start of a frame, of whichever kind; C4, C8 and CC are tables.
    let frame = jpeg_segments(src)
        .into_iter()
        .find(|s| matches!(s.marker, 0xC0..=0xCF) && !matches!(s.marker, 0xC4 | 0xC8 | 0xCC))?;
    let frame = src.read_at(frame.at, frame.len.min(5))?;
    Some((be16(&frame, 3)?, be16(&frame, 1)?))
}
