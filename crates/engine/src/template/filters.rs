//! The filter registry. It is the single source for evaluation, validation
//! and the generated reference documentation.

use jiff::tz::TimeZone;

use super::{Arg, Lookup};
use crate::fault::Fault;
use crate::text;
use crate::value::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgKind {
    Text,
    Int,
}

pub struct FilterInfo {
    pub name: &'static str,
    pub args: &'static [ArgKind],
    /// How many of the trailing arguments may be omitted.
    pub optional: usize,
    pub signature: &'static str,
    pub doc: &'static str,
    pub example: &'static str,
}

use ArgKind::{Int, Text};

pub const FILTERS: &[FilterInfo] = &[
    FilterInfo {
        name: "lower",
        args: &[],
        optional: 0,
        signature: "lower",
        doc: "Lower case.",
        example: "{audio.title|lower}",
    },
    FilterInfo {
        name: "upper",
        args: &[],
        optional: 0,
        signature: "upper",
        doc: "Upper case.",
        example: "{ext|upper}",
    },
    FilterInfo {
        name: "title",
        args: &[],
        optional: 0,
        signature: "title",
        doc: "Capitalise every word, lower-case the rest. Episode codes, Roman numerals and words such as \"DNA\" or \"iPhone\" stay.",
        example: "{audio.album|title}",
    },
    FilterInfo {
        name: "sentence",
        args: &[],
        optional: 0,
        signature: "sentence",
        doc: "Capitalise the first letter, lower-case the rest.",
        example: "{stem|sentence}",
    },
    FilterInfo {
        name: "trim",
        args: &[],
        optional: 0,
        signature: "trim",
        doc: "Remove spaces at both ends.",
        example: "{audio.artist|trim}",
    },
    FilterInfo {
        name: "collapse",
        args: &[],
        optional: 0,
        signature: "collapse",
        doc: "Turn runs of whitespace into single spaces and trim.",
        example: "{stem|collapse}",
    },
    FilterInfo {
        name: "replace",
        args: &[Text, Text],
        optional: 0,
        signature: "replace(find, with)",
        doc: "Replace every occurrence of a text.",
        example: "{stem|replace('_', ' ')}",
    },
    FilterInfo {
        name: "remove",
        args: &[Text],
        optional: 0,
        signature: "remove(text)",
        doc: "Remove every occurrence of a text.",
        example: "{stem|remove(' (copy)')}",
    },
    FilterInfo {
        name: "default",
        args: &[Text],
        optional: 0,
        signature: "default(text)",
        doc: "Use `text` when the value is empty. (A missing value needs `??` instead.)",
        example: "{audio.album|default('Unknown')}",
    },
    FilterInfo {
        name: "first",
        args: &[Int],
        optional: 0,
        signature: "first(n)",
        doc: "The first n characters.",
        example: "{audio.artist|first(1)}",
    },
    FilterInfo {
        name: "last",
        args: &[Int],
        optional: 0,
        signature: "last(n)",
        doc: "The last n characters.",
        example: "{stem|last(4)}",
    },
    FilterInfo {
        name: "lpad",
        args: &[Int, Text],
        optional: 1,
        signature: "lpad(width, char=' ')",
        doc: "Pad on the left to a minimum width.",
        example: "{audio.disc|lpad(2, '0')}",
    },
    FilterInfo {
        name: "rpad",
        args: &[Int, Text],
        optional: 1,
        signature: "rpad(width, char=' ')",
        doc: "Pad on the right to a minimum width.",
        example: "{stem|rpad(10, '_')}",
    },
    FilterInfo {
        name: "num",
        args: &[],
        optional: 0,
        signature: "num",
        doc: "The leading whole number of a text (\"03/12\" becomes 3).",
        example: "{audio.comment|num:02}",
    },
    FilterInfo {
        name: "roman",
        args: &[],
        optional: 0,
        signature: "roman",
        doc: "A number as lower-case Roman numerals (1 to 3999).",
        example: "{n|roman|upper}",
    },
    FilterInfo {
        name: "alpha",
        args: &[],
        optional: 0,
        signature: "alpha",
        doc: "A number as letters: 1 = a, 26 = z, 27 = aa.",
        example: "{n|alpha}",
    },
    FilterInfo {
        name: "ascii",
        args: &[],
        optional: 0,
        signature: "ascii",
        doc: "Transliterate to plain ASCII: \"Ä\" becomes \"A\", \"ß\" \"ss\", \"北京\" \"Bei Jing\".",
        example: "{audio.artist|ascii}",
    },
    FilterInfo {
        name: "lookup",
        args: &[Text],
        optional: 0,
        signature: "lookup(table)",
        doc: "Replace the value with its entry in a recipe `[[lookup]]` table. No entry: missing (use `??` for a fallback).",
        example: "{audio.artist|lookup('artists') ?? audio.artist}",
    },
    FilterInfo {
        name: "format",
        args: &[Text],
        optional: 0,
        signature: "format(spec)",
        doc: "A date as text in a strftime format; useful in conditions.",
        example: "{exif.date|format('%Y')}",
    },
    FilterInfo {
        name: "utc",
        args: &[],
        optional: 0,
        signature: "utc",
        doc: "A date/time converted to UTC (dates use local time by default).",
        example: "{modified|utc:%H%M}",
    },
];

pub fn find(name: &str) -> Option<&'static FilterInfo> {
    FILTERS.iter().find(|f| f.name == name)
}

/// Existence, argument count and argument types.
pub fn check(name: &str, args: &[Arg]) -> Result<(), Fault> {
    let Some(info) = find(name) else {
        return Err(Fault::UnknownFilter(name.to_owned()));
    };
    let max = info.args.len();
    let min = max - info.optional;
    if args.len() < min || args.len() > max {
        return Err(Fault::FilterArguments { name: info.name, signature: info.signature });
    }
    for (a, k) in args.iter().zip(info.args) {
        let ok = matches!((a, k), (Arg::Str(_), Text) | (Arg::Int(_), Int));
        if !ok {
            return Err(Fault::FilterArguments { name: info.name, signature: info.signature });
        }
    }
    Ok(())
}

fn text_arg(args: &[Arg], i: usize, default: &str) -> String {
    match args.get(i) {
        Some(Arg::Str(s)) => s.clone(),
        Some(Arg::Int(n)) => n.to_string(),
        Some(Arg::Float(f)) => f.to_string(),
        None => default.to_owned(),
    }
}

fn int_arg(args: &[Arg], i: usize) -> i64 {
    match args.get(i) {
        Some(Arg::Int(n)) => *n,
        _ => 0,
    }
}

fn pad(s: &str, width: i64, fill: &str, left: bool) -> String {
    let len = text::grapheme_len(s) as i64;
    let fill = fill.chars().next().unwrap_or(' ');
    if len >= width {
        return s.to_owned();
    }
    let padding: String = std::iter::repeat_n(fill, (width - len) as usize).collect();
    if left { format!("{padding}{s}") } else { format!("{s}{padding}") }
}

fn replace(s: &str, find: &str, with: &str) -> String {
    if find.is_empty() {
        return s.to_owned();
    }
    text::edit_composed(s, |s| s.replace(&*text::nfc(find), with))
}

/// Applies a filter. Arguments were validated by [`check`].
pub fn apply(name: &str, v: Value, args: &[Arg], lookup: &dyn Lookup) -> Result<Value, Fault> {
    let s = || v.to_string();
    Ok(match name {
        "lower" => Value::Str(s().to_lowercase()),
        "upper" => Value::Str(s().to_uppercase()),
        "title" => Value::Str(text::title_case(&s())),
        "sentence" => Value::Str(text::sentence_case(&s())),
        "trim" => Value::Str(s().trim().to_owned()),
        "collapse" => Value::Str(text::collapse_whitespace(&s())),
        "replace" => Value::Str(replace(&s(), &text_arg(args, 0, ""), &text_arg(args, 1, ""))),
        "remove" => Value::Str(replace(&s(), &text_arg(args, 0, ""), "")),
        "default" => {
            if s().is_empty() {
                Value::Str(text_arg(args, 0, ""))
            } else {
                v
            }
        }
        "first" => Value::Str(text::slice(&s(), None, Some(int_arg(args, 0).max(0)))),
        "last" => {
            let n = int_arg(args, 0).max(0);
            if n == 0 { Value::Str(String::new()) } else { Value::Str(text::slice(&s(), Some(-n), None)) }
        }
        "lpad" => Value::Str(pad(&s(), int_arg(args, 0), &text_arg(args, 1, " "), true)),
        "rpad" => Value::Str(pad(&s(), int_arg(args, 0), &text_arg(args, 1, " "), false)),
        "num" => match &v {
            Value::Int(_) => v,
            Value::Float(f) => Value::Int(f.trunc() as i64),
            _ => {
                let text = s();
                let t = text.trim_start();
                let digits: String = t.chars().take_while(char::is_ascii_digit).collect();
                digits.parse::<i64>().map(Value::Int).map_err(|_| Fault::NoLeadingNumber(text))?
            }
        },
        "roman" => Value::Str(text::roman(v.as_int().ok_or_else(|| Fault::NotANumber(v.to_string()))?)),
        "alpha" => Value::Str(text::alpha(v.as_int().ok_or_else(|| Fault::NotANumber(v.to_string()))?)),
        "ascii" => Value::Str(text::ascii(&s(), "_")),
        "lookup" => {
            let table = text_arg(args, 0, "");
            let t = lookup.table(&table).ok_or_else(|| Fault::UnknownTable(table.clone()))?;
            t.get(&text::nfc(&s())).map_or(Value::Missing, |found| Value::Str(found.to_owned()))
        }
        "format" => match &v {
            Value::DateTime(z) => Value::Str(
                jiff::fmt::strtime::format(text_arg(args, 0, "").as_bytes(), z)
                    .map_err(|e| Fault::DateFormat(e.to_string()))?,
            ),
            other => return Err(Fault::NotADate(other.to_string())),
        },
        "utc" => match v {
            Value::DateTime(z) => Value::DateTime(z.with_time_zone(TimeZone::UTC)),
            other => return Err(Fault::NotADate(other.to_string())),
        },
        other => return Err(Fault::UnknownFilter(other.to_owned())),
    })
}
