use std::collections::HashMap;

use jiff::tz::TimeZone;

use super::eval::CounterValue;
use super::*;
use crate::value::Value;

struct L {
    tokens: HashMap<&'static str, Value>,
    params: HashMap<&'static str, Value>,
    counter: Option<CounterValue>,
    tz: TimeZone,
}

impl L {
    fn new() -> Self {
        let tz = TimeZone::fixed(jiff::tz::offset(2));
        let date: jiff::ZonedDateTime = "2024-03-09T23:30:00+02:00[+02:00]".parse().unwrap();
        let tokens = HashMap::from([
            ("artist", Value::Str("AC/DC".into())),
            ("title", Value::Str("back in black".into())),
            ("track", Value::Str("3/12".into())),
            ("year", Value::Int(1980)),
            ("empty", Value::Str(String::new())),
            ("modified", Value::DateTime(date)),
            ("album", Value::Missing),
        ]);
        let params = HashMap::from([("disc", Value::Str("2".into()))]);
        Self { tokens, params, counter: Some(CounterValue { value: Value::Int(7), width: None, auto_width: 3 }), tz }
    }
}

impl Lookup for L {
    fn token(&self, name: &str) -> Value {
        self.tokens.get(name).cloned().unwrap_or(Value::Missing)
    }
    fn param(&self, name: &str) -> Option<Value> {
        self.params.get(name).cloned()
    }
    fn counter(&self, name: Option<&str>) -> Option<CounterValue> {
        if name.is_none() { self.counter.clone() } else { None }
    }
    fn tz(&self) -> &TimeZone {
        &self.tz
    }
}

fn r(t: &str) -> Result<String, Fault> {
    Template::parse(t).unwrap().render(&L::new())
}

fn err(t: &str) -> TemplateError {
    Template::parse(t).unwrap_err()
}

#[test]
fn renders() {
    assert_eq!(r("plain").unwrap(), "plain");
    assert_eq!(r("{{literal}}").unwrap(), "{literal}");
    assert_eq!(r("{artist} - {title|title}").unwrap(), "AC_DC - Back In Black");
    assert_eq!(r("{track|num:02}").unwrap(), "03");
    assert_eq!(r("{year:6}").unwrap(), "001980");
    assert_eq!(r("{n:003} {n:3} {n:03} {n:auto}").unwrap(), "007 007 007 007");
    assert_eq!(r("{n|roman|upper}").unwrap(), "VII");
    assert_eq!(r("{modified:%Y-%m-%d_%H%M}").unwrap(), "2024-03-09_2330");
    assert_eq!(r("{modified|utc:%Y-%m-%d_%H%M}").unwrap(), "2024-03-09_2130");
    assert_eq!(r("{modified}").unwrap(), "2024-03-09");
    assert_eq!(r("{album ?? 'Unknown'}").unwrap(), "Unknown");
    assert_eq!(r("{album ?? artist ?? 'x'}").unwrap(), "AC_DC");
    assert_eq!(r("{empty|default('none')}").unwrap(), "none");
    assert_eq!(r("{title[0..4]}").unwrap(), "back");
    assert_eq!(r("{title[-5..]|upper}").unwrap(), "BLACK");
    assert_eq!(r("{$disc:2}").unwrap(), "02");
    assert_eq!(r("{title|replace(' ', '_')}").unwrap(), "back_in_black");
    assert_eq!(r("{'a:b' }").unwrap(), "a:b");
    assert_eq!(r("{title|replace('}', '{')}").unwrap(), "back in black");
}

#[test]
fn missing_values_are_errors_not_empty_text() {
    assert_eq!(r("{album}").unwrap_err(), Fault::Missing("album".into()));
    assert_eq!(r("{album ?? nothing}").unwrap_err(), Fault::Missing("album".into()));
}

#[test]
fn a_written_fallback_needs_no_format() {
    assert_eq!(r("{nothing ?? 'undated':%Y}").unwrap(), "undated");
    assert_eq!(r("{nothing ?? '':02}").unwrap(), "");
    assert_eq!(r("{nothing ?? 'x'|upper:auto}").unwrap(), "X");
    assert_eq!(r("{nothing ?? '7':02}").unwrap(), "07", "a number still gets its zeros");
    assert_eq!(r("{modified ?? 'undated':%Y}").unwrap(), "2024");
    assert!(r("{'undated':%Y}").is_err() && r("{nothing ?? title:%Y}").is_err());
}

#[test]
fn accents_match_however_they_are_spelled() {
    assert!(c("'Cafe\u{301}' ~ 'é'").unwrap() && c("'Café' ~ 'e\u{301}'").unwrap());
    assert!(c("'CAFE\u{301}' == 'café'").unwrap() && c("'Cafe\u{301}' in ['café']").unwrap());
    assert!(c("'Cafe\u{301}' <= 'café'").unwrap());
    assert_eq!(r("{'Cafe\u{301}'|replace('é', 'e')}").unwrap(), "Cafe");
    assert_eq!(r("{'Cafe\u{301}'|remove('é')}").unwrap(), "Caf");
}

#[test]
fn runtime_errors() {
    assert!(matches!(r("{title:02}"), Err(Fault::CannotPad(_))));
    assert!(matches!(r("{title:%Y}"), Err(Fault::NotADate(_))));
    assert!(matches!(r("{title:auto}"), Err(Fault::AutoWithoutCounter)));
    assert!(matches!(r("{$nope}"), Err(Fault::UnknownParam(_))));
    assert!(matches!(r("{n.other}"), Err(Fault::UnknownCounter(_))));
}

#[test]
fn parse_errors_have_spans() {
    let e = err("ab{title");
    assert_eq!(e.span, 2..8);
    let e = err("x}");
    assert_eq!(e.span, 1..2);
    let e = err("{title|}");
    assert!(e.to_string().contains("filter name"), "{e:?}");
    let e = err("{title:xyz}");
    assert_eq!(e.span, 7..10);
    let e = err("{}");
    assert!(e.to_string().contains("empty"));
    let e = err("{a b}");
    assert_eq!(e.span, 3..4);
    let e = err("{'open}");
    assert!(e.to_string().contains("unclosed") || e.to_string().contains("unterminated"), "{e:?}");
    assert!(err("{n.a.b}").to_string().contains("counters"));
}

#[test]
fn slices_and_ranges_lex() {
    let t = Template::parse("{title[1..3]}").unwrap();
    let Part::Expr(e) = &t.parts[0] else { panic!() };
    assert_eq!(e.alts[0].slice, Some(Slice { start: Some(1), end: Some(3) }));
    let t = Template::parse("{title[..-2]}").unwrap();
    let Part::Expr(e) = &t.parts[0] else { panic!() };
    assert_eq!(e.alts[0].slice, Some(Slice { start: None, end: Some(-2) }));
}

#[test]
fn filter_checks() {
    let t = Template::parse("{a|lower|nope|replace('x')|lpad(3)}").unwrap();
    let errs = t.check_filters();
    assert_eq!(errs.len(), 2);
    assert!(errs[0].to_string().contains("unknown filter"));
    assert!(errs[1].to_string().contains("replace(find, with)"));
}

#[test]
fn references() {
    let t = Template::parse("{artist ?? $who} {n} {n.disc} {'lit'}").unwrap();
    let refs: Vec<Primary> = t.references().into_iter().map(|r| r.primary).collect();
    assert_eq!(
        refs,
        vec![
            Primary::Token("artist".into()),
            Primary::Param("who".into()),
            Primary::Counter(None),
            Primary::Counter(Some("disc".into())),
        ]
    );
}

mod props {
    use proptest::prelude::*;

    use super::*;

    proptest! {
        #[test]
        fn parser_never_panics(s in "\\PC{0,40}") {
            let _ = Template::parse(&s);
        }

        #[test]
        fn parser_never_panics_on_template_like_input(s in "[a-z{}|:.?$'\\[\\]()0-9 ,-]{0,30}") {
            let _ = Template::parse(&s);
        }

        #[test]
        fn literal_text_round_trips(s in "[^{}]{0,30}") {
            let t = Template::parse(&s).unwrap();
            prop_assert_eq!(t.render(&L::new()).unwrap(), s);
        }
    }
}

fn c(src: &str) -> Result<bool, Fault> {
    Condition::parse(src).unwrap_or_else(|e| panic!("{src}: {e:?}")).eval(&L::new())
}

#[test]
fn conditions_evaluate() {
    assert!(c("year == 1980").unwrap());
    assert!(c("year > 1979 and year < 1981").unwrap());
    assert!(c("year >= '1980'").unwrap());
    assert!(c("artist == 'ac/dc'").unwrap(), "text equality ignores case");
    assert!(c("artist != 'Queen'").unwrap());
    assert!(c("title ~ '^back'").unwrap());
    assert!(!c("title ~ '^Back'").unwrap());
    assert!(c("title ~ '(?i)^Back'").unwrap());
    assert!(c("track|num in [1, 2, 3]").unwrap());
    assert!(c("not exists(album)").unwrap());
    assert!(c("exists(artist) and (year < 1900 or title)").unwrap());
    assert!(!c("empty").unwrap());
    assert!(c("album ?? 'x'").unwrap());
    assert!(c("modified >= '2024-03-09' and modified < '2024-03-10'").unwrap());
    assert!(c("modified|format('%Y') == '2024'").unwrap());
    assert!(c("$disc == 2").unwrap());
    assert!(c("n > 5").unwrap());
    assert!(!c("modified == 'not a date'").unwrap() && c("modified != 'not a date'").unwrap());
    // A day stands for the whole day; a time is as exact as it is written.
    assert!(c("modified == '2024-03-09' and modified <= '2024-03-09' and '2024-03-09' >= modified").unwrap());
    assert!(!c("modified > '2024-03-09' or modified != '2024-03-09' or modified == '2024-03-10'").unwrap());
    assert!(c("modified == '2024-03-09 23:30' and modified == '2024-03-09T23:30:00'").unwrap());
    assert!(c("modified > '2024-03-09 23:29' and modified < '2024-03-09 23:31'").unwrap());
    // A year or a month alone stands for all of it.
    assert!(
        c("modified == '2024' and modified == '2024-03' and modified <= '2024-03' and modified >= '2024'").unwrap()
    );
    assert!(!c("modified > '2024' or modified < '2024-03' or modified == '2023' or modified == '2024-04'").unwrap());
    assert!(c("modified > '2023' and modified < '2024-04' and modified == 2024 and modified > 2023").unwrap());
    assert!(!c("modified == '2024-13'").unwrap());
    assert!(matches!(c("album == 'x'"), Err(Fault::Missing(_))));
}

#[test]
fn text_that_is_no_date_has_no_order() {
    for when in ["modified >= '2024-7-1'", "modified <= '01.07.2024'", "'soon' > modified"] {
        assert!(matches!(c(when), Err(Fault::UnreadableDate(_))), "{when}");
    }
}

#[test]
fn unreadable_dates_are_found_before_running() {
    use crate::value::Value;
    let params = [("since".to_owned(), Value::Str("1.7.2024".into()))].into();
    let found = |src: &str| -> Vec<String> {
        let c = Condition::parse(src).unwrap();
        c.unreadable_dates(&params).into_iter().map(|e| format!("{} @{}", e, e.span.start)).collect()
    };
    assert_eq!(found("modified >= '2024-7-1'"), ["unreadable date \"2024-7-1\", write it like 2024-07-31 @12"]);
    assert_eq!(found("not ('x' < exif.date|utc) or modified in ['2024', 'y']").len(), 2);
    assert_eq!(found("exif.date ?? modified > $since").len(), 1);
    for fine in [
        "modified >= '2024-07-01' and modified < '2025' and modified > 2023",
        "modified|format('%Y') == 'x'",
        "exif.date ?? 'none' == 'none'",
        "modified ~ 'x'",
        "modified[0..4] > 'x'",
        "modified > $unknown",
        "stem > 'x'",
    ] {
        assert_eq!(found(fine), [""; 0], "{fine}");
    }
}

#[test]
fn condition_errors() {
    let e = |s: &str| Condition::parse(s).unwrap_err().to_string();
    assert!(e("ext = 'jpg'").contains("=="));
    assert!(e("ext in 'jpg'").contains("list"));
    assert!(e("ext == ").contains("expected"));
    assert!(e("(ext == 'a'").contains(")"));
    assert!(e("ext ~ '('").contains("regular expression"));
    assert!(e("and x").contains("before"));
    assert!(e("a b").contains("unexpected"));
    assert!(e("").contains("empty"));
    let refs: Vec<String> = Condition::parse("exists(exif.date) or $p == n.x")
        .unwrap()
        .references()
        .iter()
        .map(|r| format!("{:?}", r.primary))
        .collect();
    assert_eq!(refs.len(), 3, "{refs:?}");
}

proptest::proptest! {
    #[test]
    fn condition_parser_never_panics(s in "[a-z0-9 ()\\[\\]'\"=!<>~|.,$?-]{0,40}") {
        let _ = Condition::parse(&s);
    }
}
