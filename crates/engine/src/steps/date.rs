use serde::{Deserialize, Serialize};

use super::{CheckCtx, EvalCtx, FieldIssue, NameParts, Step, StepError, check_template, yes};
use std::sync::OnceLock;

use super::guided::{
    DateSource, Place, check_date_format, compiled, date_expr, default_date_format, place_start, space,
};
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
        Self {
            source: DateSource::Taken,
            fallback: true,
            format: default_date_format(),
            position: Place::Start,
            separator: space(),
            enabled: true,
            when: None,
            group: None,
            compiled: OnceLock::new(),
        }
    }
}

impl AddDate {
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
}
