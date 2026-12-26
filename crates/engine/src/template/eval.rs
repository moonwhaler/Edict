use jiff::tz::TimeZone;

use super::{Expr, Format, Part, Pipeline, Primary, Template, filters};
use crate::fault::Fault;
use crate::lookup::LookupTable;
use crate::text;
use crate::value::Value;

/// A counter's value for the current item.
#[derive(Debug, Clone)]
pub struct CounterValue {
    pub value: Value,
    /// Width declared on the counter, used when the template gives no format.
    pub width: Option<usize>,
    /// Width of the largest value in the batch, for `:auto`.
    pub auto_width: usize,
}

/// Where a template gets its values from.
pub trait Lookup {
    /// A token's value, or `Value::Missing`.
    fn token(&self, name: &str) -> Value;
    fn param(&self, name: &str) -> Option<Value>;
    fn counter(&self, name: Option<&str>) -> Option<CounterValue>;
    fn tz(&self) -> &TimeZone;
    /// A recipe lookup table, for the `lookup(name)` filter.
    fn table(&self, _name: &str) -> Option<&LookupTable> {
        None
    }
}

pub fn render(t: &Template, lookup: &dyn Lookup) -> Result<String, Fault> {
    render_with(t, lookup, true)
}

pub fn render_with(t: &Template, lookup: &dyn Lookup, guard_slashes: bool) -> Result<String, Fault> {
    let mut out = String::new();
    for part in &t.parts {
        match part {
            Part::Lit(s) => out.push_str(s),
            Part::Expr(e) => {
                let s = eval_expr(e, lookup)?;
                if guard_slashes {
                    out.extend(s.chars().map(|c| if c == '/' || c == '\\' { '_' } else { c }));
                } else {
                    out.push_str(&s);
                }
            }
        }
    }
    Ok(out)
}

fn primary_name(p: &Primary) -> String {
    match p {
        Primary::Token(n) => n.clone(),
        Primary::Param(n) => format!("${n}"),
        Primary::Counter(None) => "n".into(),
        Primary::Counter(Some(n)) => format!("n.{n}"),
        Primary::Str(s) => format!("'{s}'"),
        Primary::Int(i) => i.to_string(),
        Primary::Float(f) => f.to_string(),
    }
}

fn eval_expr(e: &Expr, lookup: &dyn Lookup) -> Result<String, Fault> {
    let mut first_missing = None;
    for p in &e.alts {
        let (v, counter) = eval_pipeline(p, lookup)?;
        if v.is_missing() {
            first_missing.get_or_insert_with(|| primary_name(&p.primary));
            continue;
        }
        let formatted = format(&v, e.format.as_ref(), counter.as_ref());
        // The format is meant for the value; a text written as its fallback
        // ("undated") is used as it is when it can't have the format.
        if formatted.is_err() && first_missing.is_some() && matches!(p.primary, Primary::Str(_)) {
            return Ok(v.to_string());
        }
        return formatted;
    }
    Err(Fault::Missing(first_missing.unwrap_or_default()))
}

/// The typed value of an expression (first alternative that is not missing).
pub(crate) fn eval_value(e: &Expr, lookup: &dyn Lookup) -> Result<Value, Fault> {
    let mut first_missing = None;
    for p in &e.alts {
        let (v, _) = eval_pipeline(p, lookup)?;
        if v.is_missing() {
            first_missing.get_or_insert_with(|| primary_name(&p.primary));
            continue;
        }
        return Ok(v);
    }
    Err(Fault::Missing(first_missing.unwrap_or_default()))
}

fn eval_pipeline(p: &Pipeline, lookup: &dyn Lookup) -> Result<(Value, Option<CounterValue>), Fault> {
    let (mut v, mut counter) = match &p.primary {
        Primary::Token(n) => (lookup.token(n), None),
        Primary::Param(n) => (lookup.param(n).ok_or_else(|| Fault::UnknownParam(n.clone()))?, None),
        Primary::Counter(n) => {
            let c = lookup.counter(n.as_deref()).ok_or_else(|| Fault::UnknownCounter(n.clone().unwrap_or_default()))?;
            (c.value.clone(), Some(c))
        }
        Primary::Str(s) => (Value::Str(s.clone()), None),
        Primary::Int(i) => (Value::Int(*i), None),
        Primary::Float(f) => (Value::Float(*f), None),
    };
    if v.is_missing() {
        return Ok((v, None));
    }
    if let Some(s) = p.slice {
        v = Value::Str(text::slice(&v.to_string(), s.start, s.end));
        counter = None;
    }
    for f in &p.filters {
        v = filters::apply(&f.name, v, &f.args, lookup)
            .map_err(|fault| Fault::Filter { filter: f.name.clone(), fault: Box::new(fault) })?;
        counter = None;
        if v.is_missing() {
            // `lookup` without a matching entry: the next `??` alternative applies.
            return Ok((v, None));
        }
    }
    Ok((v, counter))
}

fn pad(v: &Value, width: usize) -> Result<String, Fault> {
    match v.as_int() {
        Some(i) => Ok(format!("{i:0width$}")),
        None => Err(Fault::CannotPad(v.to_string())),
    }
}

fn format(v: &Value, fmt: Option<&Format>, counter: Option<&CounterValue>) -> Result<String, Fault> {
    match fmt {
        None => match counter.and_then(|c| c.width) {
            Some(w) => pad(v, w),
            None => Ok(v.to_string()),
        },
        Some(Format::Width(w)) => pad(v, *w),
        Some(Format::Auto) => match counter {
            Some(c) => pad(v, c.auto_width),
            None => Err(Fault::AutoWithoutCounter),
        },
        Some(Format::Date(f)) => match v {
            Value::DateTime(z) => {
                jiff::fmt::strtime::format(f.as_bytes(), z).map_err(|e| Fault::DateFormat(e.to_string()))
            }
            other => Err(Fault::NotADate(other.to_string())),
        },
    }
}
