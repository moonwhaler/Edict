use serde::{Deserialize, Serialize};

use super::fields::{Field, FieldKind, unset};
use super::{CheckCtx, EvalCtx, Fault, FieldIssue, Label, NameParts, Step, choice_value, yes};
use crate::names::{self, NameRules};
use crate::text;

fn portable() -> NameRules {
    NameRules::Portable
}

fn underscore() -> String {
    "_".into()
}

/// Makes names valid: replaces forbidden characters (each run by one
/// `replacement`), removes control characters, fixes trailing dots/spaces and
/// reserved names, and shortens names that are too long.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sanitize {
    #[serde(default = "portable")]
    pub target: NameRules,
    #[serde(default = "underscore")]
    pub replacement: String,
    /// Transliterate to plain ASCII first ("Ä" becomes "A").
    #[serde(default)]
    pub ascii: bool,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub when: Option<String>,
    /// The named block of steps this one belongs to; steps next to each
    /// other with the same name form a group in the editor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

impl Default for Sanitize {
    fn default() -> Self {
        unset()
    }
}

impl Sanitize {
    pub(super) const FIELDS: &[Field] = &[
        Field::choice("target", &["portable", "current_os"]),
        Field::new("replacement", FieldKind::Text),
        Field::new("ascii", FieldKind::Switch),
    ];

    fn replace_invalid(&self, s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        let mut in_run = false;
        for c in s.chars() {
            if names::invalid_char(c, self.target) || c.is_control() {
                if !in_run {
                    out.push_str(&self.replacement);
                }
                in_run = true;
            } else {
                out.push(c);
                in_run = false;
            }
        }
        out
    }

    fn fix_component(&self, s: &str) -> String {
        let mut s = self.replace_invalid(s);
        if names::windows_restrictions(self.target) {
            let trimmed = s.trim_end_matches(['.', ' ']);
            if trimmed.len() != s.len() {
                s = trimmed.to_owned();
            }
            // A replacement that is empty, a space or a dot leaves the name reserved.
            for mark in [&self.replacement, "_"] {
                if names::is_reserved(&s) {
                    s.insert_str(s.find('.').unwrap_or(s.len()), mark);
                }
            }
        }
        if !matches!(&*s, "" | "." | "..") {
            s
        } else if self.replacement.trim().is_empty() {
            underscore()
        } else {
            self.replacement.clone()
        }
    }
}

/// Longest prefix of `s` within `max` UTF-8 bytes and `max` UTF-16 units.
fn truncate(s: &str, max: usize) -> &str {
    let mut bytes = 0;
    let mut units = 0;
    for (i, c) in s.char_indices() {
        bytes += c.len_utf8();
        units += c.len_utf16();
        if bytes > max || units > max {
            return &s[..i];
        }
    }
    s
}

impl Step for Sanitize {
    fn apply(&self, _ctx: &EvalCtx<'_>, parts: &mut NameParts) -> Result<(), Fault> {
        if self.ascii {
            let tr = |s: &str| text::ascii(s, &self.replacement).trim().to_owned();
            for d in &mut parts.dir {
                *d = tr(d);
            }
            parts.stem = tr(&parts.stem);
            parts.ext = parts.ext.as_deref().map(tr).filter(|e| !e.is_empty());
        }
        for d in &mut parts.dir {
            *d = self.fix_component(d);
        }
        if let Some(ext) = &parts.ext {
            let e = self.replace_invalid(ext);
            parts.ext = (!e.is_empty()).then_some(e);
        }
        parts.stem = self.replace_invalid(&parts.stem);
        // Trailing dots/spaces and reserved names concern the whole name.
        let name = parts.file_name();
        let fixed = self.fix_component(&name);
        if fixed != name {
            match &parts.ext {
                Some(ext) if fixed.ends_with(&format!(".{ext}")) => {
                    parts.stem = fixed[..fixed.len() - ext.len() - 1].to_owned();
                }
                _ => {
                    parts.stem = fixed;
                    parts.ext = None;
                }
            }
        }
        let ext_len = parts.ext.as_ref().map_or(0, |e| e.len() + 1);
        let room = names::MAX_NAME_LEN.saturating_sub(ext_len).max(1);
        parts.stem = truncate(&parts.stem, room).to_owned();
        Ok(())
    }

    fn check(&self, _ctx: &CheckCtx<'_>) -> Vec<FieldIssue> {
        let bad = self.replacement.chars().any(|c| names::invalid_char(c, NameRules::Portable) || c.is_control());
        if bad { vec![FieldIssue::new("replacement", Fault::CharNotAllowed)] } else { Vec::new() }
    }

    fn summary(&self, label: Label<'_>) -> String {
        label("target", &choice_value(&self.target))
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::run;
    use super::*;
    use crate::names::check_name;

    #[test]
    fn makes_names_portable() {
        let s = Sanitize::default();
        assert_eq!(run(&s, "/r/a: b?.txt").unwrap(), "a_ b_.txt");
        assert_eq!(run(&s, "/r/a<>|b.txt").unwrap(), "a_b.txt");
        assert_eq!(run(&s, "/r/con.txt").unwrap(), "con_.txt");
        assert_eq!(run(&s, "/r/trailing. ").unwrap(), "trailing");
        assert_eq!(run(&s, "/r/x\u{7}y.txt").unwrap(), "x_y.txt");
        let bare = Sanitize { replacement: String::new(), ..Sanitize::default() };
        assert_eq!(run(&bare, "/r/aux.txt").unwrap(), "aux_.txt");
        assert_eq!(run(&bare, "/r/??").unwrap(), "_");
        assert_eq!(run(&Sanitize { replacement: " ".into(), ..bare }, "/r/aux.txt").unwrap(), "aux _.txt");
        let ascii = Sanitize { ascii: true, ..Sanitize::default() };
        assert_eq!(run(&ascii, "/r/party 🎉.txt").unwrap(), "party _.txt");
        assert_eq!(run(&ascii, "/r/1½ cups.txt").unwrap(), "1 1_2 cups.txt");
        let long = format!("/r/{}.txt", "é".repeat(200));
        let out = run(&s, &long).unwrap();
        assert!(out.len() <= 255, "{}", out.len());
        assert!(out.ends_with(".txt"));
        assert!(check_name(&out, NameRules::Portable).is_empty());
    }
}
