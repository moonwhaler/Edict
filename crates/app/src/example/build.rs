//! Recipes made from the parts of a wanted name.

use edict_engine::recipe::Recipe;
use edict_engine::steps::StepConfig;

use super::layout::{Layout, Needs, Split, group};
use super::reading::{Change, Part, write_format};
use crate::recipe_edit;

/// The pattern for `Part::Base`: the name, and apart from it a number at
/// its end (after a separator, up to six digits: longer ones end an id).
const BASE_PATTERN: &str = r"^(?<base>.*?)(?:[ ._\-]+(?<last>\d{1,6}))?$";

pub(super) fn quoted(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Text in a template, where braces have a meaning.
fn literal(s: &str) -> String {
    s.replace('{', "{{").replace('}', "}}")
}

fn recipe(counters: &[(Option<String>, i64)], steps: &[String]) -> Option<Recipe> {
    let mut text = String::from("schema = 1\nname = \"x\"\n");
    for (name, start) in counters {
        text.push_str("[[counter]]\n");
        if let Some(n) = name {
            text.push_str(&format!("name = {}\n", quoted(n)));
        }
        text.push_str(&format!("start = {start}\n"));
    }
    for s in steps {
        text.push_str(&format!("[[step]]\n{s}\n"));
    }
    Some(edict_engine::recipe::parse(&text).ok()?.recipe)
}

pub(super) fn step(toml: &str) -> Option<StepConfig> {
    recipe(&[], &[toml.to_owned()])?.steps.into_iter().next()
}

impl Needs {
    fn of(parts: &[Part]) -> Self {
        let mut needs = Self::default();
        for part in parts {
            match part {
                Part::Piece { nth, raw, .. } => needs.texts.push((*nth, *raw)),
                Part::NameDate { nth, order, format, .. } => {
                    needs.dates.push((*nth, *order, format.contains("%H")));
                }
                Part::Number { from: Some(n), .. } => needs.numbers.push(*n),
                _ => {}
            }
        }
        needs
    }
}

impl Change {
    /// The change as template filters.
    fn filters(self) -> String {
        let spaces = self.spaces.chars().map(|c| format!("|replace('{c}',' ')"));
        let case = Some(self.case).filter(|c| !c.is_empty()).map(|c| format!("|{c}"));
        spaces.chain(case).collect()
    }
}

/// A date of the current name, written from its parts.
fn name_date(layout: &Layout, nth: usize, format: &str) -> Option<String> {
    let (_, date) = layout.dates().find(|(n, _)| *n == nth)?;
    write_format(format, |code| {
        let part = |name: &str, how: &str| Some(format!("{{part.{}{how}}}", group(name, nth)));
        match code {
            'Y' if date.short_year() => Some(format!("20{}", part("year", ":02")?)),
            'Y' => part("year", ""),
            'y' if date.short_year() => part("year", ":02"),
            'y' => part("year", "|last(2)"),
            'm' => part("month", ":02"),
            'd' => part("day", ":02"),
            'H' => part("hour", ":02"),
            'M' => part("minute", ":02"),
            'S' => part("second", ":02"),
            _ => None,
        }
    })
}

/// One "Custom name" step that writes the whole name, after a step that
/// takes the needed pieces out of the current name. Numbers that count
/// become counters, starting so that this file gets its value. The text
/// that may grow (see `Layout::pattern`) loses the separators `respace`.
pub(super) fn as_template(
    index: usize,
    layout: &Layout,
    parts: &[Part],
    grow: Option<usize>,
    respace: &'static str,
) -> Option<Recipe> {
    let mut counters: Vec<(Option<String>, i64)> = Vec::new();
    let mut pattern = String::new();
    let based = parts.iter().any(|p| matches!(p, Part::Base(_)));
    for part in parts {
        let text = match part {
            Part::Lit(t) => literal(t),
            Part::Stem(change) => format!("{{stem{}}}", change.filters()),
            Part::Base(change) => format!("{{part.base{}}}", change.filters()),
            Part::Piece { nth, raw, change } => {
                let mut change = *change;
                if grow == Some(*nth) && change.spaces.is_empty() {
                    change.spaces = respace;
                }
                format!("{{part.{}{nth}{}}}", if *raw { "raw" } else { "text" }, change.filters())
            }
            Part::NameDate { nth, format, .. } => name_date(layout, *nth, format)?,
            Part::Date { token, format } => format!("{{{token}:{format}}}"),
            Part::Value(token) => format!("{{{token}}}"),
            Part::Number { text, value, from: Some(n) } => {
                let number = &layout.numbers[n - 1];
                let group = if based { "last" } else { &number.group };
                // Written anew: with these digits, or without leading zeros.
                let typed = (text.len() > value.to_string().len()).then_some(text.len());
                match typed.or(number.width.filter(|_| *text == number.text)) {
                    Some(width) => format!("{{part.{group}|num:0{width}}}"),
                    None => format!("{{part.{group}|num}}"),
                }
            }
            Part::Number { text, value, from: None } => {
                let start = *value as i64 - index as i64;
                let at = counters.iter().position(|(_, s)| *s == start).unwrap_or_else(|| {
                    // The first is the recipe's own counter; others get names.
                    let name = (!counters.is_empty()).then(|| ((b'a' + counters.len() as u8) as char).to_string());
                    counters.push((name, start));
                    counters.len() - 1
                });
                let name = counters[at].0.as_ref().map_or_else(|| "n".to_owned(), |n| format!("n.{n}"));
                format!("{{{name}:0{}}}", text.len())
            }
        };
        pattern.push_str(&text);
    }
    let find = if based { Some(BASE_PATTERN.to_owned()) } else { layout.pattern(&Needs::of(parts), grow) };
    let extract = find.map(|find| format!("type = \"extract\"\nwhat = \"pattern\"\npattern = {}", quoted(&find)));
    let template = format!("type = \"template\"\npattern = {}\nscope = \"stem\"", quoted(&pattern));
    recipe(&counters, &extract.into_iter().chain([template]).collect::<Vec<_>>())
}

/// Which word may hold more than one: none, the first or the last one taken.
/// Which it is only shows in names with more words than the example.
pub(super) fn growths(layout: &Layout, parts: &[Part]) -> Vec<Option<usize>> {
    let mut out = vec![None];
    if layout.split == Split::Words {
        let taken = || parts.iter().filter_map(|p| if let Part::Piece { nth, .. } = p { Some(*nth) } else { None });
        out.extend(taken().min().map(Some));
        out.extend(taken().max().map(Some));
        out.dedup();
    }
    out
}

const SEPARATORS: &[&str] = &[" - ", " ", "_", "-", ".", ", "];

/// Guided steps around the current name: change its case first, then add
/// what stands before it (nearest first) and what stands after it.
pub(super) fn as_steps(index: usize, segs: &[Part]) -> Option<Vec<StepConfig>> {
    let at = segs.iter().position(|s| matches!(s, Part::Stem(_)))?;
    if segs.iter().filter(|s| matches!(s, Part::Stem(_))).count() != 1 {
        return None;
    }
    let mut steps = Vec::new();
    let Part::Stem(change) = segs[at] else { return None };
    if !change.spaces.is_empty() {
        let separators = quoted(change.spaces);
        steps.push(step(&format!("type = \"clean\"\nsquare = false\ncurly = false\nseparators = {separators}"))?);
    }
    if !change.case.is_empty() {
        steps.push(step(&format!("type = \"case\"\nmode = \"{}\"", change.case))?);
    }
    // One addition: the piece, where it goes, and the separator between it
    // and the name so far.
    let mut add = |seg: &Part, position: &str, separator: &str| -> Option<()> {
        let sep = quoted(separator);
        let toml = match seg {
            Part::Lit(t) => {
                let text = if position == "start" { format!("{t}{separator}") } else { format!("{separator}{t}") };
                format!("type = \"insert\"\ntext = {}\nposition = \"{position}\"", quoted(&literal(&text)))
            }
            Part::Date { token, format } => {
                let source = if token == "modified" { "modified" } else { "taken" };
                format!(
                    "type = \"date\"\nsource = \"{source}\"\nformat = {}\nposition = \"{position}\"\nseparator = {sep}",
                    quoted(format)
                )
            }
            Part::Number { text, value, from: None } => {
                let start = *value as i64 - index as i64;
                format!(
                    "type = \"number\"\nstart = {start}\ndigits = {}\nposition = \"{position}\"\nseparator = {sep}",
                    text.len()
                )
            }
            Part::Value(token) => match recipe_edit::info_key(token) {
                Some(field) => {
                    format!("type = \"info\"\nfield = \"{field}\"\nposition = \"{position}\"\nseparator = {sep}")
                }
                None => {
                    let text = if position == "start" {
                        format!("{{{token}}}{separator}")
                    } else {
                        format!("{separator}{{{token}}}")
                    };
                    format!("type = \"insert\"\ntext = {}\nposition = \"{position}\"", quoted(&text))
                }
            },
            // Pieces of the name and its own numbers need a template.
            Part::Stem(_)
            | Part::Base(_)
            | Part::Piece { .. }
            | Part::NameDate { .. }
            | Part::Number { from: Some(_), .. } => return None,
        };
        steps.push(step(&toml)?);
        Some(())
    };
    // Before the name, from the name outwards: [piece][separator] pairs.
    let mut before: Vec<&Part> = segs[..at].iter().collect();
    while let Some(last) = before.pop() {
        match last {
            Part::Lit(t)
                if SEPARATORS.contains(&t.as_str()) && before.last().is_some_and(|s| !matches!(s, Part::Lit(_))) =>
            {
                let piece = before.pop()?;
                add(piece, "start", t)?;
            }
            other => add(other, "start", "")?,
        }
    }
    // After the name, outwards: [separator][piece] pairs.
    let mut after = segs[at + 1..].iter().peekable();
    while let Some(seg) = after.next() {
        match seg {
            Part::Lit(t)
                if SEPARATORS.contains(&t.as_str()) && after.peek().is_some_and(|s| !matches!(s, Part::Lit(_))) =>
            {
                let piece = after.next()?;
                add(piece, "end", t)?;
            }
            other => add(other, "end", "")?,
        }
    }
    (!steps.is_empty()).then_some(steps)
}
