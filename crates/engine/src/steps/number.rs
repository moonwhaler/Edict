use serde::{Deserialize, Serialize};

use super::fields::{Field, FieldKind, unset};
use super::guided::{Place, SEPARATORS, place_start, space};
use super::{CheckCtx, EvalCtx, FieldIssue, Label, NameParts, Step, StepError, check_reset, choice_value, yes};
use crate::counter::{CounterDef, Pad, Style};
use crate::value::Value;

fn one() -> i64 {
    1
}

fn auto() -> Pad {
    Pad::Auto
}

fn batch() -> String {
    "batch".into()
}

/// Adds a running number before or after the name: `001 holiday.jpg`.
/// Numbers follow `[order]`; companions take none. With `when`, only the
/// files whose original name matches are counted and numbered, so the
/// sequence has no gaps.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Number {
    #[serde(default = "one")]
    pub start: i64,
    #[serde(default = "one")]
    pub increment: i64,
    /// `"auto"` (as many as the largest number needs), or a fixed width.
    #[serde(default = "auto")]
    pub digits: Pad,
    #[serde(default)]
    pub style: Style,
    #[serde(default = "place_start")]
    pub position: Place,
    #[serde(default = "space")]
    pub separator: String,
    /// `"batch"`: one sequence; `"folder"`: start again in every folder; or a
    /// template: start again for every distinct value.
    #[serde(default = "batch")]
    pub reset: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub when: Option<String>,
    /// The named block of steps this one belongs to; steps next to each
    /// other with the same name form a group in the editor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

impl Default for Number {
    fn default() -> Self {
        unset()
    }
}

impl Number {
    pub(super) const FIELDS: &[Field] = &[
        Field::new("start", FieldKind::Number { min: i64::MIN, max: i64::MAX }),
        Field::new("increment", FieldKind::NonZero),
        Field::new("digits", FieldKind::Number { min: 0, max: 64 }).offers(&["auto", "1", "2", "3", "4", "5", "0"]),
        Field::choice("position", Place::CHOICES),
        Field::new("separator", FieldKind::Text).offers(SEPARATORS),
        Field::choice("style", &["decimal", "alpha", "alpha_upper", "roman", "roman_upper"]),
        Field::new("reset", FieldKind::Template).offers(&["batch", "folder"]),
    ];

    /// The counter that numbers this step's files.
    pub fn counter_def(&self) -> CounterDef {
        CounterDef {
            name: None,
            start: self.start,
            step: self.increment,
            pad: self.digits,
            style: self.style,
            reset_on: self.reset.clone(),
        }
    }
}

impl Step for Number {
    fn apply(&self, ctx: &EvalCtx<'_>, parts: &mut NameParts) -> Result<(), StepError> {
        let c =
            ctx.counters.step(ctx.step, ctx.index).ok_or_else(|| StepError::Other("no number for this file".into()))?;
        let text = match (c.value.as_int(), c.width) {
            (Some(i), Some(w)) => format!("{i:0w$}"),
            _ => c.value.to_string(),
        };
        parts.stem = self.position.join(&parts.stem, &text, &self.separator);
        Ok(())
    }

    fn check(&self, ctx: &CheckCtx<'_>) -> Vec<FieldIssue> {
        let mut out = check_reset("reset", &self.reset, ctx);
        if self.increment == 0 {
            out.push(FieldIssue { field: "increment".into(), message: "the increment can't be 0".into() });
        }
        out
    }

    fn templates(&self) -> Vec<String> {
        vec![self.reset.clone()]
    }

    fn summary(&self, label: Label<'_>) -> String {
        let def = self.counter_def();
        let width = match self.digits {
            Pad::Width(w) => w,
            Pad::None | Pad::Auto => 0,
        };
        let show = |n: i64| match def.render(n) {
            Value::Int(i) => format!("{i:0width$}"),
            v => v.to_string(),
        };
        let position = label("position", &choice_value(&self.position));
        format!("{}, {}, … · {position}", show(self.start), show(self.start.saturating_add(self.increment)))
    }
}
