use std::ops::Range;
use std::sync::{LazyLock, OnceLock};

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

use super::fields::{Field, FieldKind};
use super::{CheckCtx, EvalCtx, Fault, FieldIssue, Label, NameParts, Scope, Step, edit_scope, yes};
use crate::text;

/// Replaces a literal text or a regular expression.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Replace {
    pub find: String,
    #[serde(default)]
    pub replace: String,
    /// `find` is a regular expression; `replace` may use `$1`, `${name}`, and
    /// `$$` for a dollar sign.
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
    compiled: OnceLock<Result<Compiled, Fault>>,
}

#[derive(Debug, Clone)]
struct Compiled {
    find: Regex,
    /// `replace` as the regex crate expands it.
    with: String,
}

/// The groups `replace` refers to, each with its text and place: `$1` is
/// `("1", 0..2)`.
fn references(replace: &str) -> impl Iterator<Item = (&str, Range<usize>)> {
    static REFERENCE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\$(?:\$|(?<number>[0-9]+)|(?<name>[A-Za-z_][A-Za-z0-9_]*)|\{(?<braced>[^}]*)\})").expect("valid")
    });
    REFERENCE.captures_iter(replace).filter_map(|c| {
        let name = c.name("number").or(c.name("name")).or(c.name("braced"))?;
        Some((name.as_str(), c.get_match().range()))
    })
}

/// `replace` with every reference in braces: the regex crate reads `$1_` as a
/// group called "1_", where people mean the first group and an underscore.
fn braced(replace: &str) -> String {
    let mut out = String::with_capacity(replace.len());
    let mut at = 0;
    for (name, range) in references(replace) {
        out.push_str(&replace[at..range.start]);
        out.push_str(&format!("${{{name}}}"));
        at = range.end;
    }
    out.push_str(&replace[at..]);
    out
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

    fn compiled(&self) -> &Result<Compiled, Fault> {
        self.compiled.get_or_init(|| {
            let find = text::nfc(&self.find);
            let pattern = if self.regex { find.into_owned() } else { regex::escape(&find) };
            RegexBuilder::new(&pattern)
                .case_insensitive(!self.case_sensitive)
                .size_limit(1 << 20)
                .build()
                .map(|find| Compiled {
                    find,
                    with: if self.regex { braced(&self.replace) } else { self.replace.replace('$', "$$") },
                })
                .map_err(|e| Fault::regex(&e))
        })
    }

    fn apply_text(&self, compiled: &Compiled, text: &str) -> String {
        let Compiled { find, with } = compiled;
        let Some(n) = self.occurrence else { return find.replace_all(text, with.as_str()).into_owned() };
        let matches: Vec<regex::Captures<'_>> = find.captures_iter(text).collect();
        let idx = if n > 0 { (n - 1) as usize } else { matches.len().wrapping_sub(n.unsigned_abs() as usize) };
        let Some(caps) = matches.get(idx) else { return text.to_owned() };
        let range = caps.get_match().range();
        let mut out = String::with_capacity(text.len());
        out.push_str(&text[..range.start]);
        caps.expand(with, &mut out);
        out.push_str(&text[range.end..]);
        out
    }

    /// The first reference in `replace` to a group that `find` doesn't have.
    fn unknown_group(&self, re: &Regex) -> Option<&str> {
        let known = |name: &str| match name.parse::<usize>() {
            Ok(n) => n < re.captures_len(),
            Err(_) => re.capture_names().flatten().any(|n| n == name),
        };
        references(&self.replace).find(|(name, _)| !known(name)).map(|(_, range)| &self.replace[range])
    }
}

impl Step for Replace {
    fn apply(&self, ctx: &EvalCtx<'_>, parts: &mut NameParts) -> Result<(), Fault> {
        if self.find.is_empty() {
            return Ok(());
        }
        let compiled = self.compiled().as_ref().map_err(Fault::clone)?;
        edit_scope(parts, ctx.item(), self.scope, |name| {
            Ok(text::edit_composed(name, |name| self.apply_text(compiled, name)))
        })
    }

    fn check(&self, _ctx: &CheckCtx<'_>) -> Vec<FieldIssue> {
        let mut out = Vec::new();
        match self.compiled() {
            Err(e) => {
                out.push(FieldIssue::new("find", e.clone()));
            }
            Ok(c) => out.extend(
                self.unknown_group(&c.find)
                    .filter(|_| self.regex)
                    .map(|group| FieldIssue::new("replace", Fault::UnknownGroup(group.to_owned()))),
            ),
        }
        if self.occurrence == Some(0) {
            out.push(FieldIssue::new("occurrence", Fault::OccurrenceZero));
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
    fn numbered_groups_end_with_their_digits() {
        let regex = |find: &str, replace: &str| Replace { regex: true, ..Replace::new(find, replace) };
        let pair = |replace: &str| regex(r"^(\d+)-(?<what>\w+)$", replace);
        for (replace, name) in [
            ("$1_$2", "2024_trip.jpg"),
            ("$2x$1st", "tripx2024st.jpg"),
            ("${1}_${what}", "2024_trip.jpg"),
            ("$what $$1", "trip $1.jpg"),
            ("$0!", "2024-trip!.jpg"),
        ] {
            assert_eq!(pair(replace).check(&ctx()), [], "{replace}");
            assert_eq!(run(&pair(replace), "/r/2024-trip.jpg").unwrap(), name);
        }
        let nth = Replace { occurrence: Some(1), ..pair("$1_$2") };
        assert_eq!(run(&nth, "/r/2024-trip.jpg").unwrap(), "2024_trip.jpg");
        for (replace, group) in [("$3", "$3"), ("$1 $4_", "$4"), ("${who}", "${who}"), ("$who", "$who")] {
            let issues = pair(replace).check(&ctx());
            assert_eq!(issues.len(), 1, "{replace}");
            assert_eq!(issues[0].field, "replace");
            assert!(issues[0].message.to_string().contains(&format!("group {group} ")), "{}", issues[0].message);
        }
        assert_eq!(Replace::new("a", "$3").check(&ctx()), [], "plain text has no groups");
    }

    #[test]
    fn decomposed_names_match_typed_text() {
        assert_eq!(run(&Replace::new("é", "e"), "/r/Cafe\u{301}.jpg").unwrap(), "Cafe.jpg");
        assert_eq!(run(&Replace::new("e\u{301}", "e"), "/r/Café.jpg").unwrap(), "Cafe.jpg");
        assert_eq!(run(&Replace::new("x", "y"), "/r/Cafe\u{301}.jpg").unwrap(), "Cafe\u{301}.jpg");
        assert_eq!(run(&Replace::new("e", "x"), "/r/Cafe\u{301}.jpg").unwrap(), "Cafe\u{301}.jpg", "é is no e");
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
