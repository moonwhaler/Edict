use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use super::fields::{Field, FieldKind};
use super::guided::compiled;
use super::{
    CheckCtx, EvalCtx, FieldIssue, Label, NameParts, Scope, Step, StepError, check_template, choice_value, edit_scope,
    yes,
};
use crate::template::Template;
use crate::text;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Position {
    Start,
    #[default]
    End,
}

/// Inserts text (a template) at the start, the end, or a character index.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Insert {
    pub text: String,
    #[serde(default)]
    pub position: Position,
    /// Character index; negative counts from the end. Overrides `position`.
    #[serde(default)]
    pub index: Option<i64>,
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

impl Insert {
    pub(super) const FIELDS: &[Field] = &[
        Field::new("text", FieldKind::Template).required(),
        Field::choice("position", &["end", "start"]),
        Field::new("index", FieldKind::Number { min: i64::MIN, max: i64::MAX }),
        Field::choice("scope", Scope::CHOICES),
    ];
}

impl Step for Insert {
    fn apply(&self, ctx: &EvalCtx<'_>, parts: &mut NameParts) -> Result<(), StepError> {
        let ins = ctx.render(compiled(&self.compiled, || self.text.clone())?, parts)?;
        edit_scope(parts, ctx.item(), self.scope, |t| {
            let at = match (self.index, self.position) {
                (Some(i), _) => i,
                (None, Position::Start) => 0,
                (None, Position::End) => text::grapheme_len(t) as i64,
            };
            let head = text::slice(t, None, Some(at));
            let tail = text::slice(t, Some(at), None);
            // A negative index past the start inserts at the start.
            Ok(format!("{head}{ins}{tail}"))
        })
    }

    fn check(&self, ctx: &CheckCtx<'_>) -> Vec<FieldIssue> {
        check_template("text", &self.text, ctx)
    }

    fn templates(&self) -> Vec<String> {
        vec![self.text.clone()]
    }

    fn summary(&self, label: Label<'_>) -> String {
        match self.index {
            Some(i) => format!("+ “{}” @ {i}", self.text),
            None => format!("+ “{}” · {}", self.text, label("", &choice_value(&self.position))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::run;
    use super::*;

    fn ins(text: &str, position: Position, index: Option<i64>) -> Insert {
        Insert {
            text: text.into(),
            position,
            index,
            scope: Scope::Stem,
            enabled: true,
            when: None,
            group: None,
            compiled: OnceLock::new(),
        }
    }

    #[test]
    fn positions() {
        assert_eq!(run(&ins("x_", Position::Start, None), "/r/ab.txt").unwrap(), "x_ab.txt");
        assert_eq!(run(&ins("_x", Position::End, None), "/r/ab.txt").unwrap(), "ab_x.txt");
        assert_eq!(run(&ins("-", Position::End, Some(1)), "/r/ab.txt").unwrap(), "a-b.txt");
        assert_eq!(run(&ins("-", Position::End, Some(-1)), "/r/abc.txt").unwrap(), "ab-c.txt");
        assert_eq!(run(&ins("{ext|upper} ", Position::Start, None), "/r/a.txt").unwrap(), "TXT a.txt");
    }
}
