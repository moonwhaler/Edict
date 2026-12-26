use std::sync::{LazyLock, OnceLock};

use regex::Regex;
use serde::{Deserialize, Serialize};

use super::fields::{Field, FieldKind, unset};
use super::guided::dash;
use super::{CheckCtx, EvalCtx, Fault, FieldIssue, Label, NameParts, Step, choice_value, episode, found_date, yes};
use crate::text;
use crate::value::Value;

/// What to look for in the name.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    /// `S01E02`, `1x02`, `Episode 2`, or the number alone (`Show - 02`):
    /// `part.season`, `part.episode`, `part.last_episode` of a file with
    /// several (`S01E02-E03`), and the text around them as `part.show` and
    /// `part.title`. Show and season come from the folders when the name
    /// doesn't have them (`Show/Season 1/02.mkv`).
    #[default]
    Episode,
    /// `2024-07-15`, `20240715`, `15.07.2024`: `part.date` (as
    /// 2024-07-15), `part.year`, `part.month`, `part.day`.
    Date,
    /// The first run of digits: `part.number`.
    FirstNumber,
    /// The last run of digits: `part.number`.
    LastNumber,
    /// The first text in `[…]` or `(…)`: `part.text`.
    Brackets,
    /// Everything before the separator: `part.text`.
    Before,
    /// Everything after the separator: `part.text`.
    After,
    /// An own pattern; each named group `(?<name>…)` becomes `part.name`.
    Pattern,
}

static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d+").expect("valid"));
static BRACKETS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[(?<a>[^\]]*)\]|\((?<b>[^)]*)\)").expect("valid"));

/// Takes a piece out of the current name and keeps it as a value that later
/// steps can use as `{part.NAME}`. The name itself only changes with
/// `remove`. A name without the piece is left alone; a later step that
/// needs the value then reports it as missing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Extract {
    #[serde(default)]
    pub what: What,
    /// For `before` and `after`.
    #[serde(default = "dash")]
    pub separator: String,
    /// For `pattern`: a regular expression with named groups.
    #[serde(default)]
    pub pattern: String,
    /// Also cut the piece out of the name.
    #[serde(default)]
    pub remove: bool,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub when: Option<String>,
    /// The named block of steps this one belongs to; steps next to each
    /// other with the same name form a group in the editor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(skip)]
    compiled: OnceLock<Result<Regex, Fault>>,
}

impl Default for Extract {
    fn default() -> Self {
        unset()
    }
}

/// The values found in a name, and the byte range they were found in.
pub type Found = (Vec<(String, Value)>, std::ops::Range<usize>);

/// Digits as a number (so `{part.episode:03}` pads); too long for one, as text.
pub(super) fn number(s: &str) -> Value {
    s.parse::<i64>().map_or_else(|_| Value::Str(s.to_owned()), Value::Int)
}

impl Extract {
    pub(super) const FIELDS: &[Field] = &[
        Field::choice(
            "what",
            &["episode", "date", "first_number", "last_number", "brackets", "before", "after", "pattern"],
        ),
        Field::new("separator", FieldKind::Text).only_if(&[("what", &["before", "after"])]),
        Field::new("pattern", FieldKind::Text).only_if(&[("what", &["pattern"])]),
        Field::new("remove", FieldKind::Switch),
    ];

    fn own(&self) -> Result<&Regex, Fault> {
        self.compiled
            .get_or_init(|| Regex::new(&text::nfc(&self.pattern)).map_err(|e| Fault::regex(&e)))
            .as_ref()
            .map_err(Fault::clone)
    }

    /// The names this step can produce, for later steps to use as
    /// `{part.NAME}`.
    pub fn parts(&self) -> Vec<String> {
        let names: &[&str] = match self.what {
            What::Episode => &["season", "episode", "last_episode", "show", "title"],
            What::Date => &["date", "year", "month", "day"],
            What::FirstNumber | What::LastNumber => &["number"],
            What::Brackets | What::Before | What::After => &["text"],
            What::Pattern => {
                return self
                    .own()
                    .map(|re| re.capture_names().flatten().map(str::to_owned).collect())
                    .unwrap_or_default();
            }
        };
        names.iter().map(|n| (*n).to_owned()).collect()
    }

    /// What this step finds in `s`, if anything.
    pub fn find(&self, s: &str) -> Result<Option<Found>, Fault> {
        let separator = &*text::nfc(&self.separator);
        let text = |name: &str, v: &str| (name.to_owned(), Value::Str(v.to_owned()));
        Ok(match self.what {
            What::Episode => episode::find(s).map(|e| {
                let mut vars: Vec<(String, Value)> = Vec::new();
                vars.extend(e.season.map(|v| ("season".to_owned(), v)));
                vars.push(("episode".to_owned(), e.episode));
                vars.extend(e.last.map(|v| ("last_episode".to_owned(), v)));
                vars.extend(e.show.map(|v| text("show", &v)));
                vars.extend(e.title.map(|v| text("title", &v)));
                (vars, e.range)
            }),
            What::Date => found_date::find(s).map(|(d, range)| {
                let vars = vec![
                    text("date", &d.to_string()),
                    ("year".to_owned(), Value::Int(d.year().into())),
                    text("month", &format!("{:02}", d.month())),
                    text("day", &format!("{:02}", d.day())),
                ];
                (vars, range)
            }),
            What::FirstNumber | What::LastNumber => {
                let mut all = NUMBER.find_iter(s);
                let m = if self.what == What::FirstNumber { all.next() } else { all.last() };
                m.map(|m| (vec![("number".to_owned(), number(m.as_str()))], m.range()))
            }
            What::Brackets => BRACKETS.captures(s).map(|c| {
                let inner = c.name("a").or(c.name("b")).map_or("", |m| m.as_str());
                (vec![text("text", inner.trim())], c.get(0).map_or(0..0, |m| m.range()))
            }),
            What::Before | What::After if self.separator.is_empty() => None,
            What::Before => s.find(separator).map(|at| (vec![text("text", s[..at].trim())], 0..at + separator.len())),
            What::After => {
                s.rfind(separator).map(|at| (vec![text("text", s[at + separator.len()..].trim())], at..s.len()))
            }
            What::Pattern => {
                let re = self.own()?;
                re.captures(s).map(|c| {
                    let vars = re
                        .capture_names()
                        .flatten()
                        .filter_map(|n| c.name(n).map(|m| (n.to_owned(), number_or_text(m.as_str()))))
                        .collect();
                    (vars, c.get(0).map_or(0..0, |m| m.range()))
                })
            }
        })
    }
}

fn number_or_text(s: &str) -> Value {
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) { number(s) } else { Value::Str(s.to_owned()) }
}

impl Step for Extract {
    fn apply(&self, ctx: &EvalCtx<'_>, parts: &mut NameParts) -> Result<(), Fault> {
        let stem = text::nfc(&parts.stem);
        let (mut vars, range) = self.find(&stem)?.unwrap_or_default();
        if self.what == What::Episode {
            // The folders tell what the name leaves out.
            let (show, season) = episode::folders(&ctx.item().path);
            for (name, value) in [("show", show.map(Value::Str)), ("season", season)] {
                if !vars.iter().any(|(n, _)| n == name) {
                    vars.extend(value.map(|v| (name.to_owned(), v)));
                }
            }
        }
        if self.remove && !range.is_empty() {
            parts.stem = text::collapse_whitespace(&format!("{}{}", &stem[..range.start], &stem[range.end..]));
        }
        parts.vars.extend(vars);
        Ok(())
    }

    fn check(&self, _ctx: &CheckCtx<'_>) -> Vec<FieldIssue> {
        let issue = |field, fault| vec![FieldIssue::new(field, fault)];
        match self.what {
            What::Before | What::After if self.separator.is_empty() => issue("separator", Fault::NoSeparator),
            What::Pattern => match self.own() {
                Err(e) => issue("pattern", e),
                Ok(re) if re.capture_names().flatten().next().is_none() => issue("pattern", Fault::NoNamedGroup),
                Ok(_) => Vec::new(),
            },
            _ => Vec::new(),
        }
    }

    fn summary(&self, label: Label<'_>) -> String {
        let parts = match self.what {
            What::Episode => "{part.season} {part.episode}",
            What::Date => "{part.date} {part.year}",
            What::FirstNumber | What::LastNumber => "{part.number}",
            What::Brackets | What::Before | What::After => "{part.text}",
            What::Pattern => "{part.…}",
        };
        format!("{} → {parts}", label("what", &choice_value(&self.what)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(what: What, s: &str) -> Vec<(String, Value)> {
        Extract { what, ..Extract::default() }.find(s).unwrap().map(|(v, _)| v).unwrap_or_default()
    }

    fn int(name: &str, n: i64) -> (String, Value) {
        (name.to_owned(), Value::Int(n))
    }

    fn text(name: &str, s: &str) -> (String, Value) {
        (name.to_owned(), Value::Str(s.to_owned()))
    }

    /// Only the numbers: `episode` tests the texts around them.
    fn numbers(s: &str) -> Vec<(String, Value)> {
        found(What::Episode, s).into_iter().filter(|(_, v)| matches!(v, Value::Int(_))).collect()
    }

    #[test]
    fn finds_season_and_episode() {
        for s in ["Show.S01E02.720p", "show s1e2", "Show - 1x02 - Title", "Show S01.E02", "x S01 E02"] {
            assert_eq!(numbers(s), [int("season", 1), int("episode", 2)], "{s}");
        }
        assert_eq!(numbers("Show S01E02-E03"), [int("season", 1), int("episode", 2), int("last_episode", 3)]);
        assert_eq!(numbers("One Piece S21E1038"), [int("season", 21), int("episode", 1038)]);
        assert!(found(What::Episode, "1920x1080 sample").is_empty(), "a resolution is not an episode");
        assert!(found(What::Episode, "holiday").is_empty());
    }

    #[test]
    fn finds_dates_numbers_and_text() {
        let date = [text("date", "2024-07-15"), int("year", 2024), text("month", "07"), text("day", "15")];
        for s in ["IMG_20240715_1200", "2024-07-15 beach", "scan 2024.07.15"] {
            assert_eq!(found(What::Date, s), date, "{s}");
        }
        assert!(found(What::Date, "20241345").is_empty(), "month 13 is no date");
        assert_eq!(found(What::FirstNumber, "ep 12 of 24"), [int("number", 12)]);
        assert_eq!(found(What::LastNumber, "ep 12 of 24"), [int("number", 24)]);
        assert_eq!(found(What::Brackets, "[SubGroup] Show - 01 (720p)"), [text("text", "SubGroup")]);
        assert_eq!(found(What::Before, "Artist - Title - Live"), [text("text", "Artist")]);
        assert_eq!(found(What::After, "Artist - Title - Live"), [text("text", "Live")]);
    }

    #[test]
    fn decomposed_names_match_typed_text() {
        use super::super::testing::run;
        let after = Extract { what: What::After, separator: "é".into(), remove: true, ..Extract::default() };
        assert_eq!(run(&after, "/r/Cafe\u{301} x.txt").unwrap(), "Caf.txt");
        assert_eq!(run(&after, "/r/A\u{308}rger.txt").unwrap(), "A\u{308}rger.txt");
    }

    #[test]
    fn own_patterns_name_their_parts_and_can_cut() {
        let e = Extract {
            what: What::Pattern,
            pattern: r"- (?<abs>\d+) \[(?<res>\w+)\]".into(),
            remove: true,
            ..Extract::default()
        };
        let (vars, range) = e.find("[Grp] OP - 929 [720p]").unwrap().unwrap();
        assert_eq!(vars, [int("abs", 929), text("res", "720p")]);
        assert_eq!(&"[Grp] OP - 929 [720p]"[range], "- 929 [720p]");
        let bad = Extract { what: What::Pattern, pattern: "(".into(), ..Extract::default() };
        assert!(bad.find("x").is_err());
    }
}
