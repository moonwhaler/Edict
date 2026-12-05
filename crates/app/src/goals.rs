//! The goals gallery: built-in starters offered as cards, and which of them
//! fit the files that were dropped.

use std::path::Path;

/// The starters shown in the empty window, in order: (starter name, a step
/// type whose icon stands for the goal).
pub const GALLERY: &[(&str, &str)] = &[
    ("photos-by-day", "folders"),
    ("music", "info"),
    ("series", "number"),
    ("anime", "number"),
    ("date-prefix", "date"),
    ("number", "number"),
    ("clean-up", "clean"),
    ("spaces", "replace"),
    ("title-case", "case"),
    ("extensions", "extension"),
    ("checksum", "template"),
];

const PHOTOS: &[&str] = &[
    "jpg", "jpeg", "png", "heic", "heif", "avif", "webp", "tif", "tiff", "dng", "cr2", "cr3", "nef", "arw", "orf",
    "rw2", "raf",
];
const VIDEO: &[&str] = &["mkv", "mp4", "m4v", "avi", "mov", "webm", "ts", "wmv"];
const MUSIC: &[&str] = &["mp3", "flac", "ogg", "opus", "m4a", "aac", "wav", "aiff", "ape", "wv"];

/// What most of a batch is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mostly {
    Photos,
    Music,
    Video,
}

impl Mostly {
    pub fn id(self) -> &'static str {
        match self {
            Mostly::Photos => "photos",
            Mostly::Music => "music",
            Mostly::Video => "video",
        }
    }

    /// Starters worth offering for such a batch, best first.
    pub fn starters(self) -> &'static [&'static str] {
        match self {
            Mostly::Photos => &["photos-by-day", "date-prefix", "number"],
            Mostly::Music => &["music", "title-case", "clean-up"],
            Mostly::Video => &["series", "anime", "clean-up"],
        }
    }
}

/// The kind at least three files and 60 % of the batch share, with its
/// count and the batch size. Decided by extension only: no file is opened.
pub fn mostly<'a>(paths: impl Iterator<Item = &'a Path>) -> Option<(Mostly, usize, usize)> {
    let (mut photos, mut music, mut video, mut total) = (0usize, 0usize, 0usize, 0usize);
    for p in paths {
        total += 1;
        let Some(ext) = p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase) else { continue };
        if PHOTOS.contains(&ext.as_str()) {
            photos += 1;
        } else if MUSIC.contains(&ext.as_str()) {
            music += 1;
        } else if VIDEO.contains(&ext.as_str()) {
            video += 1;
        }
    }
    let (kind, n) = [(Mostly::Photos, photos), (Mostly::Music, music), (Mostly::Video, video)]
        .into_iter()
        .max_by_key(|(_, n)| *n)
        .unwrap_or((Mostly::Photos, 0));
    (n >= 3 && n * 10 >= total * 6).then_some((kind, n, total))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn batch(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn a_batch_is_named_after_what_most_of_it_is() {
        let photos = batch(&["a.JPG", "b.cr3", "c.png", "notes.txt"]);
        assert_eq!(mostly(photos.iter().map(PathBuf::as_path)), Some((Mostly::Photos, 3, 4)));
        let music = batch(&["1.flac", "2.mp3", "3.ogg", "cover.jpg"]);
        assert_eq!(mostly(music.iter().map(PathBuf::as_path)), Some((Mostly::Music, 3, 4)));
    }

    #[test]
    fn mixed_or_tiny_batches_get_no_suggestion() {
        let mixed = batch(&["a.jpg", "b.mp3", "c.txt", "d.pdf", "e.doc"]);
        assert_eq!(mostly(mixed.iter().map(PathBuf::as_path)), None);
        let tiny = batch(&["a.jpg", "b.jpg"]);
        assert_eq!(mostly(tiny.iter().map(PathBuf::as_path)), None);
    }

    #[test]
    fn every_gallery_card_is_a_built_in_starter() {
        let ids: Vec<String> = edict_engine::library::starters().into_iter().map(|e| e.id).collect();
        for (name, _) in GALLERY {
            assert!(ids.contains(&format!("starter:{name}")), "{name}");
        }
        let episodes = batch(&["e1.mkv", "e2.mkv", "e3.mp4", "e1.srt"]);
        assert_eq!(mostly(episodes.iter().map(PathBuf::as_path)), Some((Mostly::Video, 3, 4)));
        for kind in [Mostly::Photos, Mostly::Music, Mostly::Video] {
            for name in kind.starters() {
                assert!(GALLERY.iter().any(|(n, _)| n == name), "{name}");
            }
        }
    }
}
