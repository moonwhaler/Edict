//! Rename steps. Each step transforms [`NameParts`] in place.

mod case;
mod extension;
mod insert;
mod remove;
mod replace;
mod sanitize;
mod template;

use std::collections::HashMap;
use std::sync::Arc;

use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};

pub use case::{Case, CaseMode};
pub use extension::{ExtCase, Extension};
pub use insert::{Insert, Position};
pub use remove::{CharClass, Remove};
pub use replace::Replace;
pub use sanitize::Sanitize;
pub use template::TemplateStep;

use crate::fs::{Fs, RealFs};
use crate::model::{Item, NameParts, split_name};
use crate::names::NameRules;
use crate::template::{CounterValue, EvalError, Lookup, Primary, Template};
use crate::tokens::{self, ItemTokens};
use crate::value::Value;

/// Values shared by the whole batch.
pub struct Batch {
    pub tz: TimeZone,
    pub params: HashMap<String, Value>,
    pub rules: NameRules,
    /// Where token metadata (size, dates) is read from; a cache in the app.
    pub fs: Arc<dyn Fs>,
}

impl Default for Batch {
    fn default() -> Self {
        Self { tz: TimeZone::system(), params: HashMap::new(), rules: NameRules::CurrentOs, fs: Arc::new(RealFs) }
    }
}

/// Counter values for every item of the batch.
#[derive(Debug, Default)]
pub struct CounterTable {
    pub(crate) counters: Vec<CounterColumn>,
}

#[derive(Debug)]
pub(crate) struct CounterColumn {
    pub name: Option<String>,
    pub values: Vec<Value>,
    pub width: Option<usize>,
    pub auto_width: usize,
}

impl CounterTable {
    fn get(&self, name: Option<&str>, index: usize) -> Option<CounterValue> {
        let c = self.counters.iter().find(|c| c.name.as_deref() == name)?;
        Some(CounterValue { value: c.values.get(index)?.clone(), width: c.width, auto_width: c.auto_width })
    }
}

/// Context available to a step while evaluating one item.
pub struct EvalCtx<'a> {
    pub tokens: &'a ItemTokens<'a>,
    /// Position of the item in the ordered batch.
    pub index: usize,
    pub batch: &'a Batch,
    pub counters: &'a CounterTable,
}

impl EvalCtx<'_> {
    pub fn item(&self) -> &Item {
        self.tokens.item()
    }

    /// Renders a template against the current name.
    pub fn render(&self, t: &Template, parts: &NameParts) -> Result<String, StepError> {
        t.render(&StepLookup { ctx: self, parts }).map_err(StepError::from)
    }
}

struct StepLookup<'a> {
    ctx: &'a EvalCtx<'a>,
    parts: &'a NameParts,
}

impl Lookup for StepLookup<'_> {
    fn token(&self, name: &str) -> Value {
        self.ctx.tokens.resolve(name, Some(self.parts), &self.ctx.batch.tz)
    }
    fn param(&self, name: &str) -> Option<Value> {
        self.ctx.batch.params.get(name).cloned()
    }
    fn counter(&self, name: Option<&str>) -> Option<CounterValue> {
        self.ctx.counters.get(name, self.ctx.index)
    }
    fn tz(&self) -> &TimeZone {
        &self.ctx.batch.tz
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StepError {
    #[error("missing value: {0}")]
    Missing(String),
    #[error("{0}")]
    Other(String),
}

impl From<EvalError> for StepError {
    fn from(e: EvalError) -> Self {
        match e {
            EvalError::Missing { name } => StepError::Missing(name),
            other => StepError::Other(other.to_string()),
        }
    }
}

/// A problem with one setting of a step, found when the recipe loads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldIssue {
    pub field: String,
    pub message: String,
}

/// What a recipe declares, for checking references in templates.
pub struct CheckCtx<'a> {
    pub params: &'a [String],
    pub counters: &'a [Option<String>],
}

pub trait Step {
    fn apply(&self, ctx: &EvalCtx<'_>, parts: &mut NameParts) -> Result<(), StepError>;

    /// Problems detectable before running (invalid regex, unknown token, ...).
    fn check(&self, _ctx: &CheckCtx<'_>) -> Vec<FieldIssue> {
        Vec::new()
    }
}

/// Checks a template setting: syntax, tokens, parameters, counters, filters.
pub fn check_template(field: &str, source: &str, ctx: &CheckCtx<'_>) -> Vec<FieldIssue> {
    let issue = |message: String| FieldIssue { field: field.to_owned(), message };
    let t = match Template::parse(source) {
        Ok(t) => t,
        Err(e) => return vec![issue(format!("{} (at position {})", e.message, e.span.start + 1))],
    };
    let mut out = Vec::new();
    for r in t.references() {
        let at = r.span.start + 1;
        match &r.primary {
            Primary::Token(name) if tokens::find(name).is_none() => {
                out.push(issue(format!("unknown token \"{name}\" (at position {at})")));
            }
            Primary::Param(name) if !ctx.params.iter().any(|p| p == name) => {
                out.push(issue(format!("unknown parameter \"${name}\" (at position {at})")));
            }
            Primary::Counter(Some(name)) if !ctx.counters.iter().any(|c| c.as_deref() == Some(name.as_str())) => {
                out.push(issue(format!("unknown counter \"n.{name}\" (at position {at})")));
            }
            _ => {}
        }
    }
    for e in t.check_filters() {
        out.push(issue(format!("{} (at position {})", e.message, e.span.start + 1)));
    }
    out
}

/// Which part of the name a step edits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    #[default]
    Stem,
    Ext,
    /// Stem and extension together; the result is split again.
    Name,
    /// Folders below the root plus the stem, joined with `/`. The extension is kept.
    Path,
}

/// A step as stored in a recipe (`[[step]]` tables, tagged by `type`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StepConfig {
    Template(TemplateStep),
    Replace(Replace),
    Case(Case),
    Insert(Insert),
    Remove(Remove),
    Extension(Extension),
    Sanitize(Sanitize),
    /// A step type this version does not know. The recipe still loads and
    /// saves intact, but cannot run.
    #[serde(other)]
    Unknown,
}

macro_rules! each_step {
    ($self:ident, $s:ident => $e:expr, unknown => $u:expr) => {
        match $self {
            StepConfig::Template($s) => $e,
            StepConfig::Replace($s) => $e,
            StepConfig::Case($s) => $e,
            StepConfig::Insert($s) => $e,
            StepConfig::Remove($s) => $e,
            StepConfig::Extension($s) => $e,
            StepConfig::Sanitize($s) => $e,
            StepConfig::Unknown => $u,
        }
    };
}

impl StepConfig {
    pub fn enabled(&self) -> bool {
        each_step!(self, s => s.enabled, unknown => true)
    }

    pub fn when(&self) -> Option<&str> {
        each_step!(self, s => s.when.as_deref(), unknown => None)
    }

    pub fn as_step(&self) -> Option<&dyn Step> {
        each_step!(self, s => Some(s as &dyn Step), unknown => None)
    }
}

pub(crate) fn yes() -> bool {
    true
}

fn join_path(parts: &NameParts) -> String {
    if parts.dir.is_empty() { parts.stem.clone() } else { format!("{}/{}", parts.dir.join("/"), parts.stem) }
}

/// Runs `f` on the text selected by `scope` and writes the result back.
pub(crate) fn edit_scope(
    parts: &mut NameParts,
    item: &Item,
    scope: Scope,
    f: impl FnOnce(&str) -> Result<String, StepError>,
) -> Result<(), StepError> {
    match scope {
        Scope::Stem => parts.stem = f(&parts.stem)?,
        Scope::Ext => {
            let out = f(parts.ext.as_deref().unwrap_or(""))?;
            parts.ext = (!out.is_empty()).then_some(out);
        }
        Scope::Name => {
            let out = f(&parts.file_name())?;
            let (stem, ext) = split_name(&out, item.kind);
            parts.stem = stem;
            parts.ext = ext;
        }
        Scope::Path => {
            let out = f(&join_path(parts))?;
            let mut comps: Vec<String> = out.split('/').map(str::to_owned).collect();
            parts.stem = comps.pop().unwrap_or_default();
            parts.dir = comps;
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use crate::model::{Item, ItemKind};

    /// Applies one step to a file at `path` (root `/r`) and returns the new
    /// path below the root.
    pub fn run(step: &dyn Step, path: &str) -> Result<String, StepError> {
        let item = Item::new(path.into(), "/r".into(), ItemKind::File);
        let batch = Batch { tz: TimeZone::UTC, rules: NameRules::Portable, ..Default::default() };
        let tokens = ItemTokens::new(&item, &*batch.fs);
        let counters = CounterTable::default();
        let ctx = EvalCtx { tokens: &tokens, index: 0, batch: &batch, counters: &counters };
        let mut parts = NameParts::from_item(&item).map_err(|p| StepError::Other(p.to_string()))?;
        step.apply(&ctx, &mut parts)?;
        let mut comps = parts.dir.clone();
        comps.push(parts.file_name());
        Ok(comps.join("/"))
    }

    pub fn ctx() -> CheckCtx<'static> {
        CheckCtx { params: &[], counters: &[] }
    }
}
