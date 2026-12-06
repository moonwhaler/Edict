use serde::{Deserialize, Serialize};

use super::{EvalCtx, NameParts, Scope, Step, StepError, edit_scope, yes};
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
    /// Characters that become spaces, e.g. `"_."`.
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
        Self {
            round: false,
            square: true,
            curly: true,
            separators: underscore(),
            scope: Scope::Stem,
            enabled: true,
            when: None,
            group: None,
        }
    }
}

impl Clean {
    pub fn clean(&self, s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        let mut stack: Vec<char> = Vec::new();
        for c in s.chars() {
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
            out.push(if self.separators.contains(c) { ' ' } else { c });
        }
        if !stack.is_empty() {
            // Unclosed bracket: nothing is removed rather than half a name.
            return self.clean_unbracketed(s);
        }
        self.finish(&out)
    }

    fn clean_unbracketed(&self, s: &str) -> String {
        let out: String = s.chars().map(|c| if self.separators.contains(c) { ' ' } else { c }).collect();
        self.finish(&out)
    }

    fn finish(&self, s: &str) -> String {
        let collapsed = text::collapse_whitespace(s);
        collapsed.trim_matches(|c: char| c.is_whitespace() || c == '-' || c == '_' || c == '.').to_owned()
    }
}

impl Step for Clean {
    fn apply(&self, ctx: &EvalCtx<'_>, parts: &mut NameParts) -> Result<(), StepError> {
        edit_scope(parts, ctx.item(), self.scope, |t| {
            if self.scope == Scope::Path {
                Ok(t.split('/').map(|c| self.clean(c)).collect::<Vec<_>>().join("/"))
            } else {
                Ok(self.clean(t))
            }
        })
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
        assert_eq!(run(&c, "/r/__a__b [x].mp3").unwrap(), "a b.mp3");
    }
}
