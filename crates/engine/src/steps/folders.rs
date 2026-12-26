use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use super::fields::{Field, FieldKind, unset};
use super::guided::{DateSource, date_expr};
use super::{CheckCtx, EvalCtx, Fault, FieldIssue, Label, NameParts, Step, check_template, choice_value, yes};
use crate::template::{Primary, Template};

/// How files are sorted into folders.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FolderBy {
    /// `2024`
    Year,
    /// `2024-07`
    YearMonth,
    /// `2024/07`
    YearSlashMonth,
    /// `2024-07-15`
    Day,
    /// `2024/2024-07-15`
    #[default]
    YearSlashDay,
    /// `Artist/Album`
    ArtistAlbum,
    /// `Album artist/Album` (the artist when there is no album artist)
    AlbumartistAlbum,
    /// `jpg`
    Extension,
    /// `EOS R6`
    Camera,
    /// `H` for `holiday.jpg`
    FirstLetter,
}

/// The choices that read a date.
const BY_DATE: &[&str] = &["year_slash_day", "day", "year", "year_month", "year_slash_month"];

/// Moves files into folders built from their date, tags or type. The folders
/// replace the ones below the root (or below the destination of a move/copy).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Folders {
    #[serde(default)]
    pub by: FolderBy,
    #[serde(default)]
    pub source: DateSource,
    #[serde(default = "yes")]
    pub fallback: bool,
    /// Folder name used when a value is missing; empty: the row shows a problem.
    #[serde(default)]
    pub missing_folder: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub when: Option<String>,
    /// The named block of steps this one belongs to; steps next to each
    /// other with the same name form a group in the editor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(skip)]
    compiled: OnceLock<Result<Vec<Template>, Fault>>,
}

impl Default for Folders {
    fn default() -> Self {
        unset()
    }
}

impl Folders {
    pub(super) const FIELDS: &[Field] = &[
        Field::choice(
            "by",
            &[
                "year_slash_day",
                "day",
                "year",
                "year_month",
                "year_slash_month",
                "artist_album",
                "albumartist_album",
                "extension",
                "camera",
                "first_letter",
            ],
        ),
        Field::choice("source", DateSource::CHOICES).only_if(&[("by", BY_DATE)]),
        Field::new("fallback", FieldKind::Switch).only_if(&[("by", BY_DATE), ("source", DateSource::WITH_FALLBACK)]),
        Field::new("missing_folder", FieldKind::Text),
    ];

    /// One template per folder level.
    pub fn segments(&self) -> Vec<String> {
        let d = date_expr(self.source, self.fallback);
        let date = |f: &str| format!("{{{d}:{f}}}");
        match self.by {
            FolderBy::Year => vec![date("%Y")],
            FolderBy::YearMonth => vec![date("%Y-%m")],
            FolderBy::YearSlashMonth => vec![date("%Y"), date("%m")],
            FolderBy::Day => vec![date("%Y-%m-%d")],
            FolderBy::YearSlashDay => vec![date("%Y"), date("%Y-%m-%d")],
            FolderBy::ArtistAlbum => vec!["{audio.artist}".into(), "{audio.album}".into()],
            FolderBy::AlbumartistAlbum => vec!["{audio.albumartist ?? audio.artist}".into(), "{audio.album}".into()],
            FolderBy::Extension => vec!["{ext|lower}".into()],
            FolderBy::Camera => vec!["{exif.model}".into()],
            FolderBy::FirstLetter => vec!["{stem[0..1]|upper}".into()],
        }
    }

    fn templates_compiled(&self) -> Result<&Vec<Template>, Fault> {
        self.compiled
            .get_or_init(|| {
                self.segments().iter().map(|s| Template::parse(s).map_err(|e| e.fault)).collect::<Result<_, _>>()
            })
            .as_ref()
            .map_err(Fault::clone)
    }
}

/// The value a folder is named after.
fn value_of(folder: &Template) -> String {
    match folder.references().into_iter().next().map(|r| r.primary) {
        Some(Primary::Token(name)) => name,
        _ => folder.source.clone(),
    }
}

impl Step for Folders {
    fn apply(&self, ctx: &EvalCtx<'_>, parts: &mut NameParts) -> Result<(), Fault> {
        let fallback = self.missing_folder.trim();
        let mut dir = Vec::new();
        for t in self.templates_compiled()? {
            let seg = match ctx.render(t, parts) {
                Ok(s) if !s.trim().is_empty() => s.trim().to_owned(),
                Ok(_) | Err(Fault::Missing(_)) if !fallback.is_empty() => fallback.to_owned(),
                Ok(_) => return Err(Fault::Missing(value_of(t))),
                Err(e) => return Err(e),
            };
            dir.push(seg);
        }
        parts.dir = dir;
        Ok(())
    }

    fn check(&self, ctx: &CheckCtx<'_>) -> Vec<FieldIssue> {
        let mut out: Vec<FieldIssue> = self.segments().iter().flat_map(|s| check_template("by", s, ctx)).collect();
        if self.missing_folder.contains(['/', '\\']) {
            out.push(FieldIssue::new("missing_folder", Fault::SlashInFolder));
        }
        out
    }

    fn templates(&self) -> Vec<String> {
        self.segments()
    }

    fn summary(&self, label: Label<'_>) -> String {
        label("by", &choice_value(&self.by))
    }
}
