//! Conditions: `when` on steps and in `[filter]`.
//!
//! ```text
//! cond    := or ;  or := and ("or" and)* ;  and := not ("and" not)*
//! not     := "not" not | cmp
//! cmp     := operand ( ("=="|"!="|"<"|"<="|">"|">="|"~"|"in") operand )?
//! operand := "(" cond ")" | "exists(" token ")" | "[" expr, ... "]" | expr
//! ```
//!
//! Operands are template expressions without braces: `ext`, `audio.year`,
//! `$param`, `'text'`, `3`, `stem|lower`, `audio.albumartist ?? audio.artist`.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::ops::Range;

use super::eval::{EvalError, Lookup, eval_value};
use super::{Expr, FilterCall, Primary, Reference, TemplateError, filters, parser};
use crate::value::{Value, ValueKind};
use crate::{natural, tokens};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmpOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    /// Regular expression search.
    Match,
    In,
}

#[derive(Debug, Clone)]
pub enum CondExpr {
    Or(Vec<CondExpr>),
    And(Vec<CondExpr>),
    Not(Box<CondExpr>),
    Cmp {
        lhs: Operand,
        op: CmpOp,
        rhs: Operand,
        regex: Option<regex::Regex>,
    },
    /// A bare value: true when non-empty / non-zero.
    Truthy(Operand),
}

#[derive(Debug, Clone)]
pub enum Operand {
    Expr(Expr),
    List(Vec<Expr>),
    Exists(String, Range<usize>),
    Group(Box<CondExpr>),
}

/// A parsed condition.
#[derive(Debug, Clone)]
pub struct Condition {
    pub source: String,
    pub root: CondExpr,
}

impl Condition {
    pub fn parse(source: &str) -> Result<Condition, TemplateError> {
        Ok(Condition { source: source.to_owned(), root: parser::parse_condition(source)? })
    }

    /// Whether the condition holds. A missing value without `??` or
    /// `exists()` is an error, like in templates.
    pub fn eval(&self, lookup: &dyn Lookup) -> Result<bool, EvalError> {
        eval_cond(&self.root, lookup)
    }

    /// Tokens (including those inside `exists()`), parameters and counters.
    pub fn references(&self) -> Vec<Reference> {
        let mut out = Vec::new();
        walk(&self.root, &mut |o| match o {
            Operand::Expr(e) => expr_refs(e, &mut out),
            Operand::List(es) => es.iter().for_each(|e| expr_refs(e, &mut out)),
            Operand::Exists(name, span) => {
                out.push(Reference { primary: Primary::Token(name.clone()), span: span.clone() })
            }
            Operand::Group(_) => {}
        });
        out
    }

    pub fn filter_calls(&self) -> Vec<&FilterCall> {
        let mut out = Vec::new();
        walk(&self.root, &mut |o| match o {
            Operand::Expr(e) => out.extend(e.filter_calls()),
            Operand::List(es) => out.extend(es.iter().flat_map(|e| e.filter_calls())),
            _ => {}
        });
        out
    }

    pub fn check_filters(&self) -> Vec<TemplateError> {
        self.filter_calls()
            .into_iter()
            .filter_map(|f| filters::check(&f.name, &f.args).err().map(|m| TemplateError::new(m, f.span.clone())))
            .collect()
    }

    /// Text compared with a date token that can't be read as a date. Looks at
    /// quoted text and at the parameters in `params`.
    pub fn unreadable_dates(&self, params: &HashMap<String, Value>) -> Vec<TemplateError> {
        let mut out = Vec::new();
        nodes(&self.root, &mut |c| {
            let CondExpr::Cmp { lhs, op, rhs, .. } = c else { return };
            if *op == CmpOp::Match {
                return;
            }
            for (date, texts) in [(lhs, rhs), (rhs, lhs)] {
                let texts = match (date, texts) {
                    (Operand::Expr(d), Operand::Expr(t)) if is_date(d) => std::slice::from_ref(t),
                    (Operand::Expr(d), Operand::List(ts)) if is_date(d) => ts,
                    _ => continue,
                };
                for (text, span) in texts.iter().filter_map(|t| written_text(t, params)) {
                    if date_text(text).is_none() {
                        out.push(TemplateError::new(unreadable_date(text).to_string(), span));
                    }
                }
            }
        });
        out
    }
}

/// Whether an expression gives a date whenever it gives a value.
fn is_date(e: &Expr) -> bool {
    e.alts.iter().all(|p| {
        let Primary::Token(name) = &p.primary else { return false };
        tokens::find(name).is_some_and(|t| t.kind == ValueKind::DateTime)
            && p.slice.is_none()
            && p.filters.iter().all(|f| f.name == "utc")
    })
}

/// The text of an expression that is only quoted text or a parameter.
fn written_text<'a>(e: &'a Expr, params: &'a HashMap<String, Value>) -> Option<(&'a str, Range<usize>)> {
    let [p] = e.alts.as_slice() else { return None };
    if p.slice.is_some() || !p.filters.is_empty() {
        return None;
    }
    let text = match &p.primary {
        Primary::Str(s) => s,
        Primary::Param(name) => match params.get(name)? {
            Value::Str(s) => s,
            _ => return None,
        },
        _ => return None,
    };
    Some((text, p.span.clone()))
}

fn unreadable_date(text: &str) -> EvalError {
    EvalError::Format { message: format!("unreadable date \"{text}\", write it like 2024-07-31") }
}

fn expr_refs(e: &Expr, out: &mut Vec<Reference>) {
    for p in &e.alts {
        if matches!(p.primary, Primary::Token(_) | Primary::Param(_) | Primary::Counter(_)) {
            out.push(Reference { primary: p.primary.clone(), span: p.span.clone() });
        }
    }
}

/// Visits every operand.
fn walk<'a>(c: &'a CondExpr, f: &mut impl FnMut(&'a Operand)) {
    nodes(c, &mut |c| match c {
        CondExpr::Cmp { lhs, rhs, .. } => [lhs, rhs].into_iter().for_each(&mut *f),
        CondExpr::Truthy(o) => f(o),
        CondExpr::Or(_) | CondExpr::And(_) | CondExpr::Not(_) => {}
    });
}

/// Visits `c` and every condition inside it, also those in parentheses.
fn nodes<'a>(c: &'a CondExpr, f: &mut dyn FnMut(&'a CondExpr)) {
    f(c);
    let operands = match c {
        CondExpr::Or(v) | CondExpr::And(v) => return v.iter().for_each(|c| nodes(c, f)),
        CondExpr::Not(c) => return nodes(c, f),
        CondExpr::Cmp { lhs, rhs, .. } => vec![lhs, rhs],
        CondExpr::Truthy(o) => vec![o],
    };
    for o in operands {
        if let Operand::Group(g) = o {
            nodes(g, f);
        }
    }
}

fn eval_cond(c: &CondExpr, l: &dyn Lookup) -> Result<bool, EvalError> {
    Ok(match c {
        CondExpr::Or(v) => {
            for c in v {
                if eval_cond(c, l)? {
                    return Ok(true);
                }
            }
            false
        }
        CondExpr::And(v) => {
            for c in v {
                if !eval_cond(c, l)? {
                    return Ok(false);
                }
            }
            true
        }
        CondExpr::Not(c) => !eval_cond(c, l)?,
        CondExpr::Truthy(o) => truthy(&operand(o, l)?),
        CondExpr::Cmp { lhs, op, rhs, regex } => {
            let a = operand(lhs, l)?;
            match (op, rhs) {
                (CmpOp::In, Operand::List(items)) => {
                    for e in items {
                        if equal(&a, &eval_value(e, l)?) {
                            return Ok(true);
                        }
                    }
                    false
                }
                (CmpOp::Match, _) => {
                    let text = a.to_string();
                    match regex {
                        Some(r) => r.is_match(&text),
                        None => {
                            let pattern = operand(rhs, l)?.to_string();
                            let r = regex::Regex::new(&pattern).map_err(|e| EvalError::Format {
                                message: format!("invalid regular expression: {e}"),
                            })?;
                            r.is_match(&text)
                        }
                    }
                }
                _ => {
                    let b = operand(rhs, l)?;
                    match op {
                        CmpOp::Eq => equal(&a, &b),
                        CmpOp::Ne => !equal(&a, &b),
                        CmpOp::Lt => compare(&a, &b)?.is_lt(),
                        CmpOp::Le => compare(&a, &b)?.is_le(),
                        CmpOp::Gt => compare(&a, &b)?.is_gt(),
                        CmpOp::Ge => compare(&a, &b)?.is_ge(),
                        CmpOp::Match | CmpOp::In => unreachable!("handled above"),
                    }
                }
            }
        }
    })
}

fn operand(o: &Operand, l: &dyn Lookup) -> Result<Value, EvalError> {
    match o {
        Operand::Expr(e) => eval_value(e, l),
        Operand::Exists(name, _) => Ok(Value::Int(i64::from(!l.token(name).is_missing()))),
        Operand::Group(c) => Ok(Value::Int(i64::from(eval_cond(c, l)?))),
        Operand::List(_) => Err(EvalError::Format { message: "a list can only follow in".into() }),
    }
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Str(s) => !s.is_empty(),
        Value::Int(i) => *i != 0,
        Value::Float(f) => *f != 0.0,
        Value::DateTime(_) => true,
        Value::Missing => false,
    }
}

fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Int(i) => Some(*i as f64),
        Value::Float(f) => Some(*f),
        Value::Str(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// A date written as text, as exact as it was written: `2024-07-14` is
/// the whole day, `2024-07-14 10:30` that minute, `…10:30:05` that second;
/// `2024` is the whole year and `2024-07` the whole month.
enum DateText {
    Year(i16),
    Month(i16, i8),
    Day(jiff::civil::Date),
    Minute(jiff::civil::DateTime),
    Second(jiff::civil::DateTime),
}

fn date_text(s: &str) -> Option<DateText> {
    let s = s.trim();
    let digits = |t: &str| t.bytes().all(|b| b.is_ascii_digit());
    if s.len() == 4 && digits(s) {
        return s.parse().ok().map(DateText::Year);
    }
    if let Some((y, m)) = s.split_once('-').filter(|(y, m)| y.len() == 4 && m.len() == 2 && digits(y) && digits(m)) {
        let month: i8 = m.parse().ok().filter(|m| (1..=12).contains(m))?;
        return Some(DateText::Month(y.parse().ok()?, month));
    }
    match s.matches(':').count() {
        0 => s.parse().ok().map(DateText::Day),
        1 => s.parse().ok().map(DateText::Minute),
        _ => s.parse().ok().map(DateText::Second),
    }
}

/// Where a file's date stands against a written one. A day compares by
/// day, so `== '2024-07-14'` is true all that day and `<=` includes it.
fn date_cmp(x: &jiff::ZonedDateTime, s: &str) -> Result<Ordering, EvalError> {
    let at = x.datetime();
    Ok(match date_text(s).ok_or_else(|| unreadable_date(s))? {
        DateText::Year(y) => at.year().cmp(&y),
        DateText::Month(y, m) => (at.year(), at.month()).cmp(&(y, m)),
        DateText::Day(d) => at.date().cmp(&d),
        DateText::Minute(m) => (at.date(), at.hour(), at.minute()).cmp(&(m.date(), m.hour(), m.minute())),
        DateText::Second(m) => {
            (at.date(), at.hour(), at.minute(), at.second()).cmp(&(m.date(), m.hour(), m.minute(), m.second()))
        }
    })
}

/// Order of two values. A date and text that is not a date have none.
fn compare(a: &Value, b: &Value) -> Result<Ordering, EvalError> {
    Ok(match (a, b) {
        (Value::DateTime(x), Value::DateTime(y)) => x.timestamp().cmp(&y.timestamp()),
        (Value::DateTime(x), Value::Str(s)) => date_cmp(x, s)?,
        (Value::Str(s), Value::DateTime(y)) => date_cmp(y, s)?.reverse(),
        // A bare number beside a date is a year: `modified >= 2024`.
        (Value::DateTime(x), Value::Int(y)) => i64::from(x.year()).cmp(y),
        (Value::Int(y), Value::DateTime(x)) => y.cmp(&i64::from(x.year())),
        _ => {
            let numeric = matches!(a, Value::Int(_) | Value::Float(_)) || matches!(b, Value::Int(_) | Value::Float(_));
            match (numeric, number(a), number(b)) {
                (true, Some(x), Some(y)) => x.total_cmp(&y),
                _ => natural::compare(&a.to_string().to_lowercase(), &b.to_string().to_lowercase()),
            }
        }
    })
}

/// Equality: numbers numerically, dates against dates or date text, text
/// without regard to case (`ext == 'jpg'` matches `JPG`). Text that is not a
/// date never equals a date.
fn equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::DateTime(_), _) | (_, Value::DateTime(_)) => compare(a, b) == Ok(Ordering::Equal),
        _ => {
            let numeric = matches!(a, Value::Int(_) | Value::Float(_)) || matches!(b, Value::Int(_) | Value::Float(_));
            match (numeric, number(a), number(b)) {
                (true, Some(x), Some(y)) => x == y,
                _ => a.to_string().to_lowercase() == b.to_string().to_lowercase(),
            }
        }
    }
}
