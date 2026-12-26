use std::path::Path;
use std::sync::atomic::AtomicBool;

use edict_engine::filetypes::{AUDIO, DOCUMENT, IMAGE, VIDEO};

use crate::source::Source;

/// Which reader a file goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Audio,
    Image,
    Video,
    Document,
}

/// The reader for a file: by extension, or by its first bytes when the
/// extension is unknown. `None`: no metadata reader applies.
pub fn media_kind(path: &Path) -> Option<MediaKind> {
    by_extension(path).or_else(|| sniff(&mut Source::open(path, &AtomicBool::new(false)).ok()??))
}

pub(crate) fn by_extension(path: &Path) -> Option<MediaKind> {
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
    None
}

pub(crate) fn sniff(src: &mut Source) -> Option<MediaKind> {
    let h = src.read_at(0, 16)?;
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
