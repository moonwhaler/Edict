use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use super::fields::{Field, FieldKind};
use super::guided::compiled;
use super::{CheckCtx, EvalCtx, FieldIssue, Label, NameParts, Scope, Step, StepError, check_template, edit_scope, yes};
use crate::template::Template;

/// Builds a name from a template, e.g. `{artist} - {track:02} {title}`.
/// With `scope = "path"`, `/` creates folders: `{artist}/{album}/{track:02} {title}`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TemplateStep {
    pub pattern: String,
    #[serde(default)]
    pub scope: Scope,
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

impl TemplateStep {
    pub(super) const FIELDS: &[Field] =
        &[Field::new("pattern", FieldKind::Template).required(), Field::choice("scope", Scope::CHOICES)];

    pub fn new(pattern: impl Into<String>, scope: Scope) -> Self {
        Self { pattern: pattern.into(), scope, enabled: true, when: None, group: None, compiled: OnceLock::new() }
    }

    fn template(&self) -> Result<&Template, StepError> {
        compiled(&self.compiled, || self.pattern.clone())
    }
}

impl Step for TemplateStep {
    fn apply(&self, ctx: &EvalCtx<'_>, parts: &mut NameParts) -> Result<(), StepError> {
        let t = self.template()?;
        let rendered = ctx.render(t, parts)?;
        edit_scope(parts, ctx.item(), self.scope, |_| Ok(rendered))
    }

    fn check(&self, ctx: &CheckCtx<'_>) -> Vec<FieldIssue> {
        let mut out = check_template("pattern", &self.pattern, ctx);
        if self.scope != Scope::Path
            && out.is_empty()
            && self
                .template()
                .is_ok_and(|t| t.parts.iter().any(|p| matches!(p, crate::template::Part::Lit(l) if l.contains('/'))))
        {
            out.push(FieldIssue {
                field: "pattern".into(),
                message: "\"/\" only creates folders with scope = \"path\"".into(),
            });
        }
        out
    }

    fn templates(&self) -> Vec<String> {
        vec![self.pattern.clone()]
    }

    fn summary(&self, _label: Label<'_>) -> String {
        self.pattern.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{ctx, run};
    use super::*;

    #[test]
    fn stem_scope_keeps_extension() {
        let s = TemplateStep::new("{stem|upper} ({ext})", Scope::Stem);
        assert_eq!(run(&s, "/r/song.flac").unwrap(), "SONG (flac).flac");
    }

    #[test]
    fn path_scope_creates_folders_but_token_slashes_do_not() {
        let s = TemplateStep::new("{'AC/DC'}/{stem}", Scope::Path);
        assert_eq!(run(&s, "/r/x.mp3").unwrap(), "AC_DC/x.mp3");
    }

    #[test]
    fn missing_value_is_an_error() {
        let s = TemplateStep::new("{size}", Scope::Stem);
        assert!(matches!(run(&s, "/r/does-not-exist.txt"), Err(StepError::Missing(n)) if n == "size"));
    }

    #[test]
    fn checks_references() {
        let s = TemplateStep::new("{artst} {$year} {n.disc} {stem|bogus}", Scope::Stem);
        let msgs: Vec<String> = s.check(&ctx()).into_iter().map(|i| i.message).collect();
        assert_eq!(msgs.len(), 4, "{msgs:?}");
        assert!(msgs[0].starts_with("unknown token \"artst\""));
        let s = TemplateStep::new("a/b", Scope::Stem);
        assert_eq!(s.check(&ctx()).len(), 1);
    }
}
