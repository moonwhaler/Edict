//! Which files are photos, music, videos and documents, by their extension
//! in lower case.

pub const IMAGE: &[&str] = &[
    "jpg", "jpeg", "jpe", "heic", "heif", "hif", "avif", "png", "tif", "tiff", "dng", "cr3", "raf", "iiq", "nef",
    "arw", "cr2", "orf", "rw2", "pef", "srw", "webp",
];
pub const AUDIO: &[&str] = &[
    "mp3", "flac", "ogg", "oga", "opus", "m4a", "m4b", "aac", "wav", "aif", "aiff", "aifc", "ape", "wv", "mpc", "spx",
];
pub const VIDEO: &[&str] = &["mp4", "m4v", "mov", "qt", "3gp", "3g2", "mkv", "webm"];
/// Videos whose metadata can't be read.
pub const VIDEO_WITHOUT_METADATA: &[&str] = &["avi", "ts", "wmv"];
pub const DOCUMENT: &[&str] = &["pdf", "epub", "docx", "xlsx", "pptx", "odt", "ods", "odp"];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_extensions_of_starters_and_primaries_are_known() {
        let known = [IMAGE, AUDIO, VIDEO, VIDEO_WITHOUT_METADATA].concat();
        let starters = crate::library::starters()
            .into_iter()
            .flat_map(|s| crate::recipe::parse(&s.text).unwrap().recipe.filter.extensions);
        for ext in starters.chain(crate::companions::Companions::default().primary) {
            assert!(known.contains(&ext.as_str()), "{ext}");
        }
    }
}
