use std::sync::OnceLock;

use regex::{NoExpand, Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

use super::fields::{Field, FieldKind};
use super::{CheckCtx, EvalCtx, FieldIssue, Label, NameParts, Scope, Step, StepError, edit_scope, yes};

/// Replaces a literal text or a regular expression.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Replace {
    pub find: String,
    #[serde(default)]
    pub replace: String,
    /// `find` is a regular expression; `replace` may use `$1`, `${name}`.
    #[serde(default)]
    pub regex: bool,
    #[serde(default = "yes")]
    pub case_sensitive: bool,
    /// Only the n-th match (1 = first, -1 = last). Omitted: every match.
    #[serde(default)]
    pub occurrence: Option<i64>,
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
    compiled: OnceLock<Result<Regex, String>>,
}

impl Replace {
    pub(super) const FIELDS: &[Field] = &[
        Field::new("find", FieldKind::Text).required(),
        Field::new("replace", FieldKind::Text),
        Field::new("regex", FieldKind::Switch),
        Field::new("case_sensitive", FieldKind::Switch),
        Field::new("occurrence", FieldKind::NonZero),
        Field::choice("scope", Scope::CHOICES),
    ];

    pub fn new(find: impl Into<String>, replace: impl Into<String>) -> Self {
        Self {
            find: find.into(),
            replace: replace.into(),
            regex: false,
            case_sensitive: true,
            occurrence: None,
            scope: Scope::Stem,
            enabled: true,
            when: None,
            group: None,
            compiled: OnceLock::new(),
        }
    }

    fn compiled(&self) -> &Result<Regex, String> {
        self.compiled.get_or_init(|| {
            let pattern = if self.regex { self.find.clone() } else { regex::escape(&self.find) };
            RegexBuilder::new(&pattern)
                .case_insensitive(!self.case_sensitive)
                .size_limit(1 << 20)
                .build()
                .map_err(|e| e.to_string())
        })
    }

    fn apply_text(&self, re: &Regex, text: &str) -> String {
        let expand = |caps: &regex::Captures<'_>, out: &mut String| {
            if self.regex {
                caps.expand(&self.replace, out);
            } else {
                out.push_str(&self.replace);
            }
        };
        let Some(n) = self.occurrence else {
            return if self.regex {
                re.replace_all(text, self.replace.as_str()).into_owned()
            } else {
                re.replace_all(text, NoExpand(&self.replace)).into_owned()
            };
        };
        let matches: Vec<regex::Captures<'_>> = re.captures_iter(text).collect();
        let idx = if n > 0 { (n - 1) as usize } else { matches.len().wrapping_sub(n.unsigned_abs() as usize) };
        let Some(caps) = matches.get(idx) else { return text.to_owned() };
        let Some(m) = caps.get(0) else { return text.to_owned() };
        let mut out = String::with_capacity(text.len());
        out.push_str(&text[..m.start()]);
        expand(caps, &mut out);
        out.push_str(&text[m.end()..]);
        out
    }
}

impl Step for Replace {
    fn apply(&self, ctx: &EvalCtx<'_>, parts: &mut NameParts) -> Result<(), StepError> {
        if self.find.is_empty() {
            return Ok(());
        }
        let re = self.compiled().as_ref().map_err(|e| StepError::Other(e.clone()))?;
        edit_scope(parts, ctx.item(), self.scope, |text| Ok(self.apply_text(re, text)))
    }

    fn check(&self, _ctx: &CheckCtx<'_>) -> Vec<FieldIssue> {
        let mut out = Vec::new();
        if let Err(e) = self.compiled() {
            out.push(FieldIssue { field: "find".into(), message: format!("invalid regular expression: {e}") });
        }
        if self.occurrence == Some(0) {
            out.push(FieldIssue {
                field: "occurrence".into(),
                message: "use 1 for the first match, -1 for the last".into(),
            });
        }
        out
    }

    fn summary(&self, _label: Label<'_>) -> String {
        format!("“{}” → “{}”{}", self.find, self.replace, if self.regex { "  (.*)" } else { "" })
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{ctx, run};
    use super::*;

    #[test]
    fn literal_in_stem_only() {
        assert_eq!(run(&Replace::new("a", "o"), "/r/banana.a").unwrap(), "bonono.a");
    }

    #[test]
    fn literal_case_insensitive_keeps_dollar() {
        let mut s = Replace::new("FOO", "$1x");
        s.case_sensitive = false;
        assert_eq!(run(&s, "/r/foo-Foo.txt").unwrap(), "$1x-$1x.txt");
    }

    #[test]
    fn regex_with_groups() {
        let mut s = Replace::new(r"(\d+)-(\w+)", "$2 $1");
        s.regex = true;
        assert_eq!(run(&s, "/r/01-intro.flac").unwrap(), "intro 01.flac");
    }

    #[test]
    fn occurrence() {
        let mut s = Replace::new("-", " ");
        s.occurrence = Some(2);
        assert_eq!(run(&s, "/r/a-b-c-d.txt").unwrap(), "a-b c-d.txt");
        s.occurrence = Some(-1);
        assert_eq!(run(&s, "/r/a-b-c-d.txt").unwrap(), "a-b-c d.txt");
        s.occurrence = Some(9);
        assert_eq!(run(&s, "/r/a-b.txt").unwrap(), "a-b.txt");
    }

    #[test]
    fn name_scope_resplits() {
        let mut s = Replace::new(".jpeg", ".jpg");
        s.scope = Scope::Name;
        assert_eq!(run(&s, "/r/pic.jpeg").unwrap(), "pic.jpg");
    }

    #[test]
    fn invalid_regex_is_reported() {
        let mut s = Replace::new("(", "");
        s.regex = true;
        assert_eq!(s.check(&ctx())[0].field, "find");
    }
}
