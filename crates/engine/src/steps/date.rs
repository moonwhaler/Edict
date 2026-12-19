use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use super::fields::{Field, FieldKind, unset};
use super::guided::{
    DATE_FORMATS, DateSource, Place, SEPARATORS, check_date_format, compiled, date_expr, default_date_format,
    format_example, place_start, space,
};
use super::{CheckCtx, EvalCtx, FieldIssue, Label, NameParts, Step, StepError, check_template, choice_value, yes};
use crate::template::Template;

/// Adds a date to the name: when the photo was taken, or the file's
/// modified or created time, in a chosen format.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddDate {
    #[serde(default)]
    pub source: DateSource,
    /// Use the file's modified time when the preferred date is missing.
    #[serde(default = "yes")]
    pub fallback: bool,
    #[serde(default = "default_date_format")]
    pub format: String,
    #[serde(default = "place_start")]
    pub position: Place,
    #[serde(default = "space")]
    pub separator: String,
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

impl Default for AddDate {
    fn default() -> Self {
        unset()
    }
}

impl AddDate {
    pub(super) const FIELDS: &[Field] = &[
        Field::choice("source", DateSource::CHOICES),
        Field::new("fallback", FieldKind::Switch).only_if(&[("source", DateSource::WITH_FALLBACK)]),
        Field::new("format", FieldKind::DateFormat).offers(DATE_FORMATS),
        Field::choice("position", Place::CHOICES),
        Field::new("separator", FieldKind::Text).offers(SEPARATORS),
    ];

    fn source_template(&self) -> String {
        format!("{{{}:{}}}", date_expr(self.source, self.fallback), self.format.trim())
    }
}

impl Step for AddDate {
    fn apply(&self, ctx: &EvalCtx<'_>, parts: &mut NameParts) -> Result<(), StepError> {
        let t = compiled(&self.compiled, || self.source_template())?;
        let date = ctx.render(t, parts)?;
        parts.stem = self.position.join(&parts.stem, &date, &self.separator);
        Ok(())
    }

    fn check(&self, ctx: &CheckCtx<'_>) -> Vec<FieldIssue> {
        let out = check_date_format("format", &self.format);
        if !out.is_empty() {
            return out;
        }
        check_template("format", &self.source_template(), ctx)
    }

    fn templates(&self) -> Vec<String> {
        vec![self.source_template()]
    }

    fn summary(&self, label: Label<'_>) -> String {
        format!("{} · {}", label("source", &choice_value(&self.source)), format_example(&self.format))
    }
}
