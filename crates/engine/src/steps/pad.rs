use serde::{Deserialize, Serialize};

use super::fields::{Field, FieldKind, unset};
use super::{CheckCtx, EvalCtx, FieldIssue, Label, NameParts, Step, StepError, yes};

fn two() -> usize {
    2
}

/// Which numbers in the name to pad.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Which {
    #[default]
    All,
    First,
    Last,
}

/// Zero-pads numbers already in the name so they sort right:
/// `Track 1` becomes `Track 01`. Longer numbers stay as they are.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PadNumbers {
    #[serde(default = "two")]
    pub digits: usize,
    #[serde(default)]
    pub which: Which,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub when: Option<String>,
    /// The named block of steps this one belongs to; steps next to each
    /// other with the same name form a group in the editor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

impl Default for PadNumbers {
    fn default() -> Self {
        unset()
    }
}

impl PadNumbers {
    pub(super) const FIELDS: &[Field] = &[
        Field::new("digits", FieldKind::Number { min: 1, max: 12 }),
        Field::choice("which", &["all", "first", "last"]),
    ];

    pub fn pad(&self, s: &str) -> String {
        // Byte ranges of ASCII digit runs.
        let mut runs = Vec::new();
        let mut start = None;
        for (i, b) in s.bytes().enumerate() {
            match (b.is_ascii_digit(), start) {
                (true, None) => start = Some(i),
                (false, Some(st)) => {
                    runs.push((st, i));
                    start = None;
                }
                _ => {}
            }
        }
        if let Some(st) = start {
            runs.push((st, s.len()));
        }
        let chosen: Vec<(usize, usize)> = match self.which {
            Which::All => runs,
            Which::First => runs.into_iter().take(1).collect(),
            Which::Last => runs.into_iter().last().into_iter().collect(),
        };
        let mut out = String::with_capacity(s.len() + 8);
        let mut at = 0;
        for (a, b) in chosen {
            out.push_str(&s[at..a]);
            let digits = &s[a..b];
            for _ in digits.len()..self.digits {
                out.push('0');
            }
            out.push_str(digits);
            at = b;
        }
        out.push_str(&s[at..]);
        out
    }
}

impl Step for PadNumbers {
    fn apply(&self, _ctx: &EvalCtx<'_>, parts: &mut NameParts) -> Result<(), StepError> {
        parts.stem = self.pad(&parts.stem);
        Ok(())
    }

    fn check(&self, _ctx: &CheckCtx<'_>) -> Vec<FieldIssue> {
        if (1..=12).contains(&self.digits) {
            Vec::new()
        } else {
            vec![FieldIssue { field: "digits".into(), message: "use 1 to 12 digits".into() }]
        }
    }

    fn summary(&self, _label: Label<'_>) -> String {
        format!("1 → {:0w$}", 1, w = self.digits.min(12))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pads_digit_runs() {
        let p = PadNumbers::default();
        assert_eq!(p.pad("Track 1"), "Track 01");
        assert_eq!(p.pad("s1e9 part 123"), "s01e09 part 123");
        assert_eq!(PadNumbers { digits: 3, which: Which::Last, ..p.clone() }.pad("s1e9"), "s1e009");
        assert_eq!(PadNumbers { which: Which::First, ..p.clone() }.pad("1-2"), "01-2");
        assert_eq!(p.pad("no digits"), "no digits");
        assert_eq!(p.pad("Café 7"), "Café 07");
    }
}
