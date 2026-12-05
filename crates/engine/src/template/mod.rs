//! The template language: literal text with `{expressions}`.
//!
//! ```text
//! template := ( literal | "{{" | "}}" | "{" expr "}" )*
//! expr     := coalesce ( ":" format )?
//! coalesce := pipeline ( "??" pipeline )*
//! pipeline := primary slice? ( "|" filter )*
//! primary  := ident ( "." ident )*     token (n, n.<name> are counters)
//!           | "$" ident                recipe parameter
//!           | string | number
//! slice    := "[" int? ".." int? "]"   by user-perceived characters
//! filter   := ident ( "(" args ")" )?
//! ```

pub mod cond;
mod eval;
pub mod filters;
mod lexer;
mod parser;

use std::ops::Range;

pub use cond::Condition;
pub use eval::{CounterValue, EvalError, Lookup};

/// A parse or check error with the byte range in the template it refers to.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct TemplateError {
    pub message: String,
    pub span: Range<usize>,
}

impl TemplateError {
    pub(crate) fn new(message: impl Into<String>, span: Range<usize>) -> Self {
        Self { message: message.into(), span }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Template {
    pub source: String,
    pub parts: Vec<Part>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    Lit(String),
    Expr(Expr),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    /// Alternatives separated by `??`; the first that is not missing wins.
    pub alts: Vec<Pipeline>,
    pub format: Option<Format>,
    pub span: Range<usize>,
}

impl Expr {
    pub fn filter_calls(&self) -> impl Iterator<Item = &FilterCall> {
        self.alts.iter().flat_map(|p| p.filters.iter())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pipeline {
    pub primary: Primary,
    pub slice: Option<Slice>,
    pub filters: Vec<FilterCall>,
    pub span: Range<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Primary {
    Token(String),
    Param(String),
    /// `None` is the default counter `{n}`, `Some(name)` is `{n.name}`.
    Counter(Option<String>),
    Str(String),
    Int(i64),
    Float(f64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slice {
    pub start: Option<i64>,
    pub end: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FilterCall {
    pub name: String,
    pub args: Vec<Arg>,
    pub span: Range<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Arg {
    Str(String),
    Int(i64),
    Float(f64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Format {
    /// Minimum width, zero-padded: `{n:3}`, `{n:03}`, `{n:003}` are equivalent.
    Width(usize),
    /// Pad to the width of the largest value in the batch (counters).
    Auto,
    /// strftime-style date format.
    Date(String),
}

/// Something a template refers to, with its location.
#[derive(Debug, Clone, PartialEq)]
pub struct Reference {
    pub primary: Primary,
    pub span: Range<usize>,
}

impl Template {
    pub fn parse(source: &str) -> Result<Template, TemplateError> {
        parser::parse(source)
    }

    /// Every token, parameter and counter the template uses.
    pub fn references(&self) -> Vec<Reference> {
        let mut out = Vec::new();
        for part in &self.parts {
            if let Part::Expr(e) = part {
                for p in &e.alts {
                    if matches!(p.primary, Primary::Token(_) | Primary::Param(_) | Primary::Counter(_)) {
                        out.push(Reference { primary: p.primary.clone(), span: p.span.clone() });
                    }
                }
            }
        }
        out
    }

    /// Every filter call in the template.
    pub fn filter_calls(&self) -> impl Iterator<Item = &FilterCall> {
        self.parts
            .iter()
            .filter_map(|p| if let Part::Expr(e) = p { Some(e) } else { None })
            .flat_map(|e| e.filter_calls())
    }

    /// Unknown filters and wrong argument counts.
    pub fn check_filters(&self) -> Vec<TemplateError> {
        let mut out = Vec::new();
        for part in &self.parts {
            if let Part::Expr(e) = part {
                for p in &e.alts {
                    for f in &p.filters {
                        if let Err(msg) = filters::check(&f.name, &f.args) {
                            out.push(TemplateError::new(msg, f.span.clone()));
                        }
                    }
                }
            }
        }
        out
    }

    /// Evaluates to text. Text produced by expressions never contains `/` or
    /// `\\`: those are replaced with `_`, so only literal slashes in the
    /// template separate folders.
    pub fn render(&self, lookup: &dyn Lookup) -> Result<String, EvalError> {
        eval::render(self, lookup)
    }

    /// Like [`Template::render`], but slashes from values are kept: for
    /// paths built from parameters (`{$dest}/photos`), never for names.
    pub fn render_path(&self, lookup: &dyn Lookup) -> Result<String, EvalError> {
        eval::render_with(self, lookup, false)
    }

    pub fn is_literal(&self) -> bool {
        self.parts.iter().all(|p| matches!(p, Part::Lit(_)))
    }
}

#[cfg(test)]
mod tests;
