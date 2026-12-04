//! Typed values produced by tokens, parameters, counters and filters.

use std::fmt;

/// A value. Typing drives formatting: `{track:02}` pads numbers,
/// `{modified:%Y-%m-%d}` formats dates.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Str(String),
    Int(i64),
    Float(f64),
    DateTime(jiff::ZonedDateTime),
    /// The source has no value (no tag, no EXIF date, ...). Without a `??`
    /// fallback this blocks the row; it never becomes an empty string silently.
    Missing,
}

/// Kind of a value, for documentation and static checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueKind {
    Str,
    Int,
    Float,
    DateTime,
}

impl ValueKind {
    pub fn name(self) -> &'static str {
        match self {
            ValueKind::Str => "text",
            ValueKind::Int => "number",
            ValueKind::Float => "decimal",
            ValueKind::DateTime => "date/time",
        }
    }
}

/// Default rendering of dates when the template gives no format.
pub const DEFAULT_DATE_FORMAT: &str = "%Y-%m-%d";

impl Value {
    pub fn is_missing(&self) -> bool {
        matches!(self, Value::Missing)
    }

    /// An integer view: ints, integral floats and numeric strings.
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            Value::Float(f) if f.fract() == 0.0 && f.abs() < 9.0e15 => Some(*f as i64),
            Value::Str(s) => s.trim().parse().ok(),
            _ => None,
        }
    }

    pub fn from_system_time(t: std::time::SystemTime, tz: &jiff::tz::TimeZone) -> Value {
        match jiff::Timestamp::try_from(t) {
            Ok(ts) => Value::DateTime(ts.to_zoned_datetime(tz.clone())),
            Err(_) => Value::Missing,
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Str(s) => f.write_str(s),
            Value::Int(i) => write!(f, "{i}"),
            Value::Float(x) if x.fract() == 0.0 && x.abs() < 9.0e15 => write!(f, "{}", *x as i64),
            Value::Float(x) => write!(f, "{x}"),
            Value::DateTime(z) => write!(f, "{}", z.strftime(DEFAULT_DATE_FORMAT)),
            Value::Missing => Ok(()),
        }
    }
}
