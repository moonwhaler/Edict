use std::cell::RefCell;
use std::io::{self, BufReader, Read, Seek};

use chrono::{Datelike, Timelike};
use edict_engine::metadata::{MetaRecord, MetaValue};
use edict_engine::value::Value;
use nom_exif::{EntryValue, Exif, ExifDateTime, ExifTag, MediaKind, MediaParser, MediaSource, TrackInfoTag};

use crate::READ_CAP;
use crate::source::{Capped, Source};

thread_local! {
    // The parser recycles its buffer; one per worker thread.
    static PARSER: RefCell<MediaParser> = RefCell::new(MediaParser::new());
}

fn open(src: &mut Source) -> Option<MediaSource<Capped<&mut Source>>> {
    src.rewind().ok()?;
    MediaSource::seekable(Capped::new(src, READ_CAP)).ok()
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

/// Most bytes searched for an XMP packet (it sits near the start).
const XMP_CAP: u64 = 4 * 1024 * 1024;

/// The part of an image that can hold XMP and IPTC.
fn embedded(src: &mut Source) -> io::Result<Vec<u8>> {
    let mut magic = [0u8; 2];
    let mut out = Vec::new();
    src.rewind()?;
    let mut r = BufReader::new(Capped::new(src, XMP_CAP));
    r.read_exact(&mut magic)?;
    if magic == [0xFF, 0xD8] {
        // A file that ends early keeps the segments before its end.
        let _ = jpeg_segments(&mut r, &mut out);
    } else {
        out.extend(magic);
        r.read_to_end(&mut out)?;
    }
    Ok(out)
}

/// Collects a JPEG's APP1 (XMP) and APP13 (IPTC) segments, up to its picture
/// data.
fn jpeg_segments(r: &mut BufReader<impl Read + Seek>, out: &mut Vec<u8>) -> io::Result<()> {
    let byte = |r: &mut BufReader<_>| {
        let mut b = [0u8; 1];
        r.read_exact(&mut b).map(|()| b[0])
    };
    while byte(r)? == 0xFF {
        let mut marker = byte(r)?;
        while marker == 0xFF {
            marker = byte(r)?;
        }
        match marker {
            // Start of picture data, end of image.
            0xDA | 0xD9 => break,
            // Markers without a body.
            0x01 | 0xD0..=0xD7 => continue,
            _ => {}
        }
        let len = u16::from_be_bytes([byte(r)?, byte(r)?]).saturating_sub(2);
        if matches!(marker, 0xE1 | 0xED) {
            r.by_ref().take(u64::from(len)).read_to_end(out)?;
        } else {
            r.seek_relative(i64::from(len))?;
        }
    }
    Ok(())
}

/// What an image says about itself in XMP, else in IPTC (title, caption,
/// keywords, rating, creator), and its place: as written in the file, else
/// the nearest city to its GPS position.
pub fn read_xmp(src: &mut Source) -> Option<MetaRecord> {
    let bytes = embedded(src).ok()?;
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

/// EXIF of an image (JPEG, HEIC, PNG, TIFF, CR3, RAF, ...).
pub fn read_exif(src: &mut Source) -> Option<MetaRecord> {
    let ms = open(src)?;
    if ms.kind() != MediaKind::Image {
        return None;
    }
    let iter = PARSER.with(|p| p.borrow_mut().parse_exif(ms)).ok()?;
    let exif: Exif = iter.into();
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
    Some(r)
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
