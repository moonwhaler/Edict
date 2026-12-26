//! Text helpers shared by steps and template filters.

use std::borrow::Cow;
use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

/// The composed form of `s`: names from macOS may spell `é` as `e` and an
/// accent, which looks the same as the typed letter but does not match it.
pub fn nfc(s: &str) -> Cow<'_, str> {
    if unicode_normalization::is_nfc(s) { Cow::Borrowed(s) } else { Cow::Owned(s.nfc().collect()) }
}

/// `edit` applied to the composed form of `s`. Text it leaves alone keeps its
/// spelling byte for byte.
pub fn edit_composed(s: &str, edit: impl FnOnce(&str) -> String) -> String {
    let composed = nfc(s);
    let out = edit(&composed);
    if out == composed { s.to_owned() } else { out }
}

fn is_word_boundary(c: char) -> bool {
    c.is_whitespace() || matches!(c, '-' | '–' | '—' | '_' | '(' | '[' | '{' | '.' | '/' | '+' | '&' | ',')
}

/// Runs `f` on every word of `s`, with the punctuation around it.
fn map_words(s: &str, f: impl Fn(&str) -> String) -> String {
    let mut out = String::with_capacity(s.len());
    for piece in s.split_inclusive(is_word_boundary) {
        let word = piece.strip_suffix(is_word_boundary).unwrap_or(piece);
        out.push_str(&f(word));
        out.push_str(&piece[word.len()..]);
    }
    out
}

/// "the dark side_of the-moon" -> "The Dark Side_Of The-Moon". The other
/// letters become lower case, except in episode codes, Roman numerals and,
/// unless the whole text is in capitals, in words like "DNA" or "iPhone".
pub fn title_case(s: &str) -> String {
    let shouting = !s.split(is_word_boundary).any(|w| !is_season_code(core(w)) && lower_count(w) >= 2);
    map_words(s, |word| {
        let core = core(word);
        if is_season_code(core) || is_numeral(core) {
            word.to_uppercase()
        } else if !shouting && has_own_capitals(core) {
            word.to_owned()
        } else {
            raise_first(&word.to_lowercase())
        }
    })
}

/// Capitalises the words without a capital and leaves the others alone.
pub fn capitalize_words(s: &str) -> String {
    map_words(s, |word| if word.chars().any(char::is_uppercase) { word.to_owned() } else { raise_first(word) })
}

/// First letter upper case, the rest lower case.
pub fn sentence_case(s: &str) -> String {
    capitalize_first(&s.to_lowercase())
}

/// First letter upper case, the rest as it is.
pub fn capitalize_first(s: &str) -> String {
    match s.char_indices().find(|(_, c)| c.is_alphabetic()) {
        Some((at, c)) => raise_at(s, at, c),
        None => s.to_owned(),
    }
}

/// The first letter in upper case, when no digit comes before it ("2nd").
fn raise_first(word: &str) -> String {
    match word.char_indices().find(|(_, c)| c.is_alphanumeric()) {
        Some((at, c)) if c.is_alphabetic() => raise_at(word, at, c),
        _ => word.to_owned(),
    }
}

fn raise_at(s: &str, at: usize, c: char) -> String {
    format!("{}{}{}", &s[..at], c.to_uppercase(), &s[at + c.len_utf8()..])
}

/// A word without the punctuation around it.
fn core(word: &str) -> &str {
    word.trim_matches(|c: char| !c.is_alphanumeric())
}

fn lower_count(word: &str) -> usize {
    word.chars().filter(|c| c.is_lowercase()).count()
}

/// `S01`, `E02`, `S01E02`, `S01E02E03`.
fn is_season_code(word: &str) -> bool {
    static CODE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^(?:s\d{1,3}(?:e\d{1,4})*|e\d{1,4})$").expect("valid"));
    CODE.is_match(word)
}

/// A Roman numeral from 2 to 39. In lower case, the ones that are also words
/// or names ("vi", "xi") don't count.
fn is_numeral(word: &str) -> bool {
    let lower = word.to_lowercase();
    let one_case = word == lower || word == word.to_uppercase();
    one_case
        && !matches!(word, "vi" | "xi" | "xx" | "xxx")
        && word.len() >= 2
        && lower.bytes().all(|b| matches!(b, b'i' | b'v' | b'x'))
        && (2..=39).any(|n| roman(n) == lower)
}

/// Whether a word's capitals are part of how it is written: short ones
/// ("DNA", "PhD", "4K") and those with a capital inside ("iPhone", "McDonald").
fn has_own_capitals(word: &str) -> bool {
    let letters: Vec<char> = word.chars().filter(|c| c.is_alphabetic()).collect();
    let upper = letters.iter().filter(|c| c.is_uppercase()).count();
    let short = letters.len() <= 3
        && letters.last().is_some_and(|c| c.is_uppercase())
        && (letters.len() >= 2 || word.contains(|c: char| c.is_ascii_digit()));
    short || (letters.iter().skip(1).any(|c| c.is_uppercase()) && lower_count(word) > upper)
}

/// Emoji and other pictures, which have no spelling in letters.
fn is_picture(c: char) -> bool {
    matches!(c, '\u{1F000}'..='\u{1FAFF}' | '\u{2600}'..='\u{27BF}' | '\u{2B00}'..='\u{2BFF}')
}

/// Plain ASCII: "Ä" becomes "A", "北京" "Bei Jing". Emoji and characters without
/// a spelling become `replacement`, a run of emoji only one.
pub fn ascii(s: &str, replacement: &str) -> String {
    let mut spelled = String::with_capacity(s.len());
    // What joins or colours emoji is not a character of its own.
    for c in nfc(s).chars().filter(|c| !matches!(c, '\u{FE00}'..='\u{FE0F}' | '\u{200D}' | '\u{20E3}')) {
        // "1½" is "1 1/2", not "11/2".
        if matches!(c, '¼'..='¾' | '⅐'..='⅞' | '↉') && spelled.ends_with(|c: char| c.is_ascii_digit()) {
            spelled.push(' ');
        }
        spelled.push(c);
    }
    let mut out = String::with_capacity(spelled.len());
    let mut rest = spelled.as_str();
    while !rest.is_empty() {
        let (words, tail) = rest.split_at(rest.find(is_picture).unwrap_or(rest.len()));
        out.push_str(&deunicode::deunicode_with_tofu(words, replacement));
        rest = tail.trim_start_matches(is_picture);
        if rest.len() < tail.len() {
            out.push_str(replacement);
        }
    }
    out
}

/// Runs of whitespace become one space; ends are trimmed.
pub fn collapse_whitespace(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Slices by user-perceived characters; negative indices count from the end.
pub fn slice(s: &str, start: Option<i64>, end: Option<i64>) -> String {
    let g: Vec<&str> = s.graphemes(true).collect();
    let a = start.map_or(0, |i| position(g.len(), i));
    let b = end.map_or(g.len(), |i| position(g.len(), i));
    if a >= b { String::new() } else { g[a..b].concat() }
}

/// The position `index` means in a text of `len` characters: negative ones
/// count from the end, and those outside the text are its start or end.
pub fn position(len: usize, index: i64) -> usize {
    let len = len as i64;
    (if index < 0 { (len + index).max(0) } else { index.min(len) }) as usize
}

/// Where `part` first occurs in `s` as whole user-perceived characters,
/// however either of them stores accents. An empty `part` occurs nowhere.
pub fn find(s: &str, part: &str) -> Option<Range<usize>> {
    let (s, part) = (nfc(s), nfc(part));
    let s: Vec<&str> = s.graphemes(true).collect();
    let part: Vec<&str> = part.graphemes(true).collect();
    let start = (0..s.len()).find(|&i| s[i..].starts_with(&part))?;
    (!part.is_empty()).then_some(start..start + part.len())
}

pub fn grapheme_len(s: &str) -> usize {
    s.graphemes(true).count()
}

/// 1 -> i, 4 -> iv, 1994 -> mcmxciv. Values outside 1..=3999 stay decimal.
pub fn roman(n: i64) -> String {
    if !(1..=3999).contains(&n) {
        return n.to_string();
    }
    const TABLE: &[(i64, &str)] = &[
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut n = n;
    let mut out = String::new();
    for &(v, s) in TABLE {
        while n >= v {
            out.push_str(s);
            n -= v;
        }
    }
    out
}

/// 1 -> a, 26 -> z, 27 -> aa (spreadsheet columns). Values below 1 stay decimal.
pub fn alpha(n: i64) -> String {
    if n < 1 {
        return n.to_string();
    }
    let mut n = n;
    let mut out = Vec::new();
    while n > 0 {
        n -= 1;
        out.push(char::from(b'a' + (n % 26) as u8));
        n /= 26;
    }
    out.iter().rev().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cases() {
        assert_eq!(title_case("the dark side_of the-moon"), "The Dark Side_Of The-Moon");
        assert_eq!(title_case("don't STOP (live)"), "Don't Stop (Live)");
        assert_eq!(title_case("2nd album"), "2nd Album");
        assert_eq!(sentence_case("HELLO World"), "Hello world");
        assert_eq!(collapse_whitespace("  a \t b  "), "a b");
    }

    #[test]
    fn title_case_keeps_what_is_written_in_capitals() {
        for (name, title) in [
            ("report on DNA", "Report On DNA"),
            ("IBM memo", "IBM Memo"),
            ("AC-DC live", "AC-DC Live"),
            ("part_II", "Part_II"),
            ("PART II", "Part II"),
            ("rocky iii", "Rocky III"),
            ("vi and xi", "Vi And Xi"),
            ("show s01e02 pilot", "Show S01E02 Pilot"),
            ("SHOW NAME s01e02", "Show Name S01E02"),
            ("my iPhone and McDonald", "My iPhone And McDonald"),
            ("movie 4K x264", "Movie 4K X264"),
            ("IBM MEMO", "Ibm Memo"),
            // Words after an opening quote.
            ("the 'best' of", "The 'Best' Of"),
            ("“hello” world", "“Hello” World"),
            ("«été» „neu“", "«Été» „Neu“"),
            ("rock 'n' roll, don't", "Rock 'N' Roll, Don't"),
            ("ärger im büro", "Ärger Im Büro"),
            ("война и мир", "Война И Мир"),
        ] {
            assert_eq!(title_case(name), title);
            assert_eq!(title_case(title), title, "a second time");
        }
        assert_eq!(capitalize_words("NASA report on iPhone"), "NASA Report On iPhone");
        assert_eq!(capitalize_first("the NASA report"), "The NASA report");
    }

    #[test]
    fn plain_ascii() {
        for (text, plain) in [
            ("Käse", "Kase"),
            ("Ka\u{308}se", "Kase"),
            ("北京", "Bei Jing"),
            ("party 🎉🎂 time", "party _ time"),
            ("❤️.x", "_.x"),
            ("1½ cups", "1 1/2 cups"),
            ("½", "1/2"),
        ] {
            assert_eq!(ascii(text, "_"), plain);
        }
    }

    #[test]
    fn untouched_text_keeps_its_spelling() {
        let decomposed = "Cafe\u{301}";
        assert_eq!(edit_composed(decomposed, |s| s.replace('x', "y")), decomposed);
        assert_eq!(edit_composed(decomposed, |s| s.replace('é', "e")), "Cafe");
    }

    #[test]
    fn slicing() {
        assert_eq!(slice("héllo", Some(0), Some(2)), "hé");
        assert_eq!(slice("hello", Some(-3), None), "llo");
        assert_eq!(slice("hello", None, Some(-1)), "hell");
        assert_eq!(slice("hi", Some(5), None), "");
        assert_eq!(slice("e\u{301}x", Some(0), Some(1)), "e\u{301}");
    }

    #[test]
    fn numerals() {
        assert_eq!(roman(1994), "mcmxciv");
        assert_eq!(alpha(1), "a");
        assert_eq!(alpha(26), "z");
        assert_eq!(alpha(27), "aa");
        assert_eq!(alpha(702), "zz");
        assert_eq!(alpha(703), "aaa");
    }
}
