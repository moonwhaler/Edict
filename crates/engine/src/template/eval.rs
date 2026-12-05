use jiff::tz::TimeZone;

use super::{Expr, Format, Part, Pipeline, Primary, Template, filters};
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

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EvalError {
    #[error("missing value: {name}")]
    Missing { name: String },
    #[error("unknown parameter ${name}")]
    UnknownParam { name: String },
    #[error("unknown counter {name}")]
    UnknownCounter { name: String },
    #[error("{name}: {message}")]
    Filter { name: String, message: String },
    #[error("{message}")]
    Format { message: String },
}

pub fn render(t: &Template, lookup: &dyn Lookup) -> Result<String, EvalError> {
    render_with(t, lookup, true)
}

pub fn render_with(t: &Template, lookup: &dyn Lookup, guard_slashes: bool) -> Result<String, EvalError> {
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

fn eval_expr(e: &Expr, lookup: &dyn Lookup) -> Result<String, EvalError> {
    let mut first_missing = None;
    for p in &e.alts {
        let (v, counter) = eval_pipeline(p, lookup)?;
        if v.is_missing() {
            first_missing.get_or_insert_with(|| primary_name(&p.primary));
            continue;
        }
        return format(v, e.format.as_ref(), counter.as_ref());
    }
    Err(EvalError::Missing { name: first_missing.unwrap_or_default() })
}

/// The typed value of an expression (first alternative that is not missing).
pub(crate) fn eval_value(e: &Expr, lookup: &dyn Lookup) -> Result<Value, EvalError> {
    let mut first_missing = None;
    for p in &e.alts {
        let (v, _) = eval_pipeline(p, lookup)?;
        if v.is_missing() {
            first_missing.get_or_insert_with(|| primary_name(&p.primary));
            continue;
        }
        return Ok(v);
    }
    Err(EvalError::Missing { name: first_missing.unwrap_or_default() })
}

fn eval_pipeline(p: &Pipeline, lookup: &dyn Lookup) -> Result<(Value, Option<CounterValue>), EvalError> {
    let (mut v, mut counter) = match &p.primary {
        Primary::Token(n) => (lookup.token(n), None),
        Primary::Param(n) => (lookup.param(n).ok_or_else(|| EvalError::UnknownParam { name: n.clone() })?, None),
        Primary::Counter(n) => {
            let c = lookup
                .counter(n.as_deref())
                .ok_or_else(|| EvalError::UnknownCounter { name: primary_name(&p.primary) })?;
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
            .map_err(|message| EvalError::Filter { name: f.name.clone(), message })?;
        counter = None;
        if v.is_missing() {
            // `lookup` without a matching entry: the next `??` alternative applies.
            return Ok((v, None));
        }
    }
    Ok((v, counter))
}

fn pad(v: &Value, width: usize) -> Result<String, EvalError> {
    match v.as_int() {
        Some(i) => Ok(format!("{i:0width$}")),
        None => Err(EvalError::Format { message: format!("cannot pad \"{v}\": not a number") }),
    }
}

fn format(v: Value, fmt: Option<&Format>, counter: Option<&CounterValue>) -> Result<String, EvalError> {
    match fmt {
        None => match counter.and_then(|c| c.width) {
            Some(w) => pad(&v, w),
            None => Ok(v.to_string()),
        },
        Some(Format::Width(w)) => pad(&v, *w),
        Some(Format::Auto) => match counter {
            Some(c) => pad(&v, c.auto_width),
            None => Err(EvalError::Format { message: ":auto only applies to counters".into() }),
        },
        Some(Format::Date(f)) => match &v {
            Value::DateTime(z) => jiff::fmt::strtime::format(f.as_bytes(), z)
                .map_err(|e| EvalError::Format { message: format!("invalid date format: {e}") }),
            other => Err(EvalError::Format { message: format!("\"{other}\" is not a date") }),
        },
    }
}
