//! Text helpers shared by steps and template filters.

use unicode_segmentation::UnicodeSegmentation;

fn is_word_boundary(c: char) -> bool {
    c.is_whitespace() || matches!(c, '-' | '_' | '(' | '[' | '{' | '.' | '/' | '+' | '&' | ',')
}

/// "the dark side_of the-moon" -> "The Dark Side_Of The-Moon".
pub fn title_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut start = true;
    for c in s.chars() {
        if start && c.is_alphabetic() {
            out.extend(c.to_uppercase());
            start = false;
        } else {
            if c.is_alphabetic() {
                out.extend(c.to_lowercase());
            } else {
                out.push(c);
            }
            start = is_word_boundary(c);
            if c.is_alphanumeric() {
                start = false;
            }
        }
    }
    out
}

/// First letter upper case, the rest lower case.
pub fn sentence_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut done = false;
    for c in s.chars() {
        if !done && c.is_alphabetic() {
            out.extend(c.to_uppercase());
            done = true;
        } else {
            out.extend(c.to_lowercase());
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
    let len = g.len() as i64;
    let norm = |i: i64| -> usize { (if i < 0 { (len + i).max(0) } else { i.min(len) }) as usize };
    let a = start.map_or(0, norm);
    let b = end.map_or(g.len(), norm);
    if a >= b { String::new() } else { g[a..b].concat() }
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
