//! The wanted name read as a row of parts: text typed as it is, the current
//! name or a piece of it, a date or value of the file, and numbers.

use super::layout::{DateText, Layout, NameNumber, Order, Role, Split, date_at, is_sep, is_year};
use super::{Facts, Note};

/// Readings tried for one name; more only repeat unlikely ones.
const MAX_READINGS: usize = 48;

/// The formats a date in the current name may be written anew in; a time
/// stands apart from it.
const NAME_DATES: &[&str] = &[
    "%Y-%m-%d", "%Y%m%d", "%Y_%m_%d", "%Y.%m.%d", "%Y %m %d", "%d.%m.%Y", "%d-%m-%Y", "%d_%m_%Y", "%d %m %Y",
    "%m-%d-%Y", "%m.%d.%Y", "%m_%d_%Y", "%d%m%Y", "%d.%m.%y", "%d-%m-%y", "%y-%m-%d", "%y%m%d", "%Y-%m", "%Y_%m",
    "%Y.%m", "%m-%Y", "%m.%Y", "%Y",
];
const NAME_TIMES: &[&str] = &["%H.%M.%S", "%H-%M-%S", "%H_%M_%S", "%H%M%S", "%H.%M", "%H-%M", "%H%M"];

/// What a number in the wanted name stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Use {
    /// The n-th number of the current name (from 1), written anew.
    Source(usize),
    /// A running count over the files.
    Counter,
    /// These digits, for every file.
    Fixed,
}

/// How a text of the current name is changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Change {
    /// Characters that become spaces.
    pub spaces: &'static str,
    /// "lower", "upper", "title", "sentence", or as it is.
    pub case: &'static str,
}

impl Change {
    /// Every change tried, the plainest first.
    fn all(spaces: &'static str) -> impl Iterator<Item = Change> {
        [spaces, "_.", "_.-"]
            .into_iter()
            .flat_map(|spaces| ["", "lower", "upper", "title", "sentence"].map(|case| Change { spaces, case }))
    }

    fn apply(self, text: &str) -> String {
        let text = text.replace(|c| self.spaces.contains(c), " ");
        match self.case {
            "lower" => text.to_lowercase(),
            "upper" => text.to_uppercase(),
            "title" => edict_engine::text::title_case(&text),
            "sentence" => edict_engine::text::sentence_case(&text),
            _ => text,
        }
    }
}

/// A part of the wanted name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Part {
    Lit(String),
    /// The whole current name.
    Stem(Change),
    /// The current name without a number at its end ("…-0", "… 12"); for a
    /// name without such an end, the whole name.
    Base(Change),
    /// The n-th text of the current name, with the separators around it
    /// (`raw`) or without.
    Piece {
        nth: usize,
        raw: bool,
        change: Change,
    },
    /// The n-th date of the current name.
    NameDate {
        nth: usize,
        order: Order,
        format: &'static str,
        text: String,
    },
    /// A date of the file.
    Date {
        token: String,
        format: String,
    },
    Value(String),
    /// A number of the current name (from 1), or a running count.
    Number {
        text: String,
        value: u64,
        from: Option<usize>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Seg {
    Is(Part),
    /// Digits as typed, and what they may stand for, likeliest first.
    Number {
        text: String,
        value: u64,
        uses: Vec<Use>,
    },
}

impl Seg {
    /// Whether it may stand for a piece of the current name.
    pub fn takes_from_name(&self) -> bool {
        match self {
            Seg::Is(part) => matches!(part, Part::Piece { .. } | Part::NameDate { .. }),
            Seg::Number { uses, .. } => uses.iter().any(|u| matches!(u, Use::Source(_))),
        }
    }
}

/// How the wanted name is matched against the current one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    /// The longest pieces win, as typed.
    Loose,
    /// A piece may not end inside a number or a word of the wanted name.
    Strict,
    /// The name without the number at its end, where it has one.
    Base,
}

/// The name without the number at its end, if it has one (after a separator,
/// up to six digits: longer ones end an id).
fn base_of<'a>(stem: &'a str, layout: &Layout) -> Option<&'a str> {
    let number = layout.ends_with_number().filter(|n| n.len() <= 6)?;
    Some(stem[..stem.len() - number.len()].trim_end_matches(is_sep)).filter(|b| !b.is_empty())
}

fn role(before: &str, digits: &str, after: &str, season_seen: bool) -> Role {
    let prev = before.chars().next_back();
    let prev2 = before.chars().rev().nth(1);
    let free = |c: Option<char>| !c.is_some_and(char::is_alphanumeric);
    let next_is = |letter: char| {
        let rest = after.trim_start_matches(is_sep);
        let mut it = rest.chars();
        it.next().is_some_and(|c| c.eq_ignore_ascii_case(&letter)) && it.next().is_some_and(|c| c.is_ascii_digit())
    };
    match prev {
        Some('s' | 'S') if free(prev2) && next_is('e') => Role::Season,
        Some('e' | 'E' | 'x' | 'X') if season_seen => Role::Episode,
        _ if free(prev) && digits.len() <= 2 && after.starts_with(['x', 'X']) && next_is('x') => Role::Season,
        Some(c) if c.is_alphabetic() => Role::Word,
        _ => Role::Plain,
    }
}

/// The separators of the current name that a text taken from it loses: the
/// wanted name has none of them, so other names should lose theirs too, even
/// where the example's text is a single word.
pub(super) fn respace(stem: &str, wanted: &str) -> &'static str {
    let has = |text: &str, chars: &str| text.contains(|c| chars.contains(c));
    match () {
        _ if stem.contains(' ') => "",
        _ if has(stem, "_.") && !has(wanted, "_.") => "_.",
        _ if !has(stem, "_.") && has(stem, "-") && !has(wanted, "_.-") => "_.-",
        _ => "",
    }
}

/// A date format with each of its %-codes replaced by what `code` gives.
pub(super) fn write_format(format: &str, code: impl Fn(char) -> Option<String>) -> Option<String> {
    let mut out = String::new();
    let mut chars = format.chars();
    while let Some(c) = chars.next() {
        if c == '%' { out.push_str(&code(chars.next()?)?) } else { out.push(c) }
    }
    Some(out)
}

/// A date of the current name, written anew.
fn write_date(format: &str, date: &DateText, order: Order) -> Option<String> {
    let (month, day) = date.month_day(order);
    let year = date.year.as_str();
    write_format(format, |code| {
        Some(match code {
            'Y' if date.short_year() => format!("20{year}"),
            'Y' => year.to_owned(),
            'y' => year[year.len() - 2..].to_owned(),
            'm' => month.to_owned(),
            'd' => day.to_owned(),
            _ => date.time.as_ref()?["HMS".find(code)?].clone(),
        })
    })
}

/// A text the wanted name may hold, and what it is.
struct Known {
    text: String,
    part: Part,
    /// It must not start or end inside a word or a number.
    apart: bool,
}

/// Everything known about the file that may stand in the wanted name. Of
/// equal texts the first counts.
fn known(facts: &Facts, wanted: &str, layout: &Layout, base: Option<&str>) -> Vec<Known> {
    let runs = layout.split == Split::Runs;
    let mut out = Vec::new();
    let mut add = |text: String, part: Part, apart: bool| {
        if !text.is_empty() && wanted.contains(text.as_str()) {
            out.push(Known { text, part, apart });
        }
    };
    for (nth, date) in layout.dates() {
        for &order in &date.orders {
            for format in NAME_DATES.iter().chain(NAME_TIMES) {
                if let Some(text) = write_date(format, date, order) {
                    add(text.clone(), Part::NameDate { nth, order, format, text }, true);
                }
            }
        }
    }
    for (token, format, text) in &facts.dates {
        // A year that stands in the name is meant as that one.
        if text.len() >= 4 && !layout.numbers.iter().any(|n| n.text == *text) {
            add(text.clone(), Part::Date { token: token.clone(), format: format.clone() }, false);
        }
    }
    let whole = base.unwrap_or(&facts.stem);
    if whole.len() >= 2 {
        for change in Change::all("") {
            add(change.apply(whole), if base.is_some() { Part::Base(change) } else { Part::Stem(change) }, false);
        }
    }
    // Instead of the pieces of the name.
    if base.is_none() {
        let respace = respace(&facts.stem, wanted);
        for (nth, text) in layout.texts() {
            let trimmed = if runs { text.trim_matches(is_sep) } else { text };
            let letters = trimmed.chars().count();
            if runs && text.chars().count() >= 2 {
                for change in Change::all("") {
                    add(change.apply(text), Part::Piece { nth, raw: true, change }, false);
                }
            }
            if !runs || (letters >= 2 && trimmed != text) {
                for change in Change::all(respace) {
                    add(change.apply(trimmed), Part::Piece { nth, raw: false, change }, !runs);
                }
            }
        }
    }
    for (token, text) in &facts.values {
        if text.chars().count() >= 2 {
            add(text.clone(), Part::Value(token.clone()), false);
        }
    }
    out
}

/// Whether two characters next to each other belong to one word or number.
fn joined(a: Option<char>, b: Option<char>) -> bool {
    let both = |of: fn(char) -> bool| a.is_some_and(of) && b.is_some_and(of);
    both(char::is_alphabetic) || both(|c| c.is_ascii_digit())
}

fn numbers_in(text: &str) -> impl Iterator<Item = u64> {
    text.split(|c: char| !c.is_ascii_digit()).filter_map(|digits| digits.parse().ok())
}

/// A number of the wanted name.
struct Typed<'a> {
    digits: &'a str,
    value: u64,
    role: Role,
    /// How often the wanted name has this value, and how often before.
    times: usize,
    nth: usize,
    /// Of the current name, only the number at its end can be meant.
    last_only: bool,
}

/// What the digits of the wanted name may stand for, likeliest first.
fn uses(typed: &Typed, index: usize, numbers: &[NameNumber]) -> Vec<Use> {
    let Typed { digits, value, role, .. } = *typed;
    // The same number stands in the current name: most likely it is meant.
    // Where it stands there more than once, the ones typed are the last of
    // them, in order; in an episode, the one in the same place.
    let mut same: Vec<(usize, &NameNumber)> = (1..)
        .zip(numbers)
        .filter(|(n, number)| number.text.parse() == Ok(value) && (!typed.last_only || *n == numbers.len()))
        .collect();
    let place = (same.len().saturating_sub(typed.times) + typed.nth).min(same.len().saturating_sub(1));
    let meant = same.get(place).map(|(n, _)| *n);
    same.reverse();
    same.sort_by_key(|(n, number)| (number.role != role, Some(*n) != meant));
    let season = same.first().is_some_and(|(_, number)| number.role == Role::Season);
    let from_name: Vec<Use> = same.iter().map(|(n, _)| Use::Source(*n)).collect();
    // "E01", "T007": padded like a count. "mp3", "x264": part of the word.
    let padded = digits.starts_with('0') && digits.len() > 1;
    // Too small for the file's place, counting would start below zero.
    let counts = value >= index as u64 && (role != Role::Word || padded) && !is_year(digits);
    if digits.len() > 9 {
        [from_name, vec![Use::Fixed]].concat()
    } else if role == Role::Season && !season {
        [vec![Use::Fixed], from_name, vec![Use::Counter]].concat()
    } else if counts {
        [from_name, vec![Use::Counter, Use::Fixed]].concat()
    } else {
        [from_name, vec![Use::Fixed, Use::Counter]].concat()
    }
}

/// Reads the wanted stem left to right, taking at each place the longest
/// piece that is a date, the current name or a part of it, one of the file's
/// values or a number; anything else is text to keep as typed.
pub(super) fn segments(facts: &Facts, wanted: &str, layout: &Layout, mode: Mode) -> Vec<Seg> {
    let base = if mode == Mode::Base { base_of(&facts.stem, layout) } else { None };
    let known = known(facts, wanted, layout, base);
    let is_digit = |c: char| c.is_ascii_digit();
    let mut out: Vec<Seg> = Vec::new();
    let mut lit = String::new();
    let mut rest = wanted;
    let mut season_seen = false;
    while let Some(c) = rest.chars().next() {
        let before = &wanted[..wanted.len() - rest.len()];
        let fits = |k: &&Known| {
            let Some(after) = rest.strip_prefix(k.text.as_str()) else { return false };
            let end = k.text.chars().next_back();
            let cuts = mode != Mode::Loose && k.text.ends_with(is_digit) && after.starts_with(is_digit);
            let inside = k.apart && (joined(before.chars().next_back(), Some(c)) || joined(end, after.chars().next()));
            !cuts && !inside
        };
        // The longest piece wins; of equal ones, the first.
        let best = known.iter().filter(fits).rev().max_by_key(|k| k.text.len());
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let (len, seg) = if let Some(k) = best {
            (k.text.len(), Seg::Is(k.part.clone()))
        } else if let Some((len, _)) = date_at(rest).filter(|_| !before.ends_with(is_digit)) {
            // A date the file knows nothing of: not numbers to count with.
            lit.push_str(&rest[..len]);
            rest = &rest[len..];
            continue;
        } else if (1..=18).contains(&digits)
            && let Ok(value) = rest[..digits].parse::<u64>()
        {
            let text = &rest[..digits];
            let role = role(before, text, &rest[digits..], season_seen);
            season_seen = role == Role::Season;
            let times = |text: &str| numbers_in(text).filter(|n| *n == value).count();
            let typed = Typed {
                digits: text,
                value,
                role,
                times: times(wanted),
                nth: times(before),
                last_only: base.is_some(),
            };
            let uses = uses(&typed, facts.index, &layout.numbers);
            (digits, Seg::Number { text: text.to_owned(), value, uses })
        } else {
            lit.push(c);
            rest = &rest[c.len_utf8()..];
            continue;
        };
        if !lit.is_empty() {
            out.push(Seg::Is(Part::Lit(std::mem::take(&mut lit))));
        }
        out.push(seg);
        rest = &rest[len..];
    }
    if !lit.is_empty() {
        out.push(Seg::Is(Part::Lit(lit)));
    }
    out
}

/// One reading: for every number, which of its uses is taken. Likeliest
/// first: the fewer second and third choices, the earlier.
pub(super) fn readings(segs: &[Seg]) -> Vec<Vec<usize>> {
    let mut sizes: Vec<usize> =
        segs.iter().filter_map(|s| if let Seg::Number { uses, .. } = s { Some(uses.len()) } else { None }).collect();
    // Many numbers: only the likelier uses of the later ones.
    while sizes.iter().product::<usize>() > 4 * MAX_READINGS {
        match sizes.iter().rposition(|s| *s > 1) {
            Some(i) => sizes[i] -= 1,
            None => break,
        }
    }
    let mut all: Vec<Vec<usize>> = vec![Vec::new()];
    for size in &sizes {
        all = all.into_iter().flat_map(|r| (0..*size).map(move |i| [r.clone(), vec![i]].concat())).collect();
    }
    all.sort_by_key(|r| (r.iter().sum::<usize>(), r.iter().filter(|i| **i > 0).count()));
    all.truncate(MAX_READINGS);
    all
}

/// The parts with their numbers decided, and what to tell the user about them.
pub(super) fn decide(segs: &[Seg], reading: &[usize], index: usize) -> (Vec<Part>, Vec<Note>) {
    let mut picks = reading.iter();
    let mut parts: Vec<Part> = Vec::new();
    let mut notes = Vec::new();
    for seg in segs {
        let part = match seg {
            Seg::Is(part) => {
                if let Part::NameDate { format, text, .. } = part {
                    let kind = if format.contains("%H") { "time" } else { "date" };
                    notes.push(Note { text: text.clone(), kind, start: 0 });
                }
                part.clone()
            }
            Seg::Number { text, value, uses } => {
                let number = |from| Part::Number { text: text.clone(), value: *value, from };
                let (part, kind, start) = match uses[picks.next().copied().unwrap_or(0)] {
                    Use::Source(n) => (number(Some(n)), "name", 0),
                    Use::Counter => (number(None), "count", *value as i64 - index as i64),
                    Use::Fixed => (Part::Lit(text.clone()), "fixed", 0),
                };
                notes.push(Note { text: text.clone(), kind, start });
                part
            }
        };
        // Text next to text is one text.
        match (parts.last_mut(), part) {
            (Some(Part::Lit(a)), Part::Lit(b)) => a.push_str(&b),
            (_, p) => parts.push(p),
        }
    }
    (parts, notes)
}

/// How much of the typed text stands in the current name but is not taken
/// from there: a sign that the reading misses what is meant.
pub(super) fn missed(stem: &str, parts: &[Part]) -> usize {
    fn words(text: &str) -> impl Iterator<Item = String> {
        let number = |w: &str| w.bytes().all(|b| b.is_ascii_digit());
        text.split(|c: char| !c.is_alphanumeric())
            .filter(move |w| w.chars().count() >= if number(w) { 3 } else { 2 })
            .map(str::to_lowercase)
    }
    let current: Vec<String> = words(stem).collect();
    let typed = parts.iter().filter_map(|p| if let Part::Lit(t) = p { Some(t) } else { None });
    typed.flat_map(|t| words(t)).filter(|w| current.contains(w)).count()
}
