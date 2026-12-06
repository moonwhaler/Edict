use serde::{Deserialize, Serialize};

use super::guided::{Place, place_start, space};
use super::{CheckCtx, EvalCtx, FieldIssue, NameParts, Step, StepError, yes};
use crate::counter::{CounterDef, Pad, Style};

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
/// files that match are counted, so the sequence has no gaps.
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
    /// `"batch"`: one sequence; `"folder"`: start again in every folder.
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
        Self {
            start: 1,
            increment: 1,
            digits: Pad::Auto,
            style: Style::Decimal,
            position: Place::Start,
            separator: space(),
            reset: batch(),
            enabled: true,
            when: None,
            group: None,
        }
    }
}

impl Number {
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

    fn check(&self, _ctx: &CheckCtx<'_>) -> Vec<FieldIssue> {
        let mut out = Vec::new();
        if let Err(e) = self.counter_def().reset() {
            out.push(FieldIssue { field: "reset".into(), message: e.message });
        }
        if self.increment == 0 {
            out.push(FieldIssue { field: "increment".into(), message: "the increment can't be 0".into() });
        }
        out
    }
}
