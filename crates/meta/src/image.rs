use std::cell::RefCell;
use std::io::{Cursor, Read, Seek};

use chrono::{Datelike, Timelike};
use edict_engine::metadata::{MetaRecord, MetaValue};
use edict_engine::value::Value;
use nom_exif::{EntryValue, Exif, ExifDateTime, ExifTag, MediaKind, MediaParser, MediaSource, TrackInfoTag};

use crate::source::Source;
use crate::{READ_CAP, picture};

thread_local! {
    // The parser recycles its buffer; one per worker thread.
    static PARSER: RefCell<MediaParser> = RefCell::new(MediaParser::new());
}

/// Hands a file to the parser.
fn open<'a, 'b>(src: &'a mut Source<'b>) -> Option<MediaSource<&'a mut Source<'b>>> {
    src.restart(READ_CAP);
    MediaSource::seekable(src).ok()
}

fn naive(dt: &chrono::NaiveDateTime) -> Option<jiff::civil::DateTime> {
    jiff::civil::DateTime::new(
        i16::try_from(dt.year()).ok()?,
        dt.month() as i8,
        dt.day() as i8,
        dt.hour() as i8,
        dt.minute() as i8,
        dt.second() as i8,
        0,
    )
    .ok()
}

fn aware(dt: &chrono::DateTime<chrono::FixedOffset>) -> Option<Value> {
    let ts = jiff::Timestamp::new(dt.timestamp(), 0).ok()?;
    let offset = jiff::tz::Offset::from_seconds(dt.offset().local_minus_utc()).ok()?;
    Some(Value::DateTime(ts.to_zoned_datetime(jiff::tz::TimeZone::fixed(offset))))
}

fn date_value(v: &EntryValue) -> Option<MetaValue> {
    match v.as_datetime()? {
        ExifDateTime::Aware(dt) => aware(&dt).map(MetaValue::Value),
        ExifDateTime::Naive(dt) => naive(&dt).map(MetaValue::Naive),
    }
}

fn text(v: &EntryValue) -> Option<MetaValue> {
    let s = v.as_str()?.trim().trim_end_matches('\0').trim();
    (!s.is_empty()).then(|| MetaValue::Value(Value::Str(s.to_owned())))
}

fn int(v: &EntryValue) -> Option<MetaValue> {
    v.try_as_integer().map(|i| MetaValue::Value(Value::Int(i)))
}

fn float(v: &EntryValue) -> Option<MetaValue> {
    v.try_as_float().filter(|f| f.is_finite()).map(|f| MetaValue::Value(Value::Float((f * 100.0).round() / 100.0)))
}

fn exposure(v: &EntryValue) -> Option<MetaValue> {
    let r = v.as_urational()?;
    let (n, d) = (r.numerator(), r.denominator());
    if n == 0 || d == 0 {
        return None;
    }
    let s = if n >= d {
        let secs = f64::from(n) / f64::from(d);
        if secs.fract() == 0.0 { format!("{secs}") } else { format!("{secs:.1}") }
    } else {
        format!("1/{}", (f64::from(d) / f64::from(n)).round())
    };
    Some(MetaValue::Value(Value::Str(s)))
}

/// Most bytes searched for an XMP packet in files whose layout isn't walked
/// (it sits near the start).
const XMP_CAP: usize = 4 * 1024 * 1024;

/// The part of an image that can hold XMP and IPTC. Picture data is left out:
/// a packet in there belongs to another picture.
fn embedded(src: &mut Source) -> Option<Vec<u8>> {
    src.restart(READ_CAP);
    if let Some(described) = picture::without_pixels(src) {
        return Some(described);
    }
    if src.read_at(0, 2)? != [0xFF, 0xD8] {
        return src.read_at(0, XMP_CAP);
    }
    let mut out = Vec::new();
    for s in picture::jpeg_segments(src) {
        if matches!(s.marker, 0xE1 | 0xED) {
            out.extend(src.read_at(s.at, s.len)?);
        }
    }
    Some(out)
}

/// What an image says about itself in XMP, else in IPTC (title, caption,
/// keywords, rating, creator), and its place: as written in the file, else
/// the nearest city to its GPS position.
pub fn read_xmp(src: &mut Source) -> Option<MetaRecord> {
    let bytes = embedded(src)?;
    let mut r = MetaRecord::new();
    let mut xmp = crate::xmp::packet(&bytes).map(crate::xmp::parse).unwrap_or_default();
    // Older IPTC records fill in what XMP doesn't say.
    let iptc = crate::iptc::parse(&bytes);
    xmp.title = xmp.title.or(iptc.title);
    xmp.description = xmp.description.or(iptc.description);
    xmp.creator = xmp.creator.or(iptc.creator);
    xmp.city = xmp.city.or(iptc.city);
    xmp.region = xmp.region.or(iptc.region);
    xmp.country = xmp.country.or(iptc.country);
    if xmp.keywords.is_empty() {
        xmp.keywords = iptc.keywords;
    }
    let mut put = |k: &'static str, v: Option<String>| {
        if let Some(v) = v.filter(|v| !v.trim().is_empty()) {
            r.insert(k, MetaValue::Value(Value::Str(v)));
        }
    };
    put("xmp.title", xmp.title);
    put("xmp.description", xmp.description);
    put("xmp.creator", xmp.creator);
    put("xmp.keywords", (!xmp.keywords.is_empty()).then(|| xmp.keywords.join(", ")));
    put("place.city", xmp.city);
    put("place.region", xmp.region);
    put("place.country", xmp.country);
    if let Some(rating) = xmp.rating {
        r.insert("xmp.rating", MetaValue::Value(Value::Int(rating)));
    }
    // No place written into the file: name it from the position.
    if !r.contains_key("place.city")
        && let Some(exif) = read_exif(src)
        && let (Some(MetaValue::Value(Value::Float(lat))), Some(MetaValue::Value(Value::Float(lon)))) =
            (exif.get("exif.gps.lat"), exif.get("exif.gps.lon"))
        && let Some(place) = crate::place::nearest(*lat, *lon)
    {
        let mut put = |k: &'static str, v: &str| {
            if !v.is_empty() && !r.contains_key(k) {
                r.insert(k, MetaValue::Value(Value::Str(v.to_owned())));
            }
        };
        put("place.city", place.city);
        put("place.region", place.region);
        put("place.country", place.country);
    }
    Some(r)
}

fn parse_exif<R: Read + Seek>(ms: MediaSource<R>) -> Option<Exif> {
    if ms.kind() != MediaKind::Image {
        return None;
    }
    Some(PARSER.with(|p| p.borrow_mut().parse_exif(ms)).ok()?.into())
}

/// EXIF of an image (JPEG, HEIC, PNG, TIFF, CR3, RAF, ...), and its size also
/// where EXIF doesn't state it.
pub fn read_exif(src: &mut Source) -> Option<MetaRecord> {
    src.restart(READ_CAP);
    let exif = match picture::without_pixels(src) {
        Some(described) => MediaSource::seekable(Cursor::new(described)).ok().and_then(parse_exif),
        None => open(src).and_then(parse_exif),
    };
    let mut r = exif.map(|e| exif_values(&e)).unwrap_or_default();
    if !(r.contains_key("exif.width") && r.contains_key("exif.height")) {
        src.restart(READ_CAP);
        if let Some((width @ 1.., height @ 1..)) = picture::size(src) {
            r.insert("exif.width", MetaValue::Value(Value::Int(width.into())));
            r.insert("exif.height", MetaValue::Value(Value::Int(height.into())));
        }
    }
    Some(r)
}

fn exif_values(exif: &Exif) -> MetaRecord {
    let mut r = MetaRecord::new();
    let mut put = |k: &'static str, v: Option<MetaValue>| {
        if let Some(v) = v {
            r.insert(k, v);
        }
    };
    let get = |t: ExifTag| exif.get(t);
    put("exif.date", get(ExifTag::DateTimeOriginal).or(get(ExifTag::CreateDate)).and_then(date_value));
    put("exif.make", get(ExifTag::Make).and_then(text));
    put("exif.model", get(ExifTag::Model).and_then(text));
    put("exif.lens", get(ExifTag::LensModel).and_then(text));
    put("exif.iso", get(ExifTag::ISOSpeedRatings).and_then(int));
    put("exif.fnumber", get(ExifTag::FNumber).and_then(float));
    put("exif.exposure", get(ExifTag::ExposureTime).and_then(exposure));
    put("exif.focal", get(ExifTag::FocalLength).and_then(float));
    put("exif.width", get(ExifTag::ExifImageWidth).or(get(ExifTag::ImageWidth)).and_then(int));
    put("exif.height", get(ExifTag::ExifImageHeight).or(get(ExifTag::ImageHeight)).and_then(int));
    put("exif.orientation", get(ExifTag::Orientation).and_then(int));
    if let Some(gps) = exif.gps_info() {
        let f = |x: Option<f64>| {
            x.filter(|v| v.is_finite()).map(|v| MetaValue::Value(Value::Float((v * 1e6).round() / 1e6)))
        };
        put("exif.gps.lat", f(gps.latitude_decimal()));
        put("exif.gps.lon", f(gps.longitude_decimal()));
    }
    r
}

/// When a video was recorded. Container headers store UTC, and zero when the
/// time is unknown (1904 or 1970, depending on the writer), so a header date
/// up to 1970 is no date.
fn recorded(v: &EntryValue, own_offset: bool) -> Option<MetaValue> {
    match v.as_datetime()? {
        ExifDateTime::Aware(dt) if !own_offset && dt.offset().local_minus_utc() == 0 => {
            jiff::Timestamp::new(dt.timestamp(), 0).ok().filter(|ts| ts.as_second() > 0).map(MetaValue::Instant)
        }
        _ => date_value(v),
    }
}

/// Track data of a video (MP4, MOV, MKV, WebM, ...). `own_offset`: the
/// recording date carries the recorder's UTC offset, even if that is zero.
pub fn read_track(src: &mut Source, own_offset: bool) -> Option<MetaRecord> {
    let ms = open(src)?;
    if ms.kind() != MediaKind::Track {
        return None;
    }
    let info = PARSER.with(|p| p.borrow_mut().parse_track(ms)).ok()?;
    let mut r = MetaRecord::new();
    let mut put = |k: &'static str, v: Option<MetaValue>| {
        if let Some(v) = v {
            r.insert(k, v);
        }
    };
    put("video.date", info.get(TrackInfoTag::CreateDate).and_then(|v| recorded(v, own_offset)));
    put(
        "video.duration",
        info.get(TrackInfoTag::DurationMs)
            .and_then(EntryValue::try_as_integer)
            .filter(|ms| *ms > 0)
            .map(|ms| MetaValue::Value(Value::Int((ms + 999) / 1000))),
    );
    put("video.width", info.get(TrackInfoTag::Width).and_then(int));
    put("video.height", info.get(TrackInfoTag::Height).and_then(int));
    put("video.make", info.get(TrackInfoTag::Make).and_then(text));
    put("video.model", info.get(TrackInfoTag::Model).and_then(text));
    Some(r)
}
