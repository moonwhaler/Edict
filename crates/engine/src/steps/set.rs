use serde::{Deserialize, Serialize};

use super::{CheckCtx, EvalCtx, FieldIssue, NameParts, Step, StepError, check_template, yes};
use std::sync::OnceLock;

use super::guided::compiled;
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
        Self { text: String::new(), enabled: true, when: None, group: None, compiled: OnceLock::new() }
    }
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
}
