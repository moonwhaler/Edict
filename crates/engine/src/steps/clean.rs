use serde::{Deserialize, Serialize};

use super::fields::{Field, FieldKind, unset};
use super::found_date;
use super::{EvalCtx, Fault, Label, NameParts, Scope, Step, edit_scope, yes};
use crate::text;

fn underscore() -> String {
    "_".into()
}

/// Tidies messy names: removes bracketed segments, turns separator
/// characters into spaces, collapses whitespace and trims separators at
/// both ends. `"My_Song [FLAC] {web}"` becomes `"My Song"`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Clean {
    /// Remove `( ... )` segments.
    #[serde(default)]
    pub round: bool,
    /// Remove `[ ... ]` segments.
    #[serde(default = "yes")]
    pub square: bool,
    /// Remove `{ ... }` segments.
    #[serde(default = "yes")]
    pub curly: bool,
    /// Characters that become spaces, e.g. `"_."`. A dot between short
    /// numbers (`v1.2.3`, `5.1`) or inside a date stays.
    #[serde(default = "underscore")]
    pub separators: String,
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

impl Default for Clean {
    fn default() -> Self {
        unset()
    }
}

impl Clean {
    pub(super) const FIELDS: &[Field] = &[
        Field::new("square", FieldKind::Switch),
        Field::new("curly", FieldKind::Switch),
        Field::new("round", FieldKind::Switch),
        Field::new("separators", FieldKind::Text),
        Field::choice("scope", Scope::CHOICES),
    ];

    pub fn clean(&self, s: &str) -> String {
        let kept = self.kept_dots(s);
        let spaced = |at: usize, c: char| if self.separators.contains(c) && !kept.contains(&at) { ' ' } else { c };
        let mut out = String::with_capacity(s.len());
        let mut stack: Vec<char> = Vec::new();
        for (at, c) in s.char_indices() {
            let open = match c {
                '(' if self.round => Some(')'),
                '[' if self.square => Some(']'),
                '{' if self.curly => Some('}'),
                _ => None,
            };
            if let Some(close) = open {
                stack.push(close);
                continue;
            }
            if stack.last() == Some(&c) {
                stack.pop();
                // Keep words apart: "a[x]b" becomes "a b".
                out.push(' ');
                continue;
            }
            if !stack.is_empty() {
                continue;
            }
            out.push(spaced(at, c));
        }
        if !stack.is_empty() {
            // Unclosed bracket: nothing is removed rather than half a name.
            out = s.char_indices().map(|(at, c)| spaced(at, c)).collect();
        }
        self.finish(&out)
    }

    /// Where dots belong to a number, not between words.
    fn kept_dots(&self, s: &str) -> Vec<usize> {
        if !self.separators.contains('.') {
            return Vec::new();
        }
        let date = found_date::find(s).map_or(0..0, |(_, range)| range);
        let digits_before = |at: usize| s[..at].bytes().rev().take_while(u8::is_ascii_digit).count();
        s.match_indices('.')
            .map(|(at, _)| at)
            .filter(|&at| {
                let after = &s[at + 1..];
                let digits = after.bytes().take_while(u8::is_ascii_digit).count();
                // "E01.720p" has a word break, "3.5mm" has none.
                let resolution = digits == 3 && after[3..].starts_with(['p', 'i']);
                date.contains(&at) || ((1..=3).contains(&digits_before(at)) && (1..=3).contains(&digits) && !resolution)
            })
            .collect()
    }

    fn finish(&self, s: &str) -> String {
        let collapsed = text::collapse_whitespace(s);
        collapsed.trim_matches(|c: char| c.is_whitespace() || c == '-' || c == '_' || c == '.').to_owned()
    }
}

impl Step for Clean {
    fn apply(&self, ctx: &EvalCtx<'_>, parts: &mut NameParts) -> Result<(), Fault> {
        edit_scope(parts, ctx.item(), self.scope, |t| {
            if self.scope == Scope::Path {
                Ok(t.split('/').map(|c| self.clean(c)).collect::<Vec<_>>().join("/"))
            } else {
                Ok(self.clean(t))
            }
        })
    }

    fn summary(&self, _label: Label<'_>) -> String {
        let brackets = [(self.square, "[ ]"), (self.curly, "{ }"), (self.round, "( )")];
        let brackets = brackets.into_iter().filter(|(on, _)| *on).map(|(_, sign)| sign).collect::<Vec<_>>().join(" ");
        let separators =
            if self.separators.is_empty() { String::new() } else { format!("{} → ␣", self.separators) };
        [brackets, separators].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::steps::testing::run;

    #[test]
    fn removes_brackets_and_separators() {
        let c = Clean::default();
        assert_eq!(c.clean("My_Song [FLAC] {web}"), "My Song");
        assert_eq!(c.clean("a[x]b"), "a b");
        assert_eq!(c.clean("Song (Live)"), "Song (Live)");
        assert_eq!(Clean { round: true, ..Clean::default() }.clean("Song (Live) [2019]"), "Song");
        assert_eq!(c.clean("broken [tag"), "broken [tag");
        assert_eq!(Clean { separators: "._".into(), ..Clean::default() }.clean("The.Movie_2020."), "The Movie 2020");
        assert_eq!(c.clean("-- __x__ --"), "x");
        let dots = Clean { separators: "._".into(), ..Clean::default() };
        for (name, cleaned) in [
            ("Report_v1.2.3", "Report v1.2.3"),
            ("cable.3.5mm.black", "cable 3.5mm black"),
            ("Show.S01E01.720p.DD5.1", "Show S01E01 720p DD5.1"),
            ("The.Movie.2020.1080p", "The Movie 2020 1080p"),
            ("scan.2024.07.15.final", "scan 2024.07.15 final"),
            ("[x_1.2", "[x 1.2"),
        ] {
            assert_eq!(dots.clean(name), cleaned);
        }
        assert_eq!(run(&c, "/r/__a__b [x].mp3").unwrap(), "a b.mp3");
    }
}
