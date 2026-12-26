use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;

use super::fields::{Field, FieldKind, unset};
use super::{EvalCtx, Fault, Label, NameParts, Scope, Step, edit_scope, yes};
use crate::text;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CharClass {
    Digits,
    Letters,
    Whitespace,
    Punctuation,
    NonAscii,
}

impl CharClass {
    /// Whether a character as people see it is of this class. Accents and vowel
    /// signs that Unicode writes as characters of their own go with their letter.
    fn matches(self, grapheme: &str) -> bool {
        let Some(c) = grapheme.chars().next() else { return false };
        match self {
            CharClass::Digits => c.is_numeric(),
            CharClass::Letters => c.is_alphabetic(),
            CharClass::Whitespace => c.is_whitespace(),
            CharClass::Punctuation => {
                c.is_ascii_punctuation() || (!c.is_alphanumeric() && !c.is_whitespace() && !c.is_ascii())
            }
            CharClass::NonAscii => !grapheme.is_ascii(),
        }
    }
}

/// Removes characters. Settings combine, applied in this order: `first` /
/// `last`, `from` + `count`, `bracketed`, `classes`, `trim`, `collapse_spaces`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Remove {
    /// Remove this many characters at the start.
    #[serde(default)]
    pub first: usize,
    /// Remove this many characters at the end.
    #[serde(default)]
    pub last: usize,
    /// Remove `count` characters starting at this index (negative from the end).
    #[serde(default)]
    pub from: Option<i64>,
    #[serde(default)]
    pub count: usize,
    /// Remove text in brackets, including the brackets: (...), [...], {...}.
    #[serde(default)]
    pub bracketed: bool,
    #[serde(default)]
    pub classes: Vec<CharClass>,
    /// Trim whitespace (and `trim_chars`) at both ends.
    #[serde(default)]
    pub trim: bool,
    #[serde(default)]
    pub trim_chars: String,
    /// Turn runs of whitespace into single spaces.
    #[serde(default)]
    pub collapse_spaces: bool,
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
}

impl Default for Remove {
    fn default() -> Self {
        unset()
    }
}

fn remove_bracketed(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut stack: Vec<char> = Vec::new();
    let mut pending = String::new();
    for c in s.chars() {
        match c {
            '(' | '[' | '{' => {
                stack.push(match c {
                    '(' => ')',
                    '[' => ']',
                    _ => '}',
                });
                pending.push(c);
            }
            ')' | ']' | '}' if stack.last() == Some(&c) => {
                stack.pop();
                if stack.is_empty() {
                    pending.clear();
                } else {
                    pending.push(c);
                }
            }
            _ if !stack.is_empty() => pending.push(c),
            _ => out.push(c),
        }
    }
    // Unbalanced brackets are kept as they were.
    out.push_str(&pending);
    out
}

impl Remove {
    pub(super) const FIELDS: &[Field] = &[
        Field::new("first", FieldKind::Number { min: 0, max: i64::MAX }),
        Field::new("last", FieldKind::Number { min: 0, max: i64::MAX }),
        Field::new("from", FieldKind::Number { min: i64::MIN, max: i64::MAX }),
        Field::new("count", FieldKind::Number { min: 0, max: i64::MAX }),
        Field::new("bracketed", FieldKind::Switch),
        Field::new("classes", FieldKind::List).offers(&["digits", "letters", "whitespace", "punctuation", "non_ascii"]),
        Field::new("trim", FieldKind::Switch),
        Field::new("trim_chars", FieldKind::Text),
        Field::new("collapse_spaces", FieldKind::Switch),
        Field::choice("scope", Scope::CHOICES),
    ];

    fn edit(&self, t: &str) -> String {
        let mut s = t.to_owned();
        if self.first > 0 || self.last > 0 {
            let len = text::grapheme_len(&s);
            let end = len.saturating_sub(self.last);
            s = if self.first >= end {
                String::new()
            } else {
                text::slice(&s, Some(self.first as i64), Some(end as i64))
            };
        }
        if let Some(from) = self.from
            && self.count > 0
        {
            let len = text::grapheme_len(&s) as i64;
            let start = if from < 0 { (len + from).max(0) } else { from.min(len) };
            let end = start.saturating_add(self.count as i64);
            s = format!("{}{}", text::slice(&s, None, Some(start)), text::slice(&s, Some(end), None));
        }
        if self.bracketed {
            s = remove_bracketed(&s);
        }
        if !self.classes.is_empty() {
            s = s.graphemes(true).filter(|g| !self.classes.iter().any(|k| k.matches(g))).collect();
        }
        if self.trim {
            s = s.trim_matches(|c: char| c.is_whitespace() || self.trim_chars.contains(c)).to_owned();
        }
        if self.collapse_spaces {
            s = text::collapse_whitespace(&s);
        }
        s
    }
}

impl Step for Remove {
    fn apply(&self, ctx: &EvalCtx<'_>, parts: &mut NameParts) -> Result<(), Fault> {
        edit_scope(parts, ctx.item(), self.scope, |t| Ok(self.edit(t)))
    }

    fn summary(&self, _label: Label<'_>) -> String {
        let mut parts = Vec::new();
        if self.first > 0 {
            parts.push(format!("−{}…", self.first));
        }
        if self.last > 0 {
            parts.push(format!("…−{}", self.last));
        }
        if let Some(from) = self.from
            && self.count > 0
        {
            parts.push(format!("−{}@{from}", self.count));
        }
        if self.bracketed {
            parts.push("( ) [ ]".into());
        }
        if self.trim || self.collapse_spaces {
            parts.push("␣".into());
        }
        parts.join(" · ")
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::run;
    use super::*;

    fn rm() -> Remove {
        Remove { enabled: true, ..Default::default() }
    }

    #[test]
    fn ranges() {
        assert_eq!(run(&Remove { first: 3, ..rm() }, "/r/01 Song.mp3").unwrap(), "Song.mp3");
        assert_eq!(run(&Remove { last: 4, ..rm() }, "/r/Song_old.mp3").unwrap(), "Song.mp3");
        assert_eq!(run(&Remove { first: 9, ..rm() }, "/r/ab.mp3").unwrap(), ".mp3");
        assert_eq!(run(&Remove { from: Some(1), count: 2, ..rm() }, "/r/abcd.x").unwrap(), "ad.x");
        assert_eq!(run(&Remove { from: Some(-2), count: 1, ..rm() }, "/r/abcd.x").unwrap(), "abd.x");
    }

    #[test]
    fn classes_keep_letters_whole() {
        let without = |class, name: &str| run(&Remove { classes: vec![class], ..rm() }, name).unwrap();
        assert_eq!(without(CharClass::Punctuation, "/r/Cafe\u{301} nfd!"), "Cafe\u{301} nfd");
        assert_eq!(without(CharClass::Punctuation, "/r/हिन्दी!"), "हिन्दी");
        assert_eq!(without(CharClass::NonAscii, "/r/Cafe\u{301}"), without(CharClass::NonAscii, "/r/Café"));
        assert_eq!(without(CharClass::Letters, "/r/e\u{301}1"), "1");
    }

    #[test]
    fn classes_brackets_trim() {
        assert_eq!(
            run(
                &Remove { bracketed: true, trim: true, collapse_spaces: true, ..rm() },
                "/r/Song (Remastered 2011) [HD].mp3"
            )
            .unwrap(),
            "Song.mp3"
        );
        assert_eq!(run(&Remove { classes: vec![CharClass::Digits], ..rm() }, "/r/a1b2.txt").unwrap(), "ab.txt");
        assert_eq!(run(&Remove { trim: true, trim_chars: "-_".into(), ..rm() }, "/r/_-a b-_.txt").unwrap(), "a b.txt");
        assert_eq!(remove_bracketed("a (b [c] d) e (open"), "a  e (open");
    }
}
