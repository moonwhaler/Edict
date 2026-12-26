//! The current name read as a row of chunks: text, numbers, dates, season
//! and episode, and what separates them. The same reading, written as a
//! regular expression, finds the chunks in the names of the other files.

/// Characters that separate the parts of a name.
const SEP_CLASS: &str = r"[ ._\-]*";

const WEAK_SEP: &str = r"[ ._\-–—]+";
const DASH_SEP: &str = r"[ _]+[-–—]+[ _]+";
const BRACKET_SEP: &str = r"[ ._\-–—]*[\[\](){}]+[ ._\-–—\[\](){}]*";
const COMMA_SEP: &str = r", *";
const WORD: &str = r"[^ ._\-–—,\[\](){}]+";
const YEAR: &str = r"(?:19|20)\d\d";

/// How finely a name is taken apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Split {
    /// Dates and numbers, and the runs of text between them.
    Runs,
    /// At " - ", brackets and commas, and around dates, episodes and the
    /// like. A number inside a text belongs to the text.
    Fields,
    /// At every separator.
    Words,
}

/// How a date in a name is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Order {
    Ymd,
    Dmy,
    Mdy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DateText {
    pub year: String,
    /// The two other numbers, as they stand in the name.
    pair: [String; 2],
    /// Hour, minute and second.
    pub time: Option<[String; 3]>,
    /// The orders that make sense, likeliest first.
    pub orders: Vec<Order>,
}

impl DateText {
    /// "24" for 2024.
    pub fn short_year(&self) -> bool {
        self.year.len() == 2
    }

    /// Month and day, read in this order.
    pub fn month_day(&self, order: Order) -> (&str, &str) {
        let [a, b] = &self.pair;
        if order == Order::Dmy { (b, a) } else { (a, b) }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    Text,
    Number,
    /// A year inside a text ("The.Matrix.1999.1080p").
    Year,
    Date(DateText),
    /// "S01E02", or "1x02" (crossed).
    Episode {
        crossed: bool,
    },
    /// "1080p", "4K".
    Quality,
    Sep,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Chunk {
    kind: Kind,
    text: String,
}

/// Where a number stands, which decides what it most likely means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    Plain,
    /// "S01" before "E02", or "1" before "x02": the same for a whole batch.
    Season,
    Episode,
    /// Glued to a word ("mp3", "x264"): more often part of it than a count.
    Word,
}

/// A number of the current name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct NameNumber {
    /// The value the pattern gives it: "number1", "season".
    pub group: String,
    pub text: String,
    pub role: Role,
    /// The digits the numbers at this place have in the other names, where
    /// they are filled up with zeros or all have the same length.
    pub width: Option<usize>,
}

/// What a proposal takes out of the current name (all counted from 1).
#[derive(Debug, Default)]
pub(super) struct Needs {
    pub numbers: Vec<usize>,
    /// (text, with the separators around it)
    pub texts: Vec<(usize, bool)>,
    /// (date, order, its time too)
    pub dates: Vec<(usize, Order, bool)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Layout {
    pub split: Split,
    chunks: Vec<Chunk>,
    pub numbers: Vec<NameNumber>,
}

pub(super) fn is_sep(c: char) -> bool {
    matches!(c, ' ' | '.' | '_' | '-')
}

fn is_weak(c: char) -> bool {
    is_sep(c) || matches!(c, '–' | '—')
}

fn is_bracket(c: char) -> bool {
    matches!(c, '[' | ']' | '(' | ')' | '{' | '}')
}

/// The first and any later chunk of a kind: "year", "year2".
pub(super) fn group(name: &str, nth: usize) -> String {
    if nth == 1 { name.to_owned() } else { format!("{name}{nth}") }
}

/// The first `n` characters, if they are digits with a value in `range`.
fn number_at(s: &str, n: usize, range: std::ops::RangeInclusive<u32>) -> Option<&str> {
    let text = s.get(..n).filter(|t| t.bytes().all(|b| b.is_ascii_digit()))?;
    range.contains(&text.parse().ok()?).then_some(text)
}

fn leading_digits(s: &str) -> usize {
    s.bytes().take_while(u8::is_ascii_digit).count()
}

pub(super) fn is_year(digits: &str) -> bool {
    digits.len() == 4 && number_at(digits, 4, 1900..=2099).is_some()
}

/// A time of day after a date, with what stands between them.
fn time_at(s: &str) -> Option<(usize, [String; 3])> {
    let rest = s.strip_prefix(" at ").or_else(|| s.strip_prefix([' ', '.', '_', '-', 'T'])).unwrap_or(s);
    let hour = number_at(rest, 2, 0..=23)?;
    let rest = &rest[2..];
    let sep = if rest.starts_with(['-', '.', '_']) { &rest[..1] } else { "" };
    let rest = rest.strip_prefix(sep)?;
    let minute = number_at(rest, 2, 0..=59)?;
    let rest = rest[2..].strip_prefix(sep)?;
    let second = number_at(rest, 2, 0..=59)?;
    // Phones add milliseconds; more digits belong to an id.
    let fraction = leading_digits(&rest[2..]);
    let end = s.len() - rest.len() + 2 + fraction;
    (fraction <= 3).then(|| (end, [hour, minute, second].map(str::to_owned)))
}

/// The date that starts here, and its length. The caller makes sure that no
/// digit stands before it.
pub(super) fn date_at(s: &str) -> Option<(usize, DateText)> {
    let (year, pair, rest, orders) = year_first(s).or_else(|| year_last(s))?;
    let time = time_at(rest);
    let rest = &rest[time.as_ref().map_or(0, |(len, _)| *len)..];
    let date = DateText { year: year.into(), pair: pair.map(str::to_owned), time: time.map(|(_, t)| t), orders };
    (leading_digits(rest) == 0).then_some((s.len() - rest.len(), date))
}

type DateScan<'a> = (&'a str, [&'a str; 2], &'a str, Vec<Order>);

/// "2024-07-15", "20240715".
fn year_first(s: &str) -> Option<DateScan<'_>> {
    let year = number_at(s, 4, 1900..=2099)?;
    let rest = &s[4..];
    let sep = if rest.starts_with(is_sep) { &rest[..1] } else { "" };
    let rest = rest.strip_prefix(sep)?;
    let month = number_at(rest, 2, 1..=12)?;
    let rest = rest[2..].strip_prefix(sep)?;
    let day = number_at(rest, 2, 1..=31)?;
    Some((year, [month, day], &rest[2..], vec![Order::Ymd]))
}

/// "15.07.2024", "07-15-2024", "15.07.24".
fn year_last(s: &str) -> Option<DateScan<'_>> {
    let first = number_at(s, 2, 1..=31)?;
    let rest = &s[2..];
    let sep = if rest.starts_with(is_sep) { &rest[..1] } else { return None };
    let rest = &rest[1..];
    let second = number_at(rest, 2, 1..=31)?;
    let rest = rest[2..].strip_prefix(sep)?;
    let year = match number_at(rest, 4, 1900..=2099) {
        Some(year) => year,
        // Two digits are a year only the way dates are written with dots.
        None if sep == "." && leading_digits(rest) == 2 => &rest[..2],
        None => return None,
    };
    let month = |text: &str| number_at(text, 2, 1..=12).is_some();
    let orders: Vec<Order> = [(month(second), Order::Dmy), (month(first), Order::Mdy)]
        .into_iter()
        .filter_map(|(fits, order)| fits.then_some(order))
        .collect();
    (!orders.is_empty()).then_some((year, [first, second], &rest[year.len()..], orders))
}

/// "S01E02", "s1.e2" or "1x02": its length, its form and the two numbers.
fn episode_at(s: &str) -> Option<(usize, bool, [&str; 2])> {
    let crossed = !s.starts_with(['s', 'S']);
    let start = usize::from(!crossed);
    let season = leading_digits(&s[start..]);
    let rest = &s[start + season..];
    let rest = if crossed {
        rest.strip_prefix(['x', 'X'])?
    } else {
        rest.strip_prefix(is_sep).unwrap_or(rest).strip_prefix(['e', 'E'])?
    };
    let episode = leading_digits(rest);
    let fits = if crossed {
        (1..=2).contains(&season) && (2..=4).contains(&episode) && !rest[episode..].starts_with(char::is_alphanumeric)
    } else {
        (1..=3).contains(&season) && (1..=4).contains(&episode)
    };
    fits.then(|| (s.len() - rest.len() + episode, crossed, [&s[start..start + season], &rest[..episode]]))
}

/// "1080p", "576i" or "4K": its length.
fn quality_at(s: &str) -> Option<usize> {
    let digits = leading_digits(s);
    let (number, unit) = s.split_at(digits);
    let known = ((3..=4).contains(&digits) && unit.starts_with(['p', 'P', 'i', 'I']))
        || (number == "4" && unit.starts_with(['k', 'K']));
    (known && !unit[1..].starts_with(char::is_alphanumeric)).then_some(digits + 1)
}

/// What separates two fields here: " - ", ", " or a bracket.
fn field_sep_at(s: &str) -> Option<usize> {
    let len = |of: fn(char) -> bool| s.find(|c| !of(c)).unwrap_or(s.len());
    let brackets = len(|c| is_weak(c) || is_bracket(c));
    if s[..brackets].contains(is_bracket) {
        return Some(brackets);
    }
    let dash = len(|c| is_weak(c) && c != '.');
    if sep_pattern(&s[..dash]) == DASH_SEP {
        return Some(dash);
    }
    s.starts_with(", ").then_some(2)
}

fn sep_pattern(text: &str) -> &'static str {
    let blank = |c: Option<char>| matches!(c, Some(' ' | '_'));
    if text.contains(is_bracket) {
        BRACKET_SEP
    } else if text.contains(',') {
        COMMA_SEP
    } else if text.contains(['-', '–', '—']) && blank(text.chars().next()) && blank(text.chars().next_back()) {
        DASH_SEP
    } else {
        WEAK_SEP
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

/// Whether the name holds an id or a hash.
pub(super) fn has_id(stem: &str) -> bool {
    hash_mask(stem).contains(&true)
}

/// Collects chunks; characters nothing else explains become text.
#[derive(Default)]
struct Row {
    chunks: Vec<Chunk>,
}

impl Row {
    fn push(&mut self, kind: Kind, text: &str) {
        self.chunks.push(Chunk { kind, text: text.to_owned() });
    }

    /// Adds a text without the separators at its ends; one of digits alone
    /// is a number.
    fn push_text(&mut self, text: &str) {
        let core = text.trim_matches(is_weak);
        let start = text.len() - text.trim_start_matches(is_weak).len();
        let kind = if leading_digits(core) == core.len() { Kind::Number } else { Kind::Text };
        for (kind, part) in [(Kind::Sep, &text[..start]), (kind, core), (Kind::Sep, &text[start + core.len()..])] {
            if !part.is_empty() {
                self.push(kind, part);
            }
        }
    }

    /// Adds to a chunk of the same kind, or starts one.
    fn extend(&mut self, kind: Kind, text: &str) {
        match self.chunks.last_mut() {
            Some(chunk) if chunk.kind == kind => chunk.text.push_str(text),
            _ => self.push(kind, text),
        }
    }
}

/// Numbers, dates and the text between them. Digits inside ids and hashes
/// are text.
fn runs(stem: &str) -> Vec<Chunk> {
    let mask = hash_mask(stem);
    let mut row = Row::default();
    let mut end = 0;
    for ((at, c), masked) in stem.char_indices().zip(mask) {
        if at < end {
            continue;
        }
        let digit = c.is_ascii_digit() && !masked;
        let starts = digit && !stem[..at].ends_with(|c: char| c.is_ascii_digit());
        end = at + c.len_utf8();
        if starts && let Some((len, date)) = date_at(&stem[at..]) {
            end = at + len;
            row.push(Kind::Date(date), &stem[at..end]);
        } else {
            row.extend(if digit { Kind::Number } else { Kind::Text }, &stem[at..end]);
        }
    }
    row.chunks
}

/// A date, episode or quality that starts here, and its length.
fn anchor_at(stem: &str, at: usize) -> Option<(usize, Kind)> {
    let (before, s) = stem.split_at(at);
    if before.ends_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    if let Some((len, date)) = date_at(s) {
        return Some((len, Kind::Date(date)));
    }
    if before.ends_with(char::is_alphanumeric) {
        return None;
    }
    let episode = episode_at(s).map(|(len, crossed, _)| (len, Kind::Episode { crossed }));
    episode.or_else(|| Some((quality_at(s)?, Kind::Quality)))
}

/// Splits at what `sep_at` finds and around dates, episodes and qualities.
fn split_at(stem: &str, sep_at: impl Fn(&str) -> Option<usize>) -> Vec<Chunk> {
    let mut row = Row::default();
    let mut rest = stem;
    while let Some(c) = rest.chars().next() {
        let found = sep_at(rest).map(|len| (len, Kind::Sep)).or_else(|| anchor_at(stem, stem.len() - rest.len()));
        let (len, kind) = found.unwrap_or((c.len_utf8(), Kind::Text));
        row.extend(kind, &rest[..len]);
        rest = &rest[len..];
    }
    row.chunks
}

/// The last year that stands free inside a text, with text before it.
fn year_in(text: &str) -> Option<usize> {
    let free = |c: Option<char>| !c.is_some_and(char::is_alphanumeric);
    text.char_indices().rev().map(|(at, _)| at).filter(|at| *at > 0).find(|&at| {
        let s = &text[at..];
        number_at(s, 4, 1900..=2099).is_some()
            && free(s[4..].chars().next())
            && free(text[..at].chars().next_back())
            && text[..at].contains(char::is_alphanumeric)
    })
}

/// Fields: their text without the separators at its ends, a year inside it
/// apart, and a number at its start too if `numbered`.
fn fields(stem: &str, numbered: bool) -> Vec<Chunk> {
    let id = has_id(stem);
    let mut row = Row::default();
    for (i, chunk) in split_at(stem, field_sep_at).into_iter().enumerate() {
        if chunk.kind != Kind::Text {
            row.chunks.push(chunk);
            continue;
        }
        let digits = leading_digits(&chunk.text);
        let lead = numbered && i == 0 && (1..=3).contains(&digits) && chunk.text[digits..].starts_with(is_weak);
        let (number, rest) = chunk.text.split_at(if lead { digits } else { 0 });
        row.push_text(number);
        match year_in(rest).filter(|_| !id) {
            Some(at) => {
                row.push_text(&rest[..at]);
                row.push(Kind::Year, &rest[at..at + 4]);
                row.push_text(&rest[at + 4..]);
            }
            None => row.push_text(rest),
        }
    }
    row.chunks
}

fn words(stem: &str) -> Vec<Chunk> {
    let sep = |c: char| is_weak(c) || is_bracket(c) || c == ',';
    let sep_at = |s: &str| Some(s.find(|c| !sep(c)).unwrap_or(s.len())).filter(|len| *len > 0);
    let mut row = Row::default();
    for chunk in split_at(stem, sep_at) {
        match chunk.kind {
            Kind::Text => row.push_text(&chunk.text),
            _ => row.chunks.push(chunk),
        }
    }
    row.chunks
}

fn capture(name: &str, pattern: &str, wanted: bool) -> String {
    if wanted { format!("(?<{name}>{pattern})") } else { format!("(?:{pattern})") }
}

fn date_pattern(date: &DateText, nth: usize, need: Option<(Order, bool)>) -> String {
    let order = need.map_or(date.orders[0], |(order, _)| order);
    let part = |name: &str, pattern: &str| capture(&group(name, nth), pattern, need.is_some());
    let year = part("year", if date.short_year() { r"\d\d" } else { YEAR });
    let month = part("month", "0[1-9]|1[0-2]");
    let day = part("day", r"0[1-9]|[12]\d|3[01]");
    let mut out = match order {
        Order::Ymd => format!(r"{year}[ ._\-]?{month}[ ._\-]?{day}"),
        Order::Dmy => format!(r"{day}[ ._\-]{month}[ ._\-]{year}"),
        Order::Mdy => format!(r"{month}[ ._\-]{day}[ ._\-]{year}"),
    };
    if date.time.is_some() {
        let timed = need.is_some_and(|(_, time)| time);
        let [hour, minute, second] = [("hour", r"[01]\d|2[0-3]"), ("minute", r"[0-5]\d"), ("second", r"[0-5]\d")]
            .map(|(name, pattern)| capture(&group(name, nth), pattern, timed));
        let time = format!(r"(?: at |[ ._\-T])?{hour}[ ._\-]?{minute}[ ._\-]?{second}\d*");
        out.push_str(&if timed { time } else { format!("(?:{time})?") });
    }
    out
}

impl Needs {
    fn number(&self, nth: usize) -> bool {
        self.numbers.contains(&nth)
    }

    fn text(&self, nth: usize) -> bool {
        self.texts.iter().any(|(n, _)| *n == nth)
    }

    fn raw(&self, nth: usize) -> bool {
        self.texts.contains(&(nth, true))
    }

    fn trimmed(&self, nth: usize) -> bool {
        self.texts.contains(&(nth, false))
    }

    fn date(&self, nth: usize) -> Option<(Order, bool)> {
        let mut found = self.dates.iter().filter(|(n, ..)| *n == nth);
        let (_, order, time) = *found.next()?;
        Some((order, time || found.any(|(.., time)| *time)))
    }
}

/// A chunk's pattern, and whether a proposal needs what it finds.
type Piece = (String, bool);

impl Layout {
    /// `numbered`: a number at the start of a field stands apart from it.
    pub fn new(stem: &str, split: Split, numbered: bool) -> Self {
        let chunks = match split {
            Split::Runs => runs(stem),
            Split::Fields => fields(stem, numbered),
            Split::Words => words(stem),
        };
        let mut numbers: Vec<NameNumber> = Vec::new();
        let (mut plain, mut episodes) = (0, 0);
        let mut add = |group: String, text: &str, role| {
            numbers.push(NameNumber { group, text: text.to_owned(), role, width: None });
        };
        for chunk in &chunks {
            match chunk.kind {
                Kind::Number | Kind::Year => {
                    plain += 1;
                    add(format!("number{plain}"), &chunk.text, Role::Plain);
                }
                Kind::Episode { .. } => {
                    let Some((_, _, [season, episode])) = episode_at(&chunk.text) else { continue };
                    episodes += 1;
                    add(group("season", episodes), season, Role::Season);
                    add(group("episode", episodes), episode, Role::Episode);
                }
                _ => {}
            }
        }
        Self { split, chunks, numbers }
    }

    /// The texts, each counted from 1.
    pub fn texts(&self) -> impl Iterator<Item = (usize, &str)> {
        self.chunks.iter().filter(|c| c.kind == Kind::Text).enumerate().map(|(i, c)| (i + 1, c.text.as_str()))
    }

    /// The dates, each counted from 1.
    pub fn dates(&self) -> impl Iterator<Item = (usize, &DateText)> {
        self.chunks
            .iter()
            .filter_map(|c| if let Kind::Date(d) = &c.kind { Some(d) } else { None })
            .zip(1..)
            .map(|(d, n)| (n, d))
    }

    /// Whether the name holds what only fields know: an episode, a quality or
    /// a year of its own.
    pub fn has_anchor(&self) -> bool {
        self.chunks.iter().any(|c| matches!(c.kind, Kind::Episode { .. } | Kind::Quality | Kind::Year))
    }

    /// Text and number at the end of the name, with a separator between them.
    pub fn ends_with_number(&self) -> Option<&str> {
        let [.., before, number] = &self.chunks[..] else { return None };
        (number.kind == Kind::Number && before.kind == Kind::Text && before.text.ends_with(is_sep))
            .then_some(number.text.as_str())
    }

    /// Settles from the other names what this one leaves open: how wide its
    /// numbers are, and whether day or month comes first.
    pub fn learn(&mut self, others: &[Layout]) {
        for (i, number) in self.numbers.iter_mut().enumerate() {
            let len = number.text.len();
            let texts: Vec<&str> = others.iter().filter_map(|o| o.numbers.get(i)).map(|n| n.text.as_str()).collect();
            let filled = texts.iter().any(|t| t.len() > 1 && t.starts_with('0'));
            let even = len >= 3 && !is_year(&number.text) && !texts.is_empty() && texts.iter().all(|t| t.len() == len);
            number.width = (filled || even).then_some(len);
        }
        let mut nth = 0;
        for chunk in &mut self.chunks {
            let Kind::Date(date) = &mut chunk.kind else { continue };
            nth += 1;
            let seen: Vec<&DateText> =
                others.iter().filter_map(|o| o.dates().find(|(n, _)| *n == nth)).map(|(_, d)| d).collect();
            let fits = |order: &Order| seen.iter().all(|d| d.orders.contains(order));
            if date.orders.iter().any(fits) {
                date.orders.retain(fits);
            }
        }
    }

    /// The pattern that finds what is needed in names built like this one.
    /// A word that grows (counted like the texts) may hold separators: names
    /// with more words than this one then fit too.
    pub fn pattern(&self, needs: &Needs, grow: Option<usize>) -> Option<String> {
        if self.split == Split::Runs {
            return self.runs_pattern(needs);
        }
        let pieces = self.pieces(needs, grow);
        let last = pieces.iter().rposition(|(_, needed)| *needed)?;
        let join = |pieces: &[Piece]| pieces.iter().map(|(p, _)| p.as_str()).collect::<String>();
        if self.split == Split::Words {
            return Some(format!("^{}$", join(&pieces)));
        }
        let mut out = format!("^{}", join(&pieces[..=last]));
        if self.chunks[last].kind != Kind::Text {
            return Some(out);
        }
        // A field ends where the next one starts, or the name ends. What
        // follows it may be missing in other names, except a year: without
        // it a number in a title would be taken for one.
        let rest = &self.chunks[last + 1..];
        let next = rest.iter().position(|c| c.kind != Kind::Sep).filter(|n| rest[*n].kind != Kind::Text);
        let after = join(&pieces[last + 1..][..next.map_or(rest.len().min(1), |n| n + 1)]);
        out.push_str(&match next.map(|n| &rest[n].kind) {
            _ if rest.is_empty() => "$".to_owned(),
            Some(Kind::Year) => after,
            _ => format!("(?:{after}.*)?$"),
        });
        Some(out)
    }

    fn pieces(&self, needs: &Needs, grow: Option<usize>) -> Vec<Piece> {
        let (mut texts, mut dates) = (0, 0);
        let mut numbers = self.numbers.iter().zip(1..);
        let mut number = |pattern: &str| {
            let Some((number, nth)) = numbers.next() else { return (pattern.to_owned(), false) };
            (capture(&number.group, pattern, needs.number(nth)), needs.number(nth))
        };
        let mut out = Vec::with_capacity(self.chunks.len());
        for (i, chunk) in self.chunks.iter().enumerate() {
            out.push(match &chunk.kind {
                Kind::Text => {
                    texts += 1;
                    let next = self.chunks[i + 1..].iter().find(|c| c.kind != Kind::Sep);
                    let pattern = if grow == Some(texts) || next.is_some_and(|c| c.kind == Kind::Year) {
                        ".+"
                    } else if self.split == Split::Words {
                        WORD
                    } else {
                        ".+?"
                    };
                    (capture(&format!("text{texts}"), pattern, needs.text(texts)), needs.text(texts))
                }
                Kind::Number => number(r"\d+"),
                Kind::Year => number(YEAR),
                Kind::Date(date) => {
                    dates += 1;
                    (date_pattern(date, dates, needs.date(dates)), needs.date(dates).is_some())
                }
                Kind::Episode { crossed } => {
                    let (season, a) = number(r"\d{1,3}");
                    let (episode, b) = number(r"\d{1,4}");
                    let whole = if *crossed {
                        format!("{season}[xX]{episode}")
                    } else {
                        format!(r"[sS]{season}[ ._\-]?[eE]{episode}")
                    };
                    (whole, a || b)
                }
                Kind::Quality => (r"(?i:\d{3,4}[pi]|4k)".to_owned(), false),
                Kind::Sep => (sep_pattern(&chunk.text).to_owned(), false),
            });
        }
        out
    }

    /// Runs are found by what they are made of: numbers and text in the same
    /// order. Whatever follows the last needed one may differ from file to
    /// file.
    fn runs_pattern(&self, needs: &Needs) -> Option<String> {
        let has_digits = |c: &Chunk| c.text.contains(|c: char| c.is_ascii_digit());
        let last_number = self.numbers.len();
        // Only the last number: found from the end, whatever stands before it.
        if let Some(at) = self.chunks.iter().rposition(|c| c.kind == Kind::Number)
            && needs.texts.is_empty()
            && needs.dates.is_empty()
            && !needs.numbers.is_empty()
            && needs.numbers.iter().all(|n| *n == last_number)
            && self.chunks.iter().filter(|c| has_digits(c)).count() > 1
            && !self.chunks[at + 1..].iter().any(has_digits)
        {
            // Standing free in the example, it must stand free in other names
            // too: the end of an id is not a number.
            let free = at == 0 || self.chunks[at - 1].text.ends_with(is_sep);
            let before = if free { r"(?:^|[ ._\-])" } else { "" };
            return Some(format!(r"{before}(?<number{last_number}>\d+)\D*$"));
        }
        let (mut number, mut text, mut date) = (0, 0, 0);
        let mut pieces: Vec<Piece> = Vec::new();
        // Text with digits in it (an id): where it ends can only be told from
        // what follows, so the pattern then covers the whole name.
        let mut whole = false;
        for chunk in &self.chunks {
            pieces.push(match &chunk.kind {
                Kind::Date(d) => {
                    date += 1;
                    (date_pattern(d, date, needs.date(date)), needs.date(date).is_some())
                }
                Kind::Number => {
                    number += 1;
                    let wanted = needs.number(number);
                    (if wanted { format!(r"(?<number{number}>\d+)") } else { r"\d+".to_owned() }, wanted)
                }
                _ => {
                    text += 1;
                    let (raw, trimmed) = (needs.raw(text), needs.trimmed(text));
                    let pattern = if has_digits(chunk) {
                        whole = true;
                        // The separator before the next number must be there.
                        let end = if chunk.text.ends_with(is_sep) { r"[ ._\-]+" } else { "" };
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
                    (pattern, raw || trimmed)
                }
            });
        }
        let last = pieces.iter().rposition(|(_, needed)| *needed)?;
        let end = if whole { pieces.len() } else { last + 1 };
        let mut out = format!("^{}", pieces[..end].iter().map(|(p, _)| p.as_str()).collect::<String>());
        if whole {
            out.push('$');
        } else if self.chunks[last].kind == Kind::Text {
            // A run of text ends where the next number starts, or the name ends.
            out.push_str(if end < pieces.len() { r"\d" } else { "$" });
        }
        Some(out)
    }
}
