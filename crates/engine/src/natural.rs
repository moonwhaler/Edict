//! Natural ("human") ordering: `file2` before `file10`, case-insensitive first.

use std::cmp::Ordering;

use unicode_normalization::UnicodeNormalization;

enum Chunk<'a> {
    Num(&'a str),
    Text(&'a str),
}

fn chunks(s: &str) -> impl Iterator<Item = Chunk<'_>> {
    let mut rest = s;
    std::iter::from_fn(move || {
        let first = rest.chars().next()?;
        let digit = first.is_ascii_digit();
        let end = rest.find(|c: char| c.is_ascii_digit() != digit).unwrap_or(rest.len());
        let (head, tail) = rest.split_at(end);
        rest = tail;
        Some(if digit { Chunk::Num(head) } else { Chunk::Text(head) })
    })
}

fn cmp_num(a: &str, b: &str) -> Ordering {
    let ta = a.trim_start_matches('0');
    let tb = b.trim_start_matches('0');
    ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb)).then_with(|| a.len().cmp(&b.len()))
}

/// The letter `c` is sorted as: lower case, and Latin letters without their
/// accents, so "Ärger" comes before "Zebra".
fn sort_letters(c: char) -> impl Iterator<Item = char> {
    let (first, second) = match c {
        'ß' | 'ẞ' => ('s', Some('s')),
        'æ' | 'Æ' => ('a', Some('e')),
        'œ' | 'Œ' => ('o', Some('e')),
        'ø' | 'Ø' => ('o', None),
        'ł' | 'Ł' => ('l', None),
        'đ' | 'Đ' => ('d', None),
        'ı' => ('i', None),
        'ё' | 'Ё' => ('е', None),
        _ => (std::iter::once(c).nfd().next().filter(char::is_ascii_alphabetic).unwrap_or(c), None),
    };
    first.to_lowercase().chain(second)
}

fn cmp_text(a: &str, b: &str) -> Ordering {
    if a.is_ascii() && b.is_ascii() {
        return a.bytes().map(|b| b.to_ascii_lowercase()).cmp(b.bytes().map(|b| b.to_ascii_lowercase()));
    }
    a.nfc().flat_map(sort_letters).cmp(b.nfc().flat_map(sort_letters))
}

pub fn compare(a: &str, b: &str) -> Ordering {
    let mut ca = chunks(a);
    let mut cb = chunks(b);
    loop {
        let ord = match (ca.next(), cb.next()) {
            (None, None) => break,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(Chunk::Num(x)), Some(Chunk::Num(y))) => cmp_num(x, y),
            (Some(Chunk::Text(x)), Some(Chunk::Text(y))) => cmp_text(x, y),
            (Some(Chunk::Num(_)), Some(Chunk::Text(_))) => Ordering::Less,
            (Some(Chunk::Text(_)), Some(Chunk::Num(_))) => Ordering::Greater,
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.cmp(b)
}

pub fn compare_os(a: &std::ffi::OsStr, b: &std::ffi::OsStr) -> Ordering {
    compare(&a.to_string_lossy(), &b.to_string_lossy()).then_with(|| a.cmp(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_naturally() {
        let mut v = vec!["file10", "File2", "file1", "file02", "a", "file2", "10", "9"];
        v.sort_by(|a, b| compare(a, b));
        assert_eq!(v, vec!["9", "10", "a", "file1", "File2", "file2", "file02", "file10"]);
    }

    #[test]
    fn accented_letters_sort_with_their_base_letter() {
        let sorted =
            ["Ärger 1", "Arger 2", "E\u{301}cole", "Ecole 2", "Œuvre", "ofen", "Øre", "Straße", "Strauß", "Zebra"];
        let mut v = sorted.to_vec();
        v.reverse();
        v.sort_by(|a, b| compare(a, b));
        assert_eq!(v, sorted);
        let mut cyrillic = vec!["яма", "ёлка", "йод", "ель", "июнь"];
        cyrillic.sort_by(|a, b| compare(a, b));
        assert_eq!(cyrillic, ["ёлка", "ель", "июнь", "йод", "яма"]);
    }

    proptest::proptest! {
        #[test]
        fn the_order_is_total(mut v in proptest::collection::vec("[aAäÄzZß1é0e\u{301} ]{0,5}", 3)) {
            v.sort_by(|a, b| compare(a, b));
            proptest::prop_assert!(compare(&v[0], &v[1]).is_le() && compare(&v[1], &v[2]).is_le());
            proptest::prop_assert!(compare(&v[0], &v[2]).is_le());
            proptest::prop_assert_eq!(compare(&v[0], &v[1]), compare(&v[1], &v[0]).reverse());
        }
    }
}
