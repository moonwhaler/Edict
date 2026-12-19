//! Conditions as rows: "the extension · is one of · jpg, png". The builder
//! reads and writes the same text the engine parses, so a recipe file never
//! knows which way a condition was made. Text it can't show as rows (brackets,
//! "and" mixed with "or", filters) simply stays text.

use edict_engine::tokens;
use edict_engine::value::ValueKind;

/// The comparisons the builder offers, by id.
const TEXT_OPS: &[&str] = &["is", "is_not", "one_of", "contains", "starts", "ends", "matches", "has", "has_not"];
const NUMBER_OPS: &[&str] = &["is", "is_not", "lt", "le", "gt", "ge", "has", "has_not"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub token: String,
    pub op: &'static str,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Simple {
    pub rows: Vec<Row>,
    /// Any row may hold ("or") instead of all ("and").
    pub any: bool,
}

fn numeric(token: &str) -> bool {
    tokens::find(token).is_some_and(|t| matches!(t.kind, ValueKind::Int | ValueKind::Float))
}

/// The value is a date: its row gets the date picker and day-wise wording.
pub fn is_date(token: &str) -> bool {
    tokens::find(token).is_some_and(|t| t.kind == ValueKind::DateTime)
}

/// The comparisons that make sense for `token`.
pub fn ops_for(token: &str) -> &'static [&'static str] {
    match tokens::find(token).map(|t| t.kind) {
        Some(ValueKind::Str) | None => TEXT_OPS,
        Some(_) => NUMBER_OPS,
    }
}

fn known(token: &str) -> bool {
    tokens::find(token).is_some() || (token.starts_with("part.") && token.len() > 5)
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
}

fn literal(token: &str, text: &str) -> String {
    let text = text.trim();
    if numeric(token) && value(text).is_some_and(|(v, rest)| !v.quoted && rest.is_empty()) {
        text.to_owned()
    } else {
        quote(text)
    }
}

const META: &str = "\\.+*?()|[]{}^$#&-~";

fn escape(s: &str) -> String {
    s.chars().flat_map(|c| if META.contains(c) { vec!['\\', c] } else { vec![c] }).collect()
}

/// The plain text an escaped pattern stands for, if it is nothing more.
fn unescape(p: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = p.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push(chars.next().filter(|n| META.contains(*n))?),
            c if META.contains(c) => return None,
            c => out.push(c),
        }
    }
    Some(out)
}

fn write_row(r: &Row) -> String {
    let t = &r.token;
    let cmp = |op: &str| format!("{t} {op} {}", literal(t, &r.value));
    let like = |pattern: String| format!("{t} ~ {}", quote(&pattern));
    match r.op {
        "is_not" => cmp("!="),
        "one_of" => {
            let items: Vec<String> =
                r.value.split(',').map(str::trim).filter(|s| !s.is_empty()).map(|s| literal(t, s)).collect();
            format!("{t} in [{}]", items.join(", "))
        }
        "contains" => like(format!("(?i){}", escape(&r.value))),
        "starts" => like(format!("(?i)^{}", escape(&r.value))),
        "ends" => like(format!("(?i){}$", escape(&r.value))),
        "matches" => like(r.value.clone()),
        "lt" => cmp("<"),
        "le" => cmp("<="),
        "gt" => cmp(">"),
        "ge" => cmp(">="),
        "has" => format!("exists({t})"),
        "has_not" => format!("not exists({t})"),
        _ => cmp("=="),
    }
}

/// The condition text for `s`; empty for no rows.
pub fn write(s: &Simple) -> String {
    s.rows.iter().map(write_row).collect::<Vec<_>>().join(if s.any { " or " } else { " and " })
}

/// Splits at top-level " and " / " or " (outside quotes and brackets).
/// `None` when both are used or a parenthesis other than `exists(` appears.
fn clauses(src: &str) -> Option<(Vec<&str>, bool)> {
    let bytes = src.as_bytes();
    let (mut out, mut start, mut i) = (Vec::new(), 0, 0);
    let (mut any, mut all) = (false, false);
    let mut quote: Option<u8> = None;
    let mut depth = 0i32;
    while i < bytes.len() {
        let c = bytes[i];
        match quote {
            Some(_) if c == b'\\' => i += 1,
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None => match c {
                b'\'' | b'"' => quote = Some(c),
                b'[' => depth += 1,
                b']' => depth -= 1,
                b'(' if !src[..i].ends_with("exists") => return None,
                b' ' if depth == 0 => {
                    for (word, is_any) in [(" and ", false), (" or ", true)] {
                        if src[i..].starts_with(word) {
                            out.push(src[start..i].trim());
                            start = i + word.len();
                            i = start - 1;
                            if is_any { any = true } else { all = true }
                        }
                    }
                }
                _ => {}
            },
        }
        i += 1;
    }
    out.push(src[start..].trim());
    (!(any && all) && quote.is_none() && depth == 0).then_some((out, any))
}

/// A value as written in a condition.
struct Literal {
    text: String,
    quoted: bool,
}

impl Literal {
    /// The text a row for `token` shows, if writing the row gives the same
    /// value again: rows have no spaces around a value, and only numbers
    /// stand without quotes (`part.month == 7` is true for "07", `== '7'`
    /// is not).
    fn plain(self, token: &str) -> Option<String> {
        ((self.quoted || numeric(token)) && self.text.trim() == self.text).then_some(self.text)
    }
}

/// A quoted text or a plain number at the start of `s`; returns it and the rest.
fn value(s: &str) -> Option<(Literal, &str)> {
    let s = s.trim_start();
    let first = s.chars().next()?;
    if first == '\'' || first == '"' {
        let mut out = String::new();
        let mut chars = s[1..].char_indices();
        while let Some((i, c)) = chars.next() {
            match c {
                '\\' => out.push(chars.next()?.1),
                c if c == first => return Some((Literal { text: out, quoted: true }, &s[i + 2..])),
                c => out.push(c),
            }
        }
        return None;
    }
    let end = s.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-')).unwrap_or(s.len());
    let (number, rest) = s.split_at(end);
    // The engine reads "0.5" and "-7", but not ".5" or "7.".
    let whole = number.trim_start_matches('-').starts_with(|c: char| c.is_ascii_digit()) && !number.ends_with('.');
    (whole && number.parse::<f64>().is_ok()).then(|| (Literal { text: number.to_owned(), quoted: false }, rest))
}

fn parse_row(c: &str) -> Option<Row> {
    let row = |token: &str, op: &'static str, value: String| {
        (known(token) && ops_for(token).contains(&op)).then(|| Row { token: token.to_owned(), op, value })
    };
    if let Some(t) = c.strip_prefix("not exists(").and_then(|r| r.strip_suffix(')')) {
        return row(t.trim(), "has_not", String::new());
    }
    if let Some(t) = c.strip_prefix("exists(").and_then(|r| r.strip_suffix(')')) {
        return row(t.trim(), "has", String::new());
    }
    let (token, rest) = c.split_once(' ')?;
    let rest = rest.trim_start();
    if let Some(list) = rest.strip_prefix("in ").map(str::trim).and_then(|l| l.strip_prefix('[')?.strip_suffix(']')) {
        let mut items = Vec::new();
        let mut left = list.trim();
        while !left.is_empty() {
            let (v, after) = value(left)?;
            // The row separates its items with commas.
            items.push(v.plain(token).filter(|v| !v.is_empty() && !v.contains(','))?);
            left = after.trim_start().strip_prefix(',').unwrap_or(after).trim_start();
        }
        return row(token, "one_of", items.join(", "));
    }
    let (sign, after) =
        ["==", "!=", "<=", ">=", "<", ">", "~"].iter().find_map(|s| Some((*s, rest.strip_prefix(s)?)))?;
    let (v, tail) = value(after)?;
    if !tail.trim().is_empty() {
        return None;
    }
    if sign != "~" {
        let op = match sign {
            "==" => "is",
            "!=" => "is_not",
            "<" => "lt",
            "<=" => "le",
            ">" => "gt",
            _ => "ge",
        };
        return row(token, op, v.plain(token)?);
    }
    if !v.quoted {
        return None;
    }
    let v = v.text;
    // The shapes the builder writes for contains / starts / ends.
    let shaped = v.strip_prefix("(?i)").and_then(|p| {
        if let Some(text) = p.strip_prefix('^').and_then(unescape) {
            Some(("starts", text))
        } else if let Some(text) = p.strip_suffix('$').and_then(unescape) {
            Some(("ends", text))
        } else {
            unescape(p).map(|text| ("contains", text))
        }
    });
    match shaped {
        Some((op, text)) => row(token, op, text),
        None => row(token, "matches", v),
    }
}

/// The rows `src` stands for; `None` when it needs the text form.
pub fn parse(src: &str) -> Option<Simple> {
    if src.trim().is_empty() {
        return Some(Simple::default());
    }
    let (parts, any) = clauses(src.trim())?;
    let rows = parts.into_iter().map(parse_row).collect::<Option<Vec<_>>>()?;
    Some(Simple { rows, any })
}

#[cfg(test)]
mod tests {
    use edict_engine::template::{Condition, CounterValue, Lookup};
    use edict_engine::value::Value;
    use proptest::prelude::*;

    use super::*;

    fn row(token: &str, op: &'static str, value: &str) -> Row {
        Row { token: token.into(), op, value: value.into() }
    }

    #[test]
    fn every_comparison_round_trips_and_the_engine_accepts_it() {
        let rows = vec![
            row("ext", "is", "jpg"),
            row("ext", "is_not", "png"),
            row("ext", "one_of", "jpg, png, heic"),
            row("stem", "contains", "holi.day (1)"),
            row("stem", "starts", "IMG_"),
            row("stem", "ends", "-final"),
            row("stem", "matches", "^\\d{4}"),
            row("audio.year", "ge", "2000"),
            row("audio.year", "lt", "2010"),
            row("size", "gt", "1000000"),
            row("exif.date", "ge", "2024-01-01"),
            row("audio.artist", "has", ""),
            row("audio.album", "has_not", ""),
            row("stem", "is", "it's \\ here"),
        ];
        for any in [false, true] {
            let s = Simple { rows: rows.clone(), any };
            let text = write(&s);
            assert!(Condition::parse(&text).is_ok(), "{text}");
            assert_eq!(parse(&text).as_ref(), Some(&s), "{text}");
        }
        assert_eq!(write(&Simple { rows: vec![row("audio.year", "ge", "2000")], any: false }), "audio.year >= 2000");
        assert_eq!(write(&Simple { rows: vec![row("ext", "one_of", "jpg,png")], any: false }), "ext in ['jpg', 'png']");
    }

    #[test]
    fn hand_written_text_is_read_when_it_is_simple() {
        assert_eq!(parse(""), Some(Simple::default()));
        assert_eq!(
            parse("ext in ['jpg', \"png\"]"),
            Some(Simple { rows: vec![row("ext", "one_of", "jpg, png")], any: false })
        );
        assert_eq!(
            parse("exists(audio.disctotal) and audio.disctotal > 1"),
            Some(Simple {
                rows: vec![row("audio.disctotal", "has", ""), row("audio.disctotal", "gt", "1")],
                any: false
            })
        );
        assert_eq!(parse("stem ~ 'a|b'").unwrap().rows[0], row("stem", "matches", "a|b"));
        assert_eq!(parse("part.season == '1'").unwrap().rows[0], row("part.season", "is", "1"));
    }

    #[test]
    fn anything_else_stays_text() {
        for src in [
            "ext == 'jpg' and stem ~ 'x' or size > 3",
            "(ext == 'jpg')",
            "stem|lower == 'a'",
            "nope == 'x'",
            "ext == $kind",
            "audio.year",
            "ext == 'jpg' extra",
            "audio.artist contains 'x'",
            "audio.artist in ['Earth, Wind & Fire', 'ABBA']",
            "stem in ['']",
            "stem == ' a '",
            "part.month == 7",
        ] {
            assert_eq!(parse(src), None, "{src}");
        }
    }

    #[test]
    fn only_numbers_the_engine_reads_stand_without_quotes() {
        for (value, text) in [("7", "7"), ("-0.5", "-0.5"), (".5", "'.5'"), ("7.", "'7.'"), ("1e5", "'1e5'")] {
            let rows = Simple { rows: vec![row("size", "gt", value)], any: false };
            assert_eq!(write(&rows), format!("size > {text}"));
            assert!(Condition::parse(&write(&rows)).is_ok());
        }
    }

    /// A file for conditions: the same value for every token of a kind.
    struct File {
        text: Value,
        number: Value,
        date: Value,
        tz: jiff::tz::TimeZone,
    }

    impl Lookup for File {
        fn token(&self, name: &str) -> Value {
            if numeric(name) {
                self.number.clone()
            } else if is_date(name) {
                self.date.clone()
            } else {
                self.text.clone()
            }
        }
        fn param(&self, _name: &str) -> Option<Value> {
            None
        }
        fn counter(&self, _name: Option<&str>) -> Option<CounterValue> {
            None
        }
        fn tz(&self) -> &jiff::tz::TimeZone {
            &self.tz
        }
    }

    fn files() -> Vec<File> {
        let texts = ["", "a", "a, b", " a ", "7", "07", "1.5", "2024", "it's"].map(|t| Value::Str(t.into()));
        let numbers = [Value::Int(0), Value::Int(7), Value::Int(2024), Value::Float(1.5), Value::Missing];
        texts
            .into_iter()
            .chain([Value::Int(7), Value::Missing])
            .zip(numbers.into_iter().cycle())
            .enumerate()
            .map(|(i, (text, number))| File {
                text,
                number,
                date: Value::DateTime(jiff::civil::date(2024, 7, 1 + i as i8).in_tz("UTC").unwrap()),
                tz: jiff::tz::TimeZone::UTC,
            })
            .collect()
    }

    fn literals() -> impl Strategy<Value = String> {
        prop_oneof![
            "[a7 ,.'\\\\^$(]{0,4}".prop_map(|t| quote(&t)),
            "0?[0-9]{1,2}(\\.5)?",
            Just("2024".to_owned()),
            Just("'2024'".to_owned()),
            Just("'2024-07-03'".to_owned()),
        ]
    }

    fn clauses_text() -> impl Strategy<Value = String> {
        let token = prop::sample::select(vec!["stem", "ext", "part.month", "size", "audio.year", "modified"]);
        let sign = prop::sample::select(vec!["==", "!=", "<", "<=", ">", ">=", "~", "~ (?i)", "in"]);
        (token, sign, prop::collection::vec(literals(), 1..3)).prop_map(|(token, sign, values)| match sign {
            "in" => format!("{token} in [{}]", values.join(", ")),
            "~ (?i)" => format!("{token} ~ '(?i){}", quote(&values[0]).trim_start_matches('\'')),
            _ => format!("{token} {sign} {}", values[0]),
        })
    }

    proptest! {
        /// Whatever the rows show, writing them back keeps the meaning.
        #[test]
        fn rows_mean_the_same_as_the_text_they_were_read_from(
            parts in prop::collection::vec(clauses_text(), 1..3),
            any: bool,
        ) {
            let src = parts.join(if any { " or " } else { " and " });
            let (Ok(before), Some(rows)) = (Condition::parse(&src), parse(&src)) else { return Ok(()) };
            let text = write(&rows);
            let after = Condition::parse(&text).map_err(|e| TestCaseError::fail(format!("{text}: {e:?}")))?;
            for (i, f) in files().iter().enumerate() {
                prop_assert_eq!(before.eval(f), after.eval(f), "{} became {} (file {})", &src, &text, i);
            }
        }

        /// Any value typed into a row gives a condition the engine reads.
        #[test]
        fn typed_values_give_valid_conditions(
            token in prop::sample::select(vec!["stem", "size", "modified"]),
            value in "[a0-9e,.'\\\\ -]{0,6}",
        ) {
            for op in ops_for(token).iter().copied().filter(|op| *op != "matches") {
                let text = write(&Simple { rows: vec![row(token, op, &value)], any: false });
                prop_assert!(Condition::parse(&text).is_ok(), "{text}");
            }
        }
    }
}
