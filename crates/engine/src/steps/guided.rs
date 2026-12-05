//! Shared pieces of the guided steps (number, date, info, folders, ...):
//! plain settings for novices, compiled to templates internally. User text
//! (separators, fallback text) is never spliced into a template source; only
//! token expressions from fixed tables and validated date formats are.

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use super::{FieldIssue, StepError};
use crate::template::Template;

/// Where a guided step puts its text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    Start,
    #[default]
    End,
    /// The text becomes the whole name.
    Replace,
}

impl Place {
    /// Joins `text` with `stem`; the separator only appears between two
    /// non-empty parts.
    pub fn join(self, stem: &str, text: &str, sep: &str) -> String {
        match self {
            Place::Replace => text.to_owned(),
            _ if stem.is_empty() => text.to_owned(),
            _ if text.is_empty() => stem.to_owned(),
            Place::Start => format!("{text}{sep}{stem}"),
            Place::End => format!("{stem}{sep}{text}"),
        }
    }
}

pub(crate) fn place_start() -> Place {
    Place::Start
}

pub(crate) fn space() -> String {
    " ".into()
}

pub(crate) fn dash() -> String {
    " - ".into()
}

/// Which date a date-based step uses.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DateSource {
    /// When the photo or video was taken (EXIF / track header), or the
    /// release date of a song.
    #[default]
    Taken,
    Modified,
    Created,
}

/// The token expression for a date source; with `fallback` the file's
/// modification time stands in when the preferred date is missing.
pub fn date_expr(source: DateSource, fallback: bool) -> &'static str {
    match (source, fallback) {
        (DateSource::Taken, true) => "media.date ?? modified",
        (DateSource::Taken, false) => "media.date",
        (DateSource::Modified, _) => "modified",
        (DateSource::Created, true) => "created ?? modified",
        (DateSource::Created, false) => "created",
    }
}

pub(crate) fn default_date_format() -> String {
    crate::value::DEFAULT_DATE_FORMAT.into()
}

/// A date format must be a strftime pattern that renders (tried on a fixed
/// date) and can't end the template it is placed in.
pub fn check_date_format(field: &str, fmt: &str) -> Vec<FieldIssue> {
    let issue = |message: &str| vec![FieldIssue { field: field.to_owned(), message: message.to_owned() }];
    let fmt = fmt.trim();
    if fmt.contains('{') || fmt.contains('}') {
        return issue("a date format can't contain { or }");
    }
    if !fmt.contains('%') {
        return issue("a date format needs at least one %-code, e.g. %Y-%m-%d");
    }
    let sample = jiff::civil::date(2024, 7, 15).at(14, 30, 5, 0).in_tz("UTC");
    match sample.map(|z| jiff::fmt::strtime::format(fmt.as_bytes(), &z)) {
        Ok(Ok(_)) => Vec::new(),
        Ok(Err(e)) => issue(&format!("invalid date format: {e}")),
        Err(e) => issue(&e.to_string()),
    }
}

/// Parses a generated template once.
pub(crate) fn compiled(
    cell: &OnceLock<Result<Template, String>>,
    src: impl FnOnce() -> String,
) -> Result<&Template, StepError> {
    cell.get_or_init(|| Template::parse(&src()).map_err(|e| e.message))
        .as_ref()
        .map_err(|e| StepError::Other(e.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_places_the_separator_only_between_parts() {
        assert_eq!(Place::Start.join("a", "1", " - "), "1 - a");
        assert_eq!(Place::End.join("a", "1", " "), "a 1");
        assert_eq!(Place::Replace.join("a", "1", " "), "1");
        assert_eq!(Place::End.join("", "1", " "), "1");
        assert_eq!(Place::Start.join("a", "", " "), "a");
    }

    #[test]
    fn date_formats_are_checked() {
        assert!(check_date_format("f", "%Y-%m-%d %H.%M.%S").is_empty());
        assert_eq!(check_date_format("f", "%Y}").len(), 1);
        assert_eq!(check_date_format("f", "YYYY").len(), 1);
        assert_eq!(check_date_format("f", "%Y%").len(), 1);
    }
}
