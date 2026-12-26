use serde::{Deserialize, Serialize};

use super::fields::{Field, FieldKind, unset};
use super::{CheckCtx, EvalCtx, Fault, FieldIssue, Label, NameParts, Step, yes};
use crate::text;

fn sixty_four() -> usize {
    64
}

/// Cuts long names to at most `max` characters (the extension is not
/// counted and never cut), preferably at a word boundary.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Shorten {
    #[serde(default = "sixty_four")]
    pub max: usize,
    #[serde(default = "yes")]
    pub at_word: bool,
    /// End a shortened name with "…".
    #[serde(default)]
    pub ellipsis: bool,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub when: Option<String>,
    /// The named block of steps this one belongs to; steps next to each
    /// other with the same name form a group in the editor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

impl Default for Shorten {
    fn default() -> Self {
        unset()
    }
}

fn trim_end(s: &str) -> &str {
    s.trim_end_matches(|c: char| c.is_whitespace() || "-_.,;:".contains(c))
}

/// Whether `c` separates words: `my_long_name` has three.
fn between_words(c: char) -> bool {
    c.is_whitespace() || matches!(c, '-' | '_' | '.')
}

impl Shorten {
    pub(super) const FIELDS: &[Field] = &[
        Field::new("max", FieldKind::Number { min: 1, max: i64::MAX }),
        Field::new("at_word", FieldKind::Switch),
        Field::new("ellipsis", FieldKind::Switch),
    ];

    pub fn shorten(&self, s: &str) -> String {
        if self.max == 0 || text::grapheme_len(s) <= self.max {
            return s.to_owned();
        }
        let keep = if self.ellipsis { self.max - 1 } else { self.max };
        let hard = text::slice(s, None, Some(keep as i64));
        let mut cut: &str = &hard;
        if self.at_word {
            let next = text::slice(s, Some(keep as i64), Some(keep as i64 + 1));
            if !next.starts_with(between_words)
                && let Some(p) = hard.rfind(between_words)
                && !trim_end(&hard[..p]).is_empty()
            {
                cut = &hard[..p];
            }
        }
        let trimmed = trim_end(cut);
        let mut out = if trimmed.is_empty() { hard.clone() } else { trimmed.to_owned() };
        if self.ellipsis {
            out.push('…');
        }
        out
    }
}

impl Step for Shorten {
    fn apply(&self, _ctx: &EvalCtx<'_>, parts: &mut NameParts) -> Result<(), Fault> {
        parts.stem = self.shorten(&parts.stem);
        Ok(())
    }

    fn check(&self, _ctx: &CheckCtx<'_>) -> Vec<FieldIssue> {
        if self.max == 0 { vec![FieldIssue::new("max", Fault::LengthZero)] } else { Vec::new() }
    }

    fn summary(&self, _label: Label<'_>) -> String {
        format!("≤ {}", self.max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_at_words_and_counts_graphemes() {
        let s = Shorten { max: 12, ..Shorten::default() };
        assert_eq!(s.shorten("short"), "short");
        assert_eq!(s.shorten("The quick brown fox"), "The quick");
        assert_eq!(Shorten { at_word: false, ..s.clone() }.shorten("The quick brown fox"), "The quick br");
        assert_eq!(Shorten { ellipsis: true, ..s.clone() }.shorten("The quick brown fox"), "The quick…");
        assert_eq!(s.shorten("Abcdefghijklmnop"), "Abcdefghijkl");
        assert_eq!(
            Shorten { max: 3, ..s.clone() }.shorten("e\u{301}e\u{301}e\u{301}e\u{301}"),
            "e\u{301}e\u{301}e\u{301}"
        );
        assert_eq!(s.shorten("Hello world - again"), "Hello world");
        assert_eq!(s.shorten("my_long_holiday_name"), "my_long");
        assert_eq!(s.shorten("my.long.name.of.a.trip"), "my.long.name");
    }
}
