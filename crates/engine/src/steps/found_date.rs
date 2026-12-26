//! Dates written inside a name.

use std::ops::Range;
use std::sync::LazyLock;

use jiff::civil::Date;
use regex::{Captures, Regex};

/// `2024-07-15`, `2024.7.5`: the year first.
static YEAR_FIRST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?<y>(?:19|20)[0-9]{2})[-._ ](?<m>[0-9]{1,2})[-._ ](?<d>[0-9]{1,2})").expect("valid")
});
/// `15.07.2024`, `31-12-2024`: the year last.
static YEAR_LAST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?<a>[0-9]{1,2})(?:(?<dot>\.)|[-_])(?<b>[0-9]{1,2})[-._](?<y>(?:19|20)[0-9]{2})").expect("valid")
});
static DIGITS: LazyLock<Regex> = LazyLock::new(|| Regex::new("[0-9]+").expect("valid"));

fn number(digits: &str) -> i8 {
    digits.parse().unwrap_or(0)
}

fn date(year: &str, month: i8, day: i8) -> Option<Date> {
    Date::new(year.parse().ok()?, month, day).ok()
}

/// The day comes first when dots separate the numbers. With other separators
/// `07-08-2024` can be read in two ways and is not taken for a date.
fn year_last(c: &Captures<'_>) -> Option<Date> {
    let (a, b) = (number(&c["a"]), number(&c["b"]));
    let day_first = date(&c["y"], b, a);
    let month_first = date(&c["y"], a, b);
    match (day_first, month_first) {
        (Some(d), Some(m)) if d != m && c.name("dot").is_none() => None,
        (d, m) => d.or(m),
    }
}

/// `20240715`, also with the time right behind it (`20240715143005`). Longer
/// or shorter runs of digits are not dates.
fn compact(run: &str) -> Option<Date> {
    if !matches!(run.len(), 8 | 12 | 14) || !(run.starts_with("19") || run.starts_with("20")) {
        return None;
    }
    let pair = |at: usize| run.get(at..at + 2).map_or(0, number);
    let time = pair(8) < 24 && pair(10) < 60 && pair(12) < 60;
    date(&run[..4], pair(4), pair(6)).filter(|_| time)
}

/// The first date in `s` that is in the calendar, and where it stands.
pub fn find(s: &str) -> Option<(Date, Range<usize>)> {
    let apart = |r: &Range<usize>| {
        let digit = |b: Option<&u8>| b.is_some_and(u8::is_ascii_digit);
        !digit(s.as_bytes()[..r.start].last()) && !digit(s.as_bytes().get(r.end))
    };
    let written = |re: &'static Regex, read: fn(&Captures<'_>) -> Option<Date>| {
        re.captures_iter(s).find_map(|c| {
            let range = c.get_match().range();
            read(&c).filter(|_| apart(&range)).map(|d| (d, range))
        })
    };
    [
        written(&YEAR_FIRST, |c| date(&c["y"], number(&c["m"]), number(&c["d"]))),
        DIGITS.find_iter(s).find_map(|m| compact(m.as_str()).map(|d| (d, m.range()))),
        written(&YEAR_LAST, year_last),
    ]
    .into_iter()
    .flatten()
    .min_by_key(|(_, range)| range.start)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_as_names_hold_them() {
        for (name, found) in [
            ("2024-07-15 beach", "2024-07-15"),
            ("scan 2024.7.5", "2024-07-05"),
            ("IMG-20240715-WA0003", "2024-07-15"),
            ("PXL_20240715_143005123", "2024-07-15"),
            ("clip20240715143005", "2024-07-15"),
            ("Rechnung 15.07.2024", "2024-07-15"),
            ("Rechnung 07.08.2024", "2024-08-07"),
            ("invoice 12-31-2024", "2024-12-31"),
            ("31_12_2024", "2024-12-31"),
            ("v2024-02-31 2024-03-01", "2024-03-01"),
        ] {
            let (date, range) = find(name).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(date.to_string(), found, "{name}");
            assert!(!name[range].contains(char::is_alphabetic), "{name}");
        }
        for name in [
            "2024-02-31",
            "120190612345",
            "201906123456",
            "20241345",
            "07-08-2024",
            "12024-07-15",
            "2024-07-155",
            "Movie 2024 1080p",
            // Digits of other scripts are not ASCII.
            "20०१",
            "20१２३４",
        ] {
            assert_eq!(find(name), None, "{name}");
        }
    }
}
