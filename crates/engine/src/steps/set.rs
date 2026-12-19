use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use super::fields::{Field, FieldKind, unset};
use super::guided::compiled;
use super::{CheckCtx, EvalCtx, FieldIssue, Label, NameParts, Step, StepError, check_template, yes};
use crate::template::Template;

/// Replaces the whole name (not the extension) with the given text. Values
/// like `{n}` or `{modified}` work here too, but plain text is enough.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetName {
    #[serde(default)]
    pub text: String,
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

impl Default for SetName {
    fn default() -> Self {
        unset()
    }
}

impl SetName {
    pub(super) const FIELDS: &[Field] = &[Field::new("text", FieldKind::Template)];
}

impl Step for SetName {
    fn apply(&self, ctx: &EvalCtx<'_>, parts: &mut NameParts) -> Result<(), StepError> {
        let t = compiled(&self.compiled, || self.text.clone())?;
        parts.stem = ctx.render(t, parts)?;
        Ok(())
    }

    fn check(&self, ctx: &CheckCtx<'_>) -> Vec<FieldIssue> {
        check_template("text", &self.text, ctx)
    }

    fn templates(&self) -> Vec<String> {
        vec![self.text.clone()]
    }

    fn summary(&self, _label: Label<'_>) -> String {
        format!("“{}”", self.text)
    }
}
