use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use super::fields::{Field, FieldKind, unset};
use super::guided::{Place, SEPARATORS, compiled, dash};
use super::{CheckCtx, EvalCtx, FieldIssue, Label, NameParts, Step, StepError, check_template, yes};
use crate::template::Template;

/// The values the info step offers, with the template each one reads.
pub const INFO_FIELDS: &[(&str, &str)] = &[
    ("artist", "{audio.artist}"),
    ("albumartist", "{audio.albumartist ?? audio.artist}"),
    ("title", "{audio.title}"),
    ("album", "{audio.album}"),
    ("track", "{audio.track:02}"),
    ("disc", "{audio.disc}"),
    ("year", "{audio.year}"),
    ("genre", "{audio.genre}"),
    ("composer", "{audio.composer}"),
    ("camera_make", "{exif.make}"),
    ("camera_model", "{exif.model}"),
    ("lens", "{exif.lens}"),
    ("iso", "ISO {exif.iso}"),
    ("resolution", "{media.width}x{media.height}"),
    ("parent", "{parent}"),
    ("original_name", "{orig.stem}"),
];

/// What happens when a file has no value for the chosen field.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IfMissing {
    /// The row shows a problem and can't be renamed.
    #[default]
    Problem,
    /// The step leaves the name as it is.
    Skip,
    /// `missing_text` is used instead.
    Text,
}

const FIELD_KEYS: [&str; INFO_FIELDS.len()] = {
    let mut keys = [""; INFO_FIELDS.len()];
    let mut i = 0;
    while i < keys.len() {
        keys[i] = INFO_FIELDS[i].0;
        i += 1;
    }
    keys
};

fn artist() -> String {
    "artist".into()
}

/// Adds a value from the file (a tag, camera data, the folder) to the name.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Info {
    #[serde(default = "artist")]
    pub field: String,
    #[serde(default)]
    pub position: Place,
    #[serde(default = "dash")]
    pub separator: String,
    #[serde(default)]
    pub if_missing: IfMissing,
    #[serde(default)]
    pub missing_text: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub when: Option<String>,
    /// The named block of steps this one belongs to; steps next to each
    /// other with the same name form a group in the editor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(skip)]
    compiled: OnceLock<Result<Template, String>>,
}

impl Default for Info {
    fn default() -> Self {
        unset()
    }
}

impl Info {
    pub(super) const FIELDS: &[Field] = &[
        Field::choice("field", &FIELD_KEYS),
        Field::choice("position", Place::CHOICES),
        Field::new("separator", FieldKind::Text).offers(SEPARATORS),
        Field::choice("if_missing", &["problem", "skip", "text"]),
        Field::new("missing_text", FieldKind::Text).only_if(&[("if_missing", &["text"])]),
    ];

    fn source(&self) -> Option<&'static str> {
        INFO_FIELDS.iter().find(|(k, _)| *k == self.field).map(|(_, t)| *t)
    }
}

impl Step for Info {
    fn apply(&self, ctx: &EvalCtx<'_>, parts: &mut NameParts) -> Result<(), StepError> {
        let src = self.source().ok_or_else(|| StepError::Other(format!("unknown field \"{}\"", self.field)))?;
        let t = compiled(&self.compiled, || src.to_owned())?;
        let value = match ctx.render(t, parts) {
            Ok(v) if !v.trim().is_empty() => v,
            Ok(_) | Err(StepError::Missing(_)) => match self.if_missing {
                IfMissing::Problem => return Err(StepError::Missing(self.field.clone())),
                IfMissing::Skip => return Ok(()),
                IfMissing::Text => self.missing_text.clone(),
            },
            Err(e) => return Err(e),
        };
        parts.stem = self.position.join(&parts.stem, &value, &self.separator);
        Ok(())
    }

    fn check(&self, ctx: &CheckCtx<'_>) -> Vec<FieldIssue> {
        match self.source() {
            None => vec![FieldIssue { field: "field".into(), message: format!("unknown field \"{}\"", self.field) }],
            Some(src) => check_template("field", src, ctx),
        }
    }

    fn templates(&self) -> Vec<String> {
        self.source().map(str::to_owned).into_iter().collect()
    }

    fn summary(&self, label: Label<'_>) -> String {
        format!("+ {}", label("field", &self.field))
    }
}
