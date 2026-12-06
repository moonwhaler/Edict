//! Conditions as rows: "the extension · is one of · jpg, png". The builder
//! reads and writes the same text the engine parses, so a recipe file never
//! knows which way a condition was made. Text it can't show as rows (brackets,
//! "and" mixed with "or", filters) simply stays text.

use edict_engine::tokens;
use edict_engine::value::ValueKind;

/// The comparisons the builder offers, by id.
pub const TEXT_OPS: &[&str] = &["is", "is_not", "one_of", "contains", "starts", "ends", "matches", "has", "has_not"];
pub const NUMBER_OPS: &[&str] = &["is", "is_not", "lt", "le", "gt", "ge", "has", "has_not"];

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

fn literal(token: &str, value: &str) -> String {
    let v = value.trim();
    if numeric(token) && v.parse::<f64>().is_ok() { v.to_owned() } else { quote(v) }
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

/// A quoted text or a plain number at the start of `s`; returns it and the rest.
fn value(s: &str) -> Option<(String, &str)> {
    let s = s.trim_start();
    let first = s.chars().next()?;
    if first == '\'' || first == '"' {
        let mut out = String::new();
        let mut chars = s[1..].char_indices();
        while let Some((i, c)) = chars.next() {
            match c {
                '\\' => out.push(chars.next()?.1),
                c if c == first => return Some((out, &s[i + 2..])),
                c => out.push(c),
            }
        }
        return None;
    }
    let end = s.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-')).unwrap_or(s.len());
    (end > 0 && s[..end].parse::<f64>().is_ok()).then(|| (s[..end].to_owned(), &s[end..]))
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
            items.push(v);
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
    match sign {
        "==" => row(token, "is", v),
        "!=" => row(token, "is_not", v),
        "<" => row(token, "lt", v),
        "<=" => row(token, "le", v),
        ">" => row(token, "gt", v),
        ">=" => row(token, "ge", v),
        _ => {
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
    use edict_engine::template::Condition;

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
        assert_eq!(parse("part.season == 1").unwrap().rows[0], row("part.season", "is", "1"));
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
        ] {
            assert_eq!(parse(src), None, "{src}");
        }
    }
}
