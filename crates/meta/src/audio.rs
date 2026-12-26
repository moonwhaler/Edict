use std::path::Path;

use edict_engine::metadata::{MetaRecord, MetaValue};
use edict_engine::value::Value;
use lofty::config::ParseOptions;
use lofty::file::{AudioFile, FileType, TaggedFile, TaggedFileExt};
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey};

use crate::source::Source;

fn text(s: impl AsRef<str>) -> Option<MetaValue> {
    let s = s.as_ref().trim();
    (!s.is_empty()).then(|| MetaValue::Value(Value::Str(s.to_owned())))
}

fn int(n: impl Into<i64>) -> MetaValue {
    MetaValue::Value(Value::Int(n.into()))
}

fn codec(t: FileType) -> &'static str {
    match t {
        FileType::Aac => "AAC",
        FileType::Aiff => "AIFF",
        FileType::Ape => "APE",
        FileType::Flac => "FLAC",
        FileType::Mpeg => "MP3",
        FileType::Mp4 => "M4A",
        FileType::Mpc => "MPC",
        FileType::Opus => "OPUS",
        FileType::Vorbis => "OGG",
        FileType::Speex => "SPEEX",
        FileType::Wav => "WAV",
        FileType::WavPack => "WV",
        _ => "audio",
    }
}

/// Most bytes read from a song. The tag of one with large pictures can take
/// more than a picture's header does.
const CAP: u64 = 32 * 1024 * 1024;

/// The content tells the format; the extension counts only where it doesn't.
fn parse(src: &mut Source, path: &Path, opts: ParseOptions) -> Option<TaggedFile> {
    src.restart(CAP);
    let mut probe = Probe::new(src).options(opts);
    if let Some(t) = FileType::from_path(path) {
        probe = probe.set_file_type(t);
    }
    probe.guess_file_type().ok()?.read().ok()
}

/// Tags and stream properties. Cover art is never loaded. The length of a raw
/// AAC stream is worked out from the part of it within [`CAP`].
pub fn read(src: &mut Source, path: &Path) -> Option<MetaRecord> {
    let mut opts = ParseOptions::new().read_cover_art(false);
    let mut file = parse(src, path, opts);
    if file.is_none() && src.spent() {
        file = parse(src, path, opts.read_properties(false));
    }
    let file = file?;
    let mut r = MetaRecord::new();
    if let Some(tag) = file.primary_tag().or_else(|| file.first_tag()) {
        let mut put = |k: &'static str, v: Option<MetaValue>| {
            if let Some(v) = v {
                r.insert(k, v);
            }
        };
        put("audio.title", tag.title().and_then(text));
        put("audio.artist", tag.artist().and_then(text));
        put("audio.album", tag.album().and_then(text));
        put("audio.genre", tag.genre().and_then(text));
        put("audio.comment", tag.comment().and_then(text));
        put("audio.albumartist", tag.get_string(ItemKey::AlbumArtist).and_then(text));
        put("audio.composer", tag.get_string(ItemKey::Composer).and_then(text));
        put("audio.label", tag.get_string(ItemKey::Label).and_then(text));
        put("audio.catalog", tag.get_string(ItemKey::CatalogNumber).and_then(text));
        put("audio.isrc", tag.get_string(ItemKey::Isrc).and_then(text));
        put("audio.key", tag.get_string(ItemKey::InitialKey).and_then(text));
        put("audio.mood", tag.get_string(ItemKey::Mood).and_then(text));
        put("audio.language", tag.get_string(ItemKey::Language).and_then(text));
        put("audio.conductor", tag.get_string(ItemKey::Conductor).and_then(text));
        put("audio.work", tag.get_string(ItemKey::Work).and_then(text));
        put("audio.subtitle", tag.get_string(ItemKey::TrackSubtitle).and_then(text));
        put("audio.releasetype", tag.get_string(ItemKey::MusicBrainzReleaseType).and_then(text));
        put("audio.mb.recording", tag.get_string(ItemKey::MusicBrainzRecordingId).and_then(text));
        put("audio.mb.release", tag.get_string(ItemKey::MusicBrainzReleaseId).and_then(text));
        // "Label" is often stored as the publisher.
        if tag.get_string(ItemKey::Label).is_none() {
            put("audio.label", tag.get_string(ItemKey::Publisher).and_then(text));
        }
        let number = |key| tag.get_string(key).and_then(|s| s.trim().split('.').next()?.parse::<i64>().ok());
        put("audio.bpm", number(ItemKey::IntegerBpm).or_else(|| number(ItemKey::Bpm)).filter(|n| *n > 0).map(int));
        put(
            "audio.originalyear",
            tag.get_string(ItemKey::OriginalReleaseDate)
                .and_then(|s| s.trim().get(..4)?.parse::<i64>().ok())
                .filter(|y| *y > 0)
                .map(int),
        );
        put(
            "audio.compilation",
            tag.get_string(ItemKey::FlagCompilation).map(str::trim).filter(|s| *s == "1").map(|_| int(1i64)),
        );
        put("audio.track", tag.track().map(int));
        put("audio.tracktotal", tag.track_total().map(int));
        put("audio.disc", tag.disk().map(int));
        put("audio.disctotal", tag.disk_total().map(int));
        if let Some(d) = tag.date() {
            put("audio.year", Some(int(d.year)));
            if let (Some(m), Some(day)) = (d.month, d.day)
                && let Ok(date) = jiff::civil::Date::new(d.year as i16, m as i8, day as i8)
            {
                let time = jiff::civil::Time::new(
                    d.hour.unwrap_or(0) as i8,
                    d.minute.unwrap_or(0) as i8,
                    d.second.unwrap_or(0) as i8,
                    0,
                )
                .unwrap_or(jiff::civil::Time::midnight());
                put("audio.date", Some(MetaValue::Naive(date.to_datetime(time))));
            }
        } else if let Some(s) =
            [ItemKey::RecordingDate, ItemKey::Year, ItemKey::ReleaseDate, ItemKey::OriginalReleaseDate]
                .into_iter()
                .find_map(|k| tag.get_string(k))
        {
            let s = s.trim();
            let digits: String = s.chars().take(4).collect();
            if digits.len() == 4
                && let Ok(n) = digits.parse::<i64>()
            {
                put("audio.year", Some(int(n)));
            }
            if let Some(d) = s.get(..10).and_then(|d| d.parse::<jiff::civil::Date>().ok()) {
                put("audio.date", Some(MetaValue::Naive(d.to_datetime(jiff::civil::Time::midnight()))));
            }
        }
    }
    let p = file.properties();
    let secs = p.duration().as_millis().div_ceil(1000);
    if secs > 0 {
        r.insert("audio.duration", int(i64::try_from(secs).unwrap_or(i64::MAX)));
    }
    if let Some(b) = p.audio_bitrate().or(p.overall_bitrate()).filter(|b| *b > 0) {
        r.insert("audio.bitrate", int(b));
    }
    if let Some(s) = p.sample_rate().filter(|s| *s > 0) {
        r.insert("audio.samplerate", int(s));
    }
    if let Some(c) = p.channels().filter(|c| *c > 0) {
        r.insert("audio.channels", int(c));
    }
    if let Some(b) = p.bit_depth().filter(|b| *b > 0) {
        r.insert("audio.bitdepth", int(b));
    }
    r.insert("audio.codec", MetaValue::Value(Value::Str(codec(file.file_type()).to_owned())));
    Some(r)
}
