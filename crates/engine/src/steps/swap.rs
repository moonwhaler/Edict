use serde::{Deserialize, Serialize};

use super::fields::{Field, FieldKind, unset};
use super::guided::dash;
use super::{CheckCtx, EvalCtx, FieldIssue, Label, NameParts, Step, StepError, yes};

/// Which occurrence of the separator to swap around.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum At {
    #[default]
    First,
    Last,
}

/// Swaps the text around a separator: `Artist - Title` becomes
/// `Title - Artist`. Names without the separator stay as they are.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Swap {
    #[serde(default = "dash")]
    pub separator: String,
    #[serde(default)]
    pub at: At,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub when: Option<String>,
    /// The named block of steps this one belongs to; steps next to each
    /// other with the same name form a group in the editor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

impl Default for Swap {
    fn default() -> Self {
        unset()
    }
}

impl Swap {
    pub(super) const FIELDS: &[Field] =
        &[Field::new("separator", FieldKind::Text), Field::choice("at", &["first", "last"])];

    pub fn swap(&self, s: &str) -> String {
        if self.separator.is_empty() {
            return s.to_owned();
        }
        let split = match self.at {
            At::First => s.split_once(self.separator.as_str()),
            At::Last => s.rsplit_once(self.separator.as_str()),
        };
        match split {
            Some((a, b)) => format!("{b}{}{a}", self.separator),
            None => s.to_owned(),
        }
    }
}

impl Step for Swap {
    fn apply(&self, _ctx: &EvalCtx<'_>, parts: &mut NameParts) -> Result<(), StepError> {
        parts.stem = self.swap(&parts.stem);
        Ok(())
    }

    fn check(&self, _ctx: &CheckCtx<'_>) -> Vec<FieldIssue> {
        if self.separator.is_empty() {
            vec![FieldIssue { field: "separator".into(), message: "enter the text to swap around".into() }]
        } else {
            Vec::new()
        }
    }

    fn summary(&self, _label: Label<'_>) -> String {
        format!("A{0}B → B{0}A", self.separator)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swaps_around_the_separator() {
        let s = Swap::default();
        assert_eq!(s.swap("Artist - Title"), "Title - Artist");
        assert_eq!(s.swap("A - B - C"), "B - C - A");
        assert_eq!(Swap { at: At::Last, ..s.clone() }.swap("A - B - C"), "C - A - B");
        assert_eq!(s.swap("no separator"), "no separator");
    }
}
