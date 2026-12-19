//! Rename by example: from one file's current name, what is known about the
//! file, and the name the user wants for it, work out recipes that produce
//! that name. Every proposal is a guess until it is checked against the
//! file (the caller does that by running it); this module only reads text.
//!
//! A wanted name is read as a row of pieces: text typed as it is, the
//! current name or a part of it, a date or value of the file, and numbers.
//! A number can mean three things (the number already in the name, a
//! running count, or just those digits), so every reading is proposed, the
//! likeliest first; the caller shows what each does to the other files.

use edict_engine::recipe::Recipe;
use edict_engine::steps::StepConfig;

use crate::recipe_edit;

/// Readings tried for one name; more only repeat unlikely ones.
const MAX_READINGS: usize = 48;

/// Characters that separate the parts of a name.
const SEP_CLASS: &str = r"[ ._\-]*";

/// What is known about the example file.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    /// Current name without extension, and the extension.
    pub stem: String,
    pub ext: String,
    /// The file's place in the list, counted from 0.
    pub index: usize,
    /// Values the file has: (token, text), e.g. ("audio.artist", "Miles Davis").
    pub values: Vec<(String, String)>,
    /// The file's dates in every format tried: (token, format, text).
    pub dates: Vec<(String, String, String)>,
}

/// What a number in the wanted name stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Use {
    /// The n-th number of the current name (from 1), written anew.
    Source(usize),
    /// A running count over the files.
    Counter,
    /// These digits, for every file.
    Fixed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Seg {
    Lit(String),
    /// The current name: as it is, or changed ("lower", "upper", "title", "spaces").
    Stem(&'static str),
    /// The n-th run of text of the current name (between its numbers),
    /// with the separators around it (`raw`) or without.
    Piece {
        nth: usize,
        raw: bool,
        change: &'static str,
    },
    /// The current name without a number at its end ("…-0", "… 12"), in
    /// any case; for a name without such an end, the whole name.
    Base(&'static str),
    Date {
        token: String,
        format: String,
    },
    Value(String),
    /// Digits as typed, and what they may stand for, likeliest first.
    Number {
        text: String,
        value: u64,
        uses: Vec<Use>,
    },
}

/// How a proposal is built: as steps a beginner can read, or as one template.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Steps,
    Template,
    /// Like the template, but all digits are kept as typed.
    FixedNumbers,
}

/// What one number of the wanted name became: the digits typed, how they
/// are read ("name", "count", "fixed"), and the count's start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub text: String,
    pub kind: &'static str,
    pub start: i64,
}

#[derive(Debug, Clone)]
pub struct Proposal {
    pub shape: Shape,
    /// The steps and, when numbers count, the counters.
    pub recipe: Recipe,
    pub notes: Vec<Note>,
}

/// Splits a wanted name into its stem and the extension typed with it: the
/// file's own (in any case), or another one it changes to. None for a file
/// without one, and when the typed name ends without an extension.
fn split<'a>(wanted: &'a str, ext: &str) -> (&'a str, Option<&'a str>) {
    if ext.is_empty() {
        return (wanted, None);
    }
    let own = wanted.len().checked_sub(ext.len() + 1).and_then(|at| wanted.split_at_checked(at));
    if let Some((stem, end)) = own
        && !stem.is_empty()
        && end.strip_prefix('.').is_some_and(|e| e.eq_ignore_ascii_case(ext))
    {
        return (stem, Some(&end[1..]));
    }
    match wanted.rsplit_once('.') {
        Some((stem, e)) if !stem.is_empty() && looks_like_extension(e) => (stem, Some(e)),
        _ => (wanted, None),
    }
}

/// "jpeg", "MP3" and "7z" do; the ends of "v1.5" and "Mr.Smith" don't.
fn looks_like_extension(e: &str) -> bool {
    let letters = || e.chars().filter(|c| c.is_alphabetic());
    e.len() <= 5
        && e.chars().all(char::is_alphanumeric)
        && letters().next().is_some()
        && (letters().all(char::is_lowercase) || letters().all(char::is_uppercase))
}

/// The whole name meant by `typed`: without an extension, the file keeps its own.
pub fn full_name(typed: &str, ext: &str) -> String {
    let typed = typed.trim();
    if typed.is_empty() || ext.is_empty() || split(typed, ext).1.is_some() {
        typed.to_owned()
    } else {
        format!("{typed}.{ext}")
    }
}

/// Marks the characters of ids and hashes ("0a31cf50-6f01-421f-…"): their
/// digits are not numbers anybody counts with, so they are read as text.
fn hash_mask(stem: &str) -> Vec<bool> {
    let chars: Vec<char> = stem.chars().collect();
    // Runs of letters and digits, as (start, end).
    let mut tokens: Vec<(usize, usize)> = Vec::new();
    let mut start = None;
    for (i, c) in chars.iter().enumerate() {
        match (c.is_alphanumeric(), start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                tokens.push((s, i));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        tokens.push((s, chars.len()));
    }
    let digits = |&(s, e): &(usize, usize)| chars[s..e].iter().all(char::is_ascii_digit);
    // Hex with letters and digits mixed: a piece of a hash.
    let mixed = |&(s, e): &(usize, usize)| {
        let t = &chars[s..e];
        t.iter().all(char::is_ascii_hexdigit)
            && t.iter().any(char::is_ascii_digit)
            && t.iter().any(|c| c.is_alphabetic())
    };
    let hashes: Vec<bool> = tokens.iter().map(mixed).collect();
    let is_hash =
        hashes.iter().filter(|h| **h).count() >= 2 || tokens.iter().zip(&hashes).any(|(t, h)| *h && t.1 - t.0 >= 8);
    let mut mask = vec![false; chars.len()];
    if !is_hash {
        return mask;
    }
    for (i, token) in tokens.iter().enumerate() {
        // All-digit groups inside the id belong to it; a number at its end
        // ("…-0", "…-0004") does not.
        let inside = i > 0 && hashes[i - 1] && hashes.get(i + 1).copied().unwrap_or(false);
        let long = token.1 - token.0 >= 8 && (i > 0 && hashes[i - 1]);
        if hashes[i] || (digits(token) && (inside || long)) {
            mask[token.0..token.1].fill(true);
        }
    }
    mask
}

/// The current name as its numbers (true) and the text around them.
/// Digits inside ids and hashes are text.
fn chunks(stem: &str) -> Vec<(bool, String)> {
    let mask = hash_mask(stem);
    let mut out: Vec<(bool, String)> = Vec::new();
    for (i, c) in stem.chars().enumerate() {
        let digit = c.is_ascii_digit() && !mask[i];
        match out.last_mut() {
            Some((d, text)) if *d == digit => text.push(c),
            _ => out.push((digit, c.to_string())),
        }
    }
    out
}

/// How the wanted name is matched against the current one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// The longest pieces win, as typed.
    Loose,
    /// A piece may not end inside a number of the wanted name.
    Strict,
    /// The name without the number at its end, where it has one.
    Base,
}

/// The pattern for `Seg::Base`: the name, and apart from it a number at
/// its end (after a separator, up to six digits: longer ones end an id).
const BASE_PATTERN: &str = r"^(?<base>.*?)(?:[ ._\-]+(?<last>\d{1,6}))?$";

/// The name without the number at its end, if it has one.
fn base_of(stem: &str) -> Option<&str> {
    let parts = chunks(stem);
    let (digit, number) = parts.last()?;
    let before = &parts.get(parts.len().checked_sub(2)?)?.1;
    (*digit && number.len() <= 6 && before.ends_with(is_sep))
        .then(|| stem[..stem.len() - number.len()].trim_end_matches(is_sep))
        .filter(|b| !b.is_empty())
}

fn is_sep(c: char) -> bool {
    matches!(c, ' ' | '.' | '_' | '-')
}

fn variants(text: &str) -> [(String, &'static str); 4] {
    [
        (text.to_owned(), ""),
        (text.to_lowercase(), "lower"),
        (text.to_uppercase(), "upper"),
        (edict_engine::text::title_case(text), "title"),
    ]
}

/// Where a number stands, which decides what it most likely means.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Plain,
    /// "S01" before "E02", or "1" before "x02": the same for a whole batch.
    Season,
    Episode,
    /// Glued to a word ("mp3", "x264"): more often part of it than a count.
    Word,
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

/// Reads the wanted stem left to right, taking at each place the longest
/// piece that is a date of the file, its current name or a part of it, one
/// of its values or a number; anything else is text to keep as typed.
fn segments(facts: &Facts, wanted: &str, mode: Mode) -> Vec<Seg> {
    let whole_numbers = mode != Mode::Loose;
    let base = base_of(&facts.stem).filter(|_| mode == Mode::Base);
    let last_number = chunks(&facts.stem).iter().filter(|(d, _)| *d).count();
    let mut stems = variants(&facts.stem).to_vec();
    stems.push((facts.stem.replace(['_', '.'], " "), "spaces"));
    let parts = chunks(&facts.stem);
    // The numbers of the current name, and its runs of text.
    let numbers: Vec<u64> = parts.iter().filter(|(d, _)| *d).filter_map(|(_, t)| t.parse().ok()).collect();
    let mut pieces: Vec<(String, Seg)> = Vec::new();
    for (nth, (_, text)) in parts.iter().filter(|(d, _)| !*d).enumerate() {
        let trimmed = text.trim_matches(is_sep);
        for (raw, t) in [(true, text.as_str()), (false, trimmed)] {
            if t.chars().count() < 2 || (!raw && t == text) {
                continue;
            }
            for (v, change) in variants(t) {
                if change.is_empty() || v != t {
                    pieces.push((v, Seg::Piece { nth: nth + 1, raw, change }));
                }
            }
        }
    }
    let mut out: Vec<Seg> = Vec::new();
    let mut lit = String::new();
    let mut rest = wanted;
    let mut season_seen = false;
    while !rest.is_empty() {
        let mut best: Option<(usize, Seg)> = None;
        // The longest piece wins; of equal ones, the first offered.
        let cuts_number = |len: usize| {
            whole_numbers
                && rest[..len].ends_with(|c: char| c.is_ascii_digit())
                && rest[len..].starts_with(|c: char| c.is_ascii_digit())
        };
        let offer = |best: &mut Option<(usize, Seg)>, len: usize, seg: Seg| {
            if len > best.as_ref().map_or(0, |(l, _)| *l) && !cuts_number(len) {
                *best = Some((len, seg));
            }
        };
        for (token, format, text) in &facts.dates {
            if text.len() >= 4 && rest.starts_with(text.as_str()) {
                offer(&mut best, text.len(), Seg::Date { token: token.clone(), format: format.clone() });
            }
        }
        if let Some(base) = base {
            // Instead of the whole name and its pieces.
            for (text, change) in variants(base) {
                if text.len() >= 2 && rest.starts_with(text.as_str()) && (change.is_empty() || text != base) {
                    offer(&mut best, text.len(), Seg::Base(change));
                }
            }
        } else {
            for (text, change) in &stems {
                // The unchanged name wins over a changed one of the same length.
                if text.len() >= 2 && rest.starts_with(text.as_str()) && (change.is_empty() || *text != facts.stem) {
                    offer(&mut best, text.len(), Seg::Stem(change));
                }
            }
            for (text, seg) in &pieces {
                if rest.starts_with(text.as_str()) {
                    offer(&mut best, text.len(), seg.clone());
                }
            }
        }
        for (token, text) in &facts.values {
            if text.chars().count() >= 2 && rest.starts_with(text.as_str()) {
                offer(&mut best, text.len(), Seg::Value(token.clone()));
            }
        }
        if best.is_none() {
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            if (1..=9).contains(&digits)
                && let Ok(value) = rest[..digits].parse::<u64>()
            {
                let before = &wanted[..wanted.len() - rest.len()];
                let role = role(before, &rest[..digits], &rest[digits..], season_seen);
                season_seen = role == Role::Season;
                // The same number stands in the current name: most likely it is meant.
                // (Without its end, the name only gives that last number.)
                let from_name: Vec<Use> = (0..numbers.len())
                    .rev()
                    .filter(|&i| numbers[i] == value && (base.is_none() || i + 1 == last_number))
                    .map(|i| Use::Source(i + 1))
                    .collect();
                // "E01", "T007": padded like a count. "mp3", "x264": part of the word.
                let padded = rest.starts_with('0') && digits > 1;
                // Too small for the file's place, counting would start below zero.
                let counts = value >= facts.index as u64 && (role != Role::Word || padded);
                let uses = if role == Role::Season {
                    [vec![Use::Fixed], from_name, vec![Use::Counter]].concat()
                } else if counts {
                    [from_name, vec![Use::Counter, Use::Fixed]].concat()
                } else {
                    [from_name, vec![Use::Fixed, Use::Counter]].concat()
                };
                offer(&mut best, digits, Seg::Number { text: rest[..digits].to_owned(), value, uses });
            }
        }
        match best {
            Some((len, seg)) => {
                if !lit.is_empty() {
                    out.push(Seg::Lit(std::mem::take(&mut lit)));
                }
                out.push(seg);
                rest = &rest[len..];
            }
            None => {
                let c = rest.chars().next().unwrap_or(' ');
                lit.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    if !lit.is_empty() {
        out.push(Seg::Lit(lit));
    }
    out
}

/// One reading: for every number, which of its uses is taken. Likeliest
/// first: the fewer second and third choices, the earlier.
fn readings(segs: &[Seg]) -> Vec<Vec<usize>> {
    let mut sizes: Vec<usize> = segs
        .iter()
        .filter_map(|s| match s {
            Seg::Number { uses, .. } => Some(uses.len()),
            _ => None,
        })
        .collect();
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

/// A piece with its numbers decided.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    Lit(String),
    Stem(&'static str),
    Base(&'static str),
    Piece { nth: usize, raw: bool, change: &'static str },
    Date { token: String, format: String },
    Value(String),
    Number { text: String, value: u64, from: Option<usize> },
}

fn decide(segs: &[Seg], reading: &[usize]) -> Vec<Part> {
    let mut picks = reading.iter();
    let mut out: Vec<Part> = Vec::new();
    for seg in segs {
        let part = match seg {
            Seg::Lit(t) => Part::Lit(t.clone()),
            Seg::Stem(c) => Part::Stem(c),
            Seg::Base(c) => Part::Base(c),
            Seg::Piece { nth, raw, change } => Part::Piece { nth: *nth, raw: *raw, change },
            Seg::Date { token, format } => Part::Date { token: token.clone(), format: format.clone() },
            Seg::Value(t) => Part::Value(t.clone()),
            Seg::Number { text, value, uses } => match uses.get(picks.next().copied().unwrap_or(0)) {
                Some(Use::Source(n)) => Part::Number { text: text.clone(), value: *value, from: Some(*n) },
                Some(Use::Counter) => Part::Number { text: text.clone(), value: *value, from: None },
                _ => Part::Lit(text.clone()),
            },
        };
        // Text next to text is one text.
        match (out.last_mut(), part) {
            (Some(Part::Lit(a)), Part::Lit(b)) => a.push_str(&b),
            (_, p) => out.push(p),
        }
    }
    out
}

fn notes(segs: &[Seg], reading: &[usize], index: usize) -> Vec<Note> {
    let mut picks = reading.iter();
    segs.iter()
        .filter_map(|s| match s {
            Seg::Number { text, value, uses } => {
                let (kind, start) = match uses.get(picks.next().copied().unwrap_or(0)) {
                    Some(Use::Source(_)) => ("name", 0),
                    Some(Use::Counter) => ("count", *value as i64 - index as i64),
                    _ => ("fixed", 0),
                };
                Some(Note { text: text.clone(), kind, start })
            }
            _ => None,
        })
        .collect()
}

fn quoted(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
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

fn step(toml: &str) -> Option<StepConfig> {
    recipe(&[], &[toml.to_owned()])?.steps.into_iter().next()
}

/// The pattern that finds the needed numbers and runs of text in a name
/// built like the example's: numbers and text in the same order. Whatever
/// follows the last needed piece may differ from file to file.
fn extract_pattern(stem: &str, parts: &[Part]) -> Option<String> {
    if parts.iter().any(|p| matches!(p, Part::Base(_))) {
        return Some(BASE_PATTERN.to_owned());
    }
    let chunks = chunks(stem);
    let number_count = chunks.iter().filter(|(d, _)| *d).count();
    let wants_number = |n: usize| parts.iter().any(|p| matches!(p, Part::Number { from: Some(f), .. } if *f == n));
    let wants_text = |n: usize, raw: bool| {
        parts.iter().any(|p| matches!(p, Part::Piece { nth, raw: r, .. } if *nth == n && *r == raw))
    };
    let any_text = parts.iter().any(|p| matches!(p, Part::Piece { .. }));
    let wanted_numbers: Vec<usize> = (1..=number_count).filter(|n| wants_number(*n)).collect();
    if !any_text && wanted_numbers.is_empty() {
        return None;
    }
    let sep_before = |at: usize| at == 0 || chunks[at - 1].1.ends_with(is_sep);
    // Only the last number: found from the end, whatever stands before it.
    if !any_text
        && wanted_numbers == [number_count]
        && (number_count > 1 || chunks.iter().any(|(d, t)| !d && t.contains(|c: char| c.is_ascii_digit())))
    {
        let at = chunks.iter().rposition(|(d, _)| *d)?;
        // Standing free in the example, it must stand free in other names
        // too: the end of an id is not a number.
        let free = if sep_before(at) { r"(?:^|[ ._\-])" } else { "" };
        return Some(format!(r"{free}(?<number{number_count}>\d+)\D*$"));
    }
    let (mut number, mut text) = (0, 0);
    let mut out = String::from("^");
    let mut pieces: Vec<(String, bool)> = Vec::new();
    // Text with digits in it (an id): where it ends can only be told from
    // what follows, so the pattern then covers the whole name.
    let mut whole = false;
    for (digit, chunk) in &chunks {
        if *digit {
            number += 1;
            let p = if wants_number(number) { format!(r"(?<number{number}>\d+)") } else { r"\d+".to_owned() };
            pieces.push((p, wants_number(number)));
        } else {
            text += 1;
            let (raw, trimmed) = (wants_text(text, true), wants_text(text, false));
            let p = if chunk.contains(|c: char| c.is_ascii_digit()) {
                whole = true;
                // The separator before the next number must be there.
                let end = if chunk.ends_with(is_sep) { r"[ ._\-]+" } else { "" };
                match (raw, trimmed) {
                    (true, true) => format!(r"(?<raw{text}>{SEP_CLASS}(?<text{text}>.*?){end})"),
                    (true, false) => format!(r"(?<raw{text}>.*?{end})"),
                    (false, true) => format!(r"{SEP_CLASS}(?<text{text}>.*?){end}"),
                    (false, false) => format!(r".*?{end}"),
                }
            } else {
                match (raw, trimmed) {
                    (true, true) => format!(r"(?<raw{text}>{SEP_CLASS}(?<text{text}>\D*?){SEP_CLASS})"),
                    (true, false) => format!(r"(?<raw{text}>\D*)"),
                    (false, true) => format!(r"{SEP_CLASS}(?<text{text}>\D*?){SEP_CLASS}"),
                    (false, false) => r"\D*".to_owned(),
                }
            };
            pieces.push((p, raw || trimmed));
        }
    }
    let last = pieces.iter().rposition(|(_, needed)| *needed)?;
    if whole {
        for (p, _) in &pieces {
            out.push_str(p);
        }
        out.push('$');
        return Some(out);
    }
    for (p, _) in &pieces[..=last] {
        out.push_str(p);
    }
    // A run of text ends where the next number starts, or the name ends.
    if !chunks[last].0 {
        out.push_str(if last + 1 < pieces.len() { r"\d" } else { "$" });
    }
    Some(out)
}

fn filter(change: &str) -> String {
    if change.is_empty() { String::new() } else { format!("|{change}") }
}

/// One "Custom name" step that writes the whole name, after a step that
/// takes the needed pieces out of the current name. Numbers that count
/// become counters, starting so that this file gets its value.
fn as_template(facts: &Facts, parts: &[Part]) -> Option<Recipe> {
    let mut counters: Vec<(Option<String>, i64)> = Vec::new();
    let mut pattern = String::new();
    for part in parts {
        let text = match part {
            Part::Lit(t) => t.replace('{', "{{").replace('}', "}}"),
            Part::Stem("") => "{stem}".into(),
            Part::Stem("spaces") => "{stem|replace('_',' ')|replace('.',' ')}".into(),
            Part::Stem(change) => format!("{{stem|{change}}}"),
            Part::Base(change) => format!("{{part.base{}}}", filter(change)),
            Part::Piece { nth, raw, change } => {
                format!("{{part.{}{nth}{}}}", if *raw { "raw" } else { "text" }, filter(change))
            }
            Part::Date { token, format } => format!("{{{token}:{format}}}"),
            Part::Value(token) => format!("{{{token}}}"),
            Part::Number { text, value, from: Some(_) } if parts.iter().any(|p| matches!(p, Part::Base(_))) => {
                if text.len() > value.to_string().len() {
                    format!("{{part.last|num:0{}}}", text.len())
                } else {
                    "{part.last|num}".to_owned()
                }
            }
            Part::Number { text, value, from: Some(n) } => {
                // Written anew: with these digits, or without leading zeros.
                if text.len() > value.to_string().len() {
                    format!("{{part.number{n}|num:0{}}}", text.len())
                } else {
                    format!("{{part.number{n}|num}}")
                }
            }
            Part::Number { text, value, from: None } => {
                let start = *value as i64 - facts.index as i64;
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
    let mut steps = Vec::new();
    if let Some(find) = extract_pattern(&facts.stem, parts) {
        steps.push(format!("type = \"extract\"\nwhat = \"pattern\"\npattern = {}", quoted(&find)));
    }
    steps.push(format!("type = \"template\"\npattern = {}\nscope = \"stem\"", quoted(&pattern)));
    recipe(&counters, &steps)
}

const SEPARATORS: &[&str] = &[" - ", " ", "_", "-", ".", ", "];

/// Guided steps around the current name: change its case first, then add
/// what stands before it (nearest first) and what stands after it.
fn as_steps(facts: &Facts, segs: &[Part]) -> Option<Vec<StepConfig>> {
    let at = segs.iter().position(|s| matches!(s, Part::Stem(_)))?;
    if segs.iter().filter(|s| matches!(s, Part::Stem(_))).count() != 1 {
        return None;
    }
    let mut steps = Vec::new();
    match &segs[at] {
        Part::Stem("") => {}
        Part::Stem("spaces") => {
            steps.push(step("type = \"clean\"\nsquare = false\ncurly = false\nseparators = \"_.\"")?);
        }
        Part::Stem(mode) => steps.push(step(&format!("type = \"case\"\nmode = \"{mode}\""))?),
        _ => return None,
    }
    // One addition: the piece, where it goes, and the separator between it
    // and the name so far.
    let mut add = |seg: &Part, position: &str, separator: &str| -> Option<()> {
        let sep = quoted(separator);
        let toml = match seg {
            Part::Lit(t) => {
                let text = if position == "start" { format!("{t}{separator}") } else { format!("{separator}{t}") };
                format!(
                    "type = \"insert\"\ntext = {}\nposition = \"{position}\"",
                    quoted(&text.replace('{', "{{").replace('}', "}}"))
                )
            }
            Part::Date { token, format } => {
                let source = if token == "modified" { "modified" } else { "taken" };
                format!(
                    "type = \"date\"\nsource = \"{source}\"\nformat = {}\nposition = \"{position}\"\nseparator = {sep}",
                    quoted(format)
                )
            }
            Part::Number { text, value, from: None } => {
                let start = *value as i64 - facts.index as i64;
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
            Part::Stem(_) | Part::Base(_) | Part::Piece { .. } | Part::Number { from: Some(_), .. } => return None,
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

/// Recipes that could turn the example file's name into `wanted`, likeliest
/// first: guided steps where the name allows them, then one template per
/// reading of the numbers in it.
pub fn propose(facts: &Facts, wanted: &str) -> Vec<Proposal> {
    let wanted = wanted.trim();
    let current = if facts.ext.is_empty() { facts.stem.clone() } else { format!("{}.{}", facts.stem, facts.ext) };
    if wanted.is_empty() || wanted == current {
        return Vec::new();
    }
    let (stem, ext) = split(wanted, &facts.ext);
    // A changed extension is a step of its own, after the name.
    let ext_step = match ext {
        Some(e) if e != facts.ext && e.eq_ignore_ascii_case(&facts.ext) => {
            let case = if e.chars().any(char::is_uppercase) { "upper" } else { "lower" };
            step(&format!("type = \"extension\"\ncase = \"{case}\""))
        }
        Some(e) if !e.eq_ignore_ascii_case(&facts.ext) => step(&format!("type = \"extension\"\nset = {}", quoted(e))),
        _ => None,
    };
    let finish = |mut recipe: Recipe| {
        recipe.steps.extend(ext_step.clone());
        recipe
    };
    let mut out = Vec::new();
    if stem == facts.stem {
        // Only the extension changes.
        if let Some(e) = ext_step.clone() {
            let mut recipe = Recipe::new("x");
            recipe.steps = vec![e];
            out.push(Proposal { shape: Shape::Steps, recipe, notes: Vec::new() });
        }
        return out;
    }
    // Three ways to match the typed name against the current one; their
    // readings take turns, so that the likeliest of each come early.
    let mut ways: Vec<Vec<Seg>> = Vec::new();
    for mode in [Mode::Loose, Mode::Strict, Mode::Base] {
        let segs = segments(facts, stem, mode);
        if !ways.contains(&segs) {
            ways.push(segs);
        }
        // The current name stands in the typed one, whole and apart from
        // any number: there is nothing to read another way.
        let kept = ways[0]
            .iter()
            .enumerate()
            .any(|(i, s)| matches!(s, Seg::Stem(_)) && !matches!(ways[0].get(i + 1), Some(Seg::Number { .. })));
        if kept {
            break;
        }
    }
    let per_way: Vec<Vec<Vec<usize>>> = ways.iter().map(|s| readings(s)).collect();
    let longest = per_way.iter().map(Vec::len).max().unwrap_or(0);
    let turns = (0..longest).flat_map(|i| (0..ways.len()).map(move |w| (w, i)));
    let mut stepped = false;
    for (way, i) in turns {
        let Some(reading) = per_way[way].get(i) else { continue };
        let segs = &ways[way];
        let has_numbers = segs.iter().any(|s| matches!(s, Seg::Number { .. }));
        let parts = decide(segs, reading);
        let notes = notes(segs, reading, facts.index);
        // Guided steps for the likeliest reading that allows them.
        if !stepped && let Some(steps) = as_steps(facts, &parts) {
            stepped = true;
            let mut recipe = Recipe::new("x");
            recipe.steps = steps;
            out.push(Proposal { shape: Shape::Steps, recipe: finish(recipe), notes: notes.clone() });
        }
        if let Some(recipe) = as_template(facts, &parts) {
            let fixed = has_numbers && notes.iter().all(|n| n.kind == "fixed");
            let shape = if fixed { Shape::FixedNumbers } else { Shape::Template };
            out.push(Proposal { shape, recipe: finish(recipe), notes });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use edict_engine::counter::Pad;
    use edict_engine::steps::{DATE_FORMATS, Place};

    use super::*;

    fn facts() -> Facts {
        Facts {
            stem: "IMG_0042".into(),
            ext: "jpg".into(),
            index: 2,
            values: vec![("exif.model".into(), "EOS R6".into()), ("parent".into(), "Lisbon".into())],
            dates: DATE_FORMATS
                .iter()
                .map(|f| {
                    let d = jiff::civil::date(2024, 7, 14).at(10, 22, 33, 0);
                    ("best.date".to_owned(), (*f).to_owned(), d.strftime(f).to_string())
                })
                .collect(),
        }
    }

    fn named(stem: &str, index: usize) -> Facts {
        Facts { stem: stem.into(), ext: "jpg".into(), index, ..Default::default() }
    }

    fn kinds(p: &Proposal) -> Vec<&'static str> {
        p.recipe.steps.iter().map(recipe_edit::kind_of).collect()
    }

    fn text(p: &Proposal) -> String {
        edict_engine::recipe::save("", &p.recipe).unwrap()
    }

    /// The custom-name patterns proposed, in order.
    fn patterns(got: &[Proposal]) -> Vec<String> {
        got.iter()
            .filter(|p| p.shape != Shape::Steps)
            .filter_map(|p| {
                p.recipe.steps.iter().find_map(|s| match s {
                    StepConfig::Template(t) => Some(t.pattern.clone()),
                    _ => None,
                })
            })
            .collect()
    }

    #[test]
    fn a_date_in_front_and_a_number_behind() {
        let got = propose(&facts(), "2024-07-14 IMG_0042 - 003.jpg");
        assert_eq!(
            got.iter().map(|p| p.shape).collect::<Vec<_>>(),
            [Shape::Steps, Shape::Template, Shape::FixedNumbers]
        );
        let steps = &got[0];
        assert_eq!(kinds(steps), ["date", "number"]);
        let [StepConfig::Date(date), StepConfig::Number(number)] = &steps.recipe.steps[..] else { unreachable!() };
        assert_eq!((&*date.format, date.position, &*date.separator), ("%Y-%m-%d", Place::Start, " "));
        // The third file gets 003: counting starts at 1.
        assert_eq!((number.start, number.digits, &*number.separator), (1, Pad::Width(3), " - "));
        let template = &got[1];
        assert!(text(template).contains("{best.date:%Y-%m-%d} {stem} - {n:03}"), "{}", text(template));
        assert_eq!(template.recipe.counters[0].start, 1);
        assert!(text(&got[2]).contains("{stem} - 003"));
    }

    #[test]
    fn values_case_and_a_whole_new_name() {
        // A value of the file, then the name in lower case.
        let got = propose(&facts(), "EOS R6_img_0042.jpg");
        assert_eq!(kinds(&got[0]), ["case", "info"]);
        assert!(text(&got[0]).contains("field = \"camera_model\"") && text(&got[0]).contains("separator = \"_\""));
        // Nothing of the old name is kept: only a template can do that.
        let got = propose(&facts(), "Lisbon 2024 (EOS R6).jpg");
        assert_eq!(got.len(), 1);
        assert!(text(&got[0]).contains("pattern = \"{parent} {best.date:%Y} ({exif.model})\""), "{}", text(&got[0]));
    }

    #[test]
    fn extensions_and_no_change() {
        assert!(propose(&facts(), "IMG_0042.jpg").is_empty());
        assert!(propose(&facts(), "  ").is_empty());
        let got = propose(&facts(), "IMG_0042.JPG");
        assert_eq!(kinds(&got[0]), ["extension"]);
        let got = propose(&facts(), "holiday IMG_0042.jpeg");
        assert_eq!(kinds(&got[0]), ["insert", "extension"]);
        assert!(text(&got[0]).contains("set = \"jpeg\""));
    }

    #[test]
    fn a_dot_in_the_name_is_not_an_extension() {
        assert_eq!(full_name("Album v1.5", "mp3"), "Album v1.5.mp3");
        assert_eq!(full_name("Mr.Smith", "mp3"), "Mr.Smith.mp3");
        assert_eq!(full_name(" Album ", "mp3"), "Album.mp3");
        assert_eq!(full_name("Album.MP3", "mp3"), "Album.MP3");
        assert_eq!(full_name("Album.flac", "mp3"), "Album.flac");
        assert_eq!(full_name("backup.tar.gz", "tar.gz"), "backup.tar.gz");
        assert_eq!(full_name("notes 1.5", ""), "notes 1.5");
        assert_eq!(full_name("", "mp3"), "");
        assert_eq!(split("v1.5.mp3", "mp3"), ("v1.5", Some("mp3")));
        assert_eq!(split("naïve–é", "jpg"), ("naïve–é", None));
        // No step touches the extension.
        let got = propose(&named("Album", 0), &full_name("Album v1.5", "jpg"));
        assert!(!got.is_empty() && got.iter().all(|p| !kinds(p).contains(&"extension")), "{got:#?}");
    }

    #[test]
    fn underscores_become_spaces_and_tags_stay() {
        let got = propose(&named("Show_[1080p]", 0), "Show [1080p].jpg");
        assert_eq!(kinds(&got[0]), ["clean"]);
        let t = text(&got[0]);
        assert!(t.contains("square = false") && t.contains("curly = false"), "{t}");
    }

    /// The number in the name is written anew with more digits and used
    /// again as the episode; the season stays as typed. Other readings
    /// (counting, all fixed) follow.
    #[test]
    fn the_number_in_the_name_is_reused_and_a_season_stays() {
        let got = propose(&named("oldname-01", 0), "oldname-0001_S01E01.jpg");
        let p = patterns(&got);
        assert_eq!(p[0], "{part.raw1}{part.number1|num:04}_S01E{part.number1|num:02}", "{p:#?}");
        assert_eq!(kinds(&got[0]), ["extract", "template"]);
        assert!(text(&got[0]).contains(r"(?<raw1>\D*)(?<number1>\d+)"), "{}", text(&got[0]));
        assert_eq!(
            got[0].notes.iter().map(|n| (n.text.as_str(), n.kind)).collect::<Vec<_>>(),
            [("0001", "name"), ("01", "fixed"), ("01", "name")]
        );
        // Counting episodes, a counting season, and everything as typed are offered too.
        assert!(p.contains(&"{part.raw1}{part.number1|num:04}_S01E{n:02}".to_owned()), "{p:#?}");
        assert!(p.contains(&"{part.raw1}{n:04}_S{n:02}E{n:02}".to_owned()), "{p:#?}");
        assert!(p.contains(&"{part.raw1}0001_S01E01".to_owned()), "{p:#?}");
    }

    #[test]
    fn two_numbers_count_apart_and_text_pieces_move() {
        // Third file: 010 counts from 8, 03 from 1; two counters.
        let got = propose(&named("clip", 2), "show 010 - part 03.jpg");
        let both = got
            .iter()
            .find(|p| patterns(std::slice::from_ref(p)) == ["show {n:03} - part {n.b:02}"])
            .expect("two counters");
        assert_eq!(
            both.recipe.counters.iter().map(|c| (c.name.clone(), c.start)).collect::<Vec<_>>(),
            [(None, 8), (Some("b".into()), 1)]
        );
        // Text before and after the number changes places, without its separators.
        let got = propose(&named("Artist - 07 - Title", 0), "07. Title (Artist).jpg");
        assert_eq!(patterns(&got)[0], "{part.number1|num:02}. {part.text2} ({part.text1})");
        assert!(
            text(&got[0]).contains(r"^[ ._\-]*(?<text1>\D*?)[ ._\-]*(?<number1>\d+)[ ._\-]*(?<text2>\D*?)[ ._\-]*$"),
            "{}",
            text(&got[0])
        );
        // Only the last of several numbers: found from the end.
        let got = propose(&named("2 Fast 2 Furious - 12", 0), "Episode 012.jpg");
        assert!(text(&got[0]).contains(r"(?<number3>\d+)\D*$"), "{}", text(&got[0]));
        assert_eq!(patterns(&got)[0], "Episode {part.number3|num:03}");
    }

    #[test]
    fn numbers_glued_to_words_stay_first() {
        let got = propose(&named("song", 4), "song mp3.jpg");
        assert_eq!(got[0].notes, [Note { text: "3".into(), kind: "fixed", start: 0 }]);
        // Leading zeros dropped from the name's number.
        let got = propose(&named("track007", 0), "7 track.jpg");
        assert_eq!(patterns(&got)[0], "{part.number1|num} {part.raw1}");
    }
}
