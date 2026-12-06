//! Dates as the condition builder writes them, and the calendar the date
//! picker shows. The text is what the engine reads: `2024-07-15` for a
//! day, `2024-07-15 14:30` for a minute, `2024-07` for a month and `2024`
//! for a year.

use jiff::civil::{Date, DateTime};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parts {
    pub year: i32,
    pub month: i32,
    pub day: i32,
    pub hour: i32,
    pub minute: i32,
    /// The text names a time, not only a day.
    pub timed: bool,
    /// How exact the text is: 0 a year, 1 a month, 2 a day, 3 a time.
    pub level: i32,
}

/// The date `text` stands for; `None` when the engine couldn't read it.
pub fn parse(text: &str) -> Option<Parts> {
    let text = text.trim();
    let digits = |t: &str| t.bytes().all(|b| b.is_ascii_digit());
    let coarse = |year: &str, month: i32, level| {
        Some(Parts { year: year.parse().ok()?, month, day: 1, hour: 0, minute: 0, timed: false, level })
    };
    if text.len() == 4 && digits(text) {
        return coarse(text, 1, 0);
    }
    if let Some((y, m)) = text.split_once('-').filter(|(y, m)| y.len() == 4 && m.len() == 2 && digits(y) && digits(m)) {
        return coarse(y, m.parse().ok().filter(|m| (1..=12).contains(m))?, 1);
    }
    let timed = text.contains(':');
    let at: DateTime = if timed { text.parse().ok()? } else { text.parse::<Date>().ok()?.into() };
    Some(Parts {
        year: at.year().into(),
        month: at.month().into(),
        day: at.day().into(),
        hour: at.hour().into(),
        minute: at.minute().into(),
        timed,
        level: if timed { 3 } else { 2 },
    })
}

fn date(year: i32, month: i32, day: i32) -> Option<Date> {
    Date::new(year.try_into().ok()?, month.try_into().ok()?, day.try_into().ok()?).ok()
}

/// The text for a date, as exact as its level says; a day that month
/// doesn't have becomes its last.
pub fn text(p: Parts) -> String {
    match p.level {
        0 => return format!("{:04}", p.year),
        1 => return format!("{:04}-{:02}", p.year, p.month.clamp(1, 12)),
        _ => {}
    }
    let last = date(p.year, p.month, 1).map_or(28, |d| i32::from(d.days_in_month()));
    let day = format!("{:04}-{:02}-{:02}", p.year, p.month.clamp(1, 12), p.day.clamp(1, last));
    if p.timed { format!("{day} {:02}:{:02}", p.hour.clamp(0, 23), p.minute.clamp(0, 59)) } else { day }
}

/// A month on a calendar sheet whose weeks start on `week_start`
/// (0 Monday … 6 Sunday): empty cells before the 1st, days in the month,
/// days in the month before.
pub fn grid(year: i32, month: i32, week_start: i32) -> (i32, i32, i32) {
    let Some(first) = date(year, month, 1) else { return (0, 30, 30) };
    let offset = (i32::from(first.weekday().to_monday_zero_offset()) - week_start).rem_euclid(7);
    let before = first.yesterday().map_or(30, |d| i32::from(d.days_in_month()));
    (offset, first.days_in_month().into(), before)
}

/// The day a shortcut of the picker means, seen from `today`.
pub fn preset(id: &str, today: Date) -> Option<Date> {
    use jiff::ToSpan;
    match id {
        "today" => Some(today),
        "yesterday" => today.yesterday().ok(),
        "week" => today.checked_sub(7.days()).ok(),
        "month" => today.checked_sub(30.days()).ok(),
        "month_start" => Some(today.first_of_month()),
        "year_start" => Some(today.first_of_year()),
        "last_month" => today.first_of_month().yesterday().ok(),
        "last_year" => today.first_of_year().yesterday().ok(),
        _ => None,
    }
}

pub fn today() -> Date {
    jiff::ZonedDateTime::now().date()
}

pub fn parts(d: Date) -> Parts {
    Parts {
        year: d.year().into(),
        month: d.month().into(),
        day: d.day().into(),
        hour: 0,
        minute: 0,
        timed: false,
        level: 2,
    }
}

/// Regions whose calendars start the week on Sunday or Saturday (CLDR).
const SUNDAY: &str = "AG AS BD BR BS BT BW BZ CA CO DM DO ET GT GU HK HN ID IL IN JM JP KE KH KR LA MH MM MO MT MX MZ \
                      NI NP PA PE PH PK PR PT PY SA SG SV TH TT TW UM US VE VI WS YE ZA ZW";
const SATURDAY: &str = "AE AF BH DJ DZ EG IQ IR JO KW LY OM QA SD SY";

/// The first day of the week (0 Monday … 6 Sunday) for a locale name such
/// as `en_US.UTF-8`; Monday when it names no region.
pub fn week_start(locale: &str) -> i32 {
    let region = locale.split(['.', '@']).next().and_then(|l| l.split(['_', '-']).nth(1)).unwrap_or_default();
    let region = region.to_ascii_uppercase();
    let listed = |list: &str| region.len() == 2 && list.split_whitespace().any(|r| r == region);
    if listed(SUNDAY) {
        6
    } else if listed(SATURDAY) {
        5
    } else {
        0
    }
}

/// The locale that decides the calendar's look, from the environment.
pub fn time_locale() -> String {
    ["LC_ALL", "LC_TIME", "LANG"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_read_and_written_the_way_the_engine_reads_them() {
        let day = parse("2024-07-15").unwrap();
        assert_eq!((day.year, day.month, day.day, day.timed), (2024, 7, 15, false));
        assert_eq!(text(day), "2024-07-15");
        for written in ["2024-07-15 14:05", "2024-07-15T14:05", "2024-07-15 14:05:30"] {
            let p = parse(written).unwrap();
            assert_eq!((p.hour, p.minute, p.timed), (14, 5, true), "{written}");
            assert_eq!(text(p), "2024-07-15 14:05");
        }
        let year = parse("2024").unwrap();
        assert_eq!((year.year, year.level, text(year).as_str()), (2024, 0, "2024"));
        let month = parse("2024-07").unwrap();
        assert_eq!((month.year, month.month, month.level, text(month).as_str()), (2024, 7, 1, "2024-07"));
        for bad in ["", "24", "20245", "2024-13", "2024-7", "15.07.2024", "2024-02-30", "soon"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        // A day the month doesn't have becomes its last day.
        assert_eq!(text(Parts { month: 2, day: 31, ..day }), "2024-02-29");
        // What the picker writes, the engine accepts as a date.
        let condition = edict_engine::template::Condition::parse("modified >= '2024-07-15 14:05'");
        assert!(condition.is_ok());
    }

    #[test]
    fn calendar_sheets_and_shortcuts() {
        // July 2024 starts on a Monday, has 31 days and follows a 30-day June.
        assert_eq!(grid(2024, 7, 0), (0, 31, 30));
        assert_eq!(grid(2024, 7, 6), (1, 31, 30), "weeks starting on Sunday");
        assert_eq!(grid(2024, 3, 0), (4, 31, 29), "a Friday, after a leap February");
        assert_eq!(grid(2025, 1, 0), (2, 31, 31), "December comes before January");
        let today = jiff::civil::date(2024, 3, 1);
        let day = |id| preset(id, today).map(|d| d.to_string()).unwrap_or_default();
        assert_eq!(day("today"), "2024-03-01");
        assert_eq!(day("yesterday"), "2024-02-29");
        assert_eq!(day("week"), "2024-02-23");
        assert_eq!(day("month_start"), "2024-03-01");
        assert_eq!(day("year_start"), "2024-01-01");
        assert_eq!(day("last_month"), "2024-02-29");
        assert_eq!(day("last_year"), "2023-12-31");
        assert_eq!(week_start("de_DE.UTF-8"), 0);
        assert_eq!(week_start("en_US.UTF-8"), 6);
        assert_eq!(week_start("en-US"), 6);
        assert_eq!(week_start("ar_EG"), 5);
        assert_eq!(week_start("C"), 0);
    }
}
