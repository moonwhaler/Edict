use std::io::Read;
use std::path::Path;

/// Which reader a file goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Audio,
    Image,
    Video,
    Document,
}

const AUDIO: &[&str] = &[
    "mp3", "flac", "ogg", "oga", "opus", "m4a", "m4b", "aac", "wav", "aif", "aiff", "aifc", "ape", "wv", "mpc", "spx",
];
const IMAGE: &[&str] = &[
    "jpg", "jpeg", "jpe", "heic", "heif", "hif", "avif", "png", "tif", "tiff", "dng", "cr3", "raf", "iiq", "nef",
    "arw", "cr2", "orf", "rw2", "pef", "srw", "webp",
];
const DOCUMENT: &[&str] = &["pdf", "epub", "docx", "xlsx", "pptx", "odt", "ods", "odp"];
const VIDEO: &[&str] = &["mp4", "m4v", "mov", "qt", "3gp", "3g2", "mkv", "webm"];

/// The reader for a file: by extension, or by its first bytes when the
/// extension is unknown. `None`: no metadata reader applies.
pub fn media_kind(path: &Path) -> Option<MediaKind> {
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    if let Some(ext) = ext.as_deref() {
        if AUDIO.contains(&ext) {
            return Some(MediaKind::Audio);
        }
        if IMAGE.contains(&ext) {
            return Some(MediaKind::Image);
        }
        if VIDEO.contains(&ext) {
            return Some(MediaKind::Video);
        }
        // Documents are told by their extension only (never sniffed).
        if DOCUMENT.contains(&ext) {
            return Some(MediaKind::Document);
        }
    }
    sniff(path)
}

fn sniff(path: &Path) -> Option<MediaKind> {
    let mut head = [0u8; 16];
    let mut f = std::fs::File::open(path).ok()?;
    let mut n = 0;
    while n < head.len() {
        match f.read(&mut head[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(_) => return None,
        }
    }
    let h = &head[..n];
    if h.starts_with(&[0xFF, 0xD8, 0xFF])
        || h.starts_with(b"\x89PNG")
        || h.starts_with(b"II*\0")
        || h.starts_with(b"MM\0*")
    {
        return Some(MediaKind::Image);
    }
    if h.starts_with(b"ID3")
        || h.starts_with(b"fLaC")
        || h.starts_with(b"OggS")
        || (h.starts_with(b"RIFF") && h.get(8..12) == Some(b"WAVE"))
        || h.starts_with(b"FORM")
    {
        return Some(MediaKind::Audio);
    }
    if h.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return Some(MediaKind::Video);
    }
    if h.get(4..8) == Some(b"ftyp") {
        let brand = h.get(8..12)?;
        return Some(match brand {
            b"heic" | b"heix" | b"mif1" | b"msf1" | b"avif" | b"crx " => MediaKind::Image,
            b"M4A " | b"M4B " => MediaKind::Audio,
            _ => MediaKind::Video,
        });
    }
    None
}
