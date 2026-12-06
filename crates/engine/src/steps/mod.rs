//! Rename steps. Each step transforms [`NameParts`] in place.

mod case;
mod clean;
mod clear;
mod date;
mod extension;
mod extract;
mod folders;
mod guided;
mod info;
mod insert;
mod number;
mod pad;
mod remove;
mod replace;
mod sanitize;
mod set;
mod shorten;
mod swap;
mod template;

use std::collections::HashMap;
use std::sync::Arc;

use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};

pub use case::{Case, CaseMode};
pub use clean::Clean;
pub use clear::Clear;
pub use date::AddDate;
pub use extension::{ExtCase, Extension};
pub use extract::{Extract, What};
pub use folders::{FolderBy, Folders};
pub use guided::{DateSource, Place, check_date_format, date_expr};
pub use info::{INFO_FIELDS, IfMissing, Info};
pub use insert::{Insert, Position};
pub use number::Number;
pub use pad::{PadNumbers, Which};
pub use remove::{CharClass, Remove};
pub use replace::Replace;
pub use sanitize::Sanitize;
pub use set::SetName;
pub use shorten::Shorten;
pub use swap::{At, Swap};
pub use template::TemplateStep;

use crate::fs::{Fs, RealFs};
use crate::lookup::{LookupTable, Tables};
use crate::metadata::MetaSource;
use crate::model::{Item, NameParts, split_name};
use crate::names::NameRules;
use crate::template::{Condition, CounterValue, EvalError, Lookup, Primary, Reference, Template};
use crate::tokens::{self, ItemTokens};
use crate::value::Value;

/// Values shared by the whole batch.
pub struct Batch {
    pub tz: TimeZone,
    pub params: HashMap<String, Value>,
    pub rules: NameRules,
    /// Where token metadata (size, dates) is read from; a cache in the app.
    pub fs: Arc<dyn Fs>,
    /// Audio, image, video and hash metadata. `None`: those tokens are missing.
    pub meta: Option<Arc<dyn MetaSource>>,
    /// Rename in place, move or copy to a destination.
    pub output: crate::recipe::OutputTarget,
}

impl Default for Batch {
    fn default() -> Self {
        Self {
            tz: TimeZone::system(),
            params: HashMap::new(),
            rules: NameRules::CurrentOs,
            fs: Arc::new(RealFs),
            meta: None,
            output: Default::default(),
        }
    }
}

impl Batch {
    pub fn tokens<'a>(&'a self, item: &'a Item) -> ItemTokens<'a> {
        ItemTokens::new(item, &*self.fs).with_meta(self.meta.as_deref())
    }
}

/// Counter values for every item of the batch.
#[derive(Debug, Default)]
pub struct CounterTable {
    pub(crate) counters: Vec<CounterColumn>,
    /// Columns of number steps, by the step's index in the recipe.
    pub(crate) step_counters: HashMap<usize, CounterColumn>,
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

    /// The number a number step gives the item at `index`.
    pub(crate) fn step(&self, step: usize, index: usize) -> Option<CounterValue> {
        let c = self.step_counters.get(&step)?;
        let value = c.values.get(index)?.clone();
        if value == Value::Missing {
            return None;
        }
        Some(CounterValue { value, width: c.width, auto_width: c.auto_width })
    }
}

/// Context available to a step while evaluating one item.
#[derive(Clone, Copy)]
pub struct EvalCtx<'a> {
    pub tokens: &'a ItemTokens<'a>,
    /// Position of the item in the ordered batch.
    pub index: usize,
    pub batch: &'a Batch,
    pub counters: &'a CounterTable,
    pub tables: &'a Tables,
    /// Index in the recipe of the step being applied.
    pub step: usize,
}

impl EvalCtx<'_> {
    pub fn item(&self) -> &Item {
        self.tokens.item()
    }

    /// Renders a template against the current name.
    pub fn render(&self, t: &Template, parts: &NameParts) -> Result<String, StepError> {
        t.render(&StepLookup { ctx: self, parts }).map_err(StepError::from)
    }

    /// Evaluates a condition against the current name.
    pub fn test(&self, c: &Condition, parts: &NameParts) -> Result<bool, StepError> {
        c.eval(&StepLookup { ctx: self, parts }).map_err(StepError::from)
    }
}

struct StepLookup<'a> {
    ctx: &'a EvalCtx<'a>,
    parts: &'a NameParts,
}

impl Lookup for StepLookup<'_> {
    fn token(&self, name: &str) -> Value {
        // Pieces an earlier "extract" step found in the name.
        if let Some(part) = name.strip_prefix("part.") {
            return self.parts.vars.iter().rev().find(|(k, _)| k == part).map_or(Value::Missing, |(_, v)| v.clone());
        }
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
    fn table(&self, name: &str) -> Option<&LookupTable> {
        self.ctx.tables.get(name)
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
    /// Names of the recipe's lookup tables.
    pub tables: &'a [String],
}

pub trait Step {
    fn apply(&self, ctx: &EvalCtx<'_>, parts: &mut NameParts) -> Result<(), StepError>;

    /// Problems detectable before running (invalid regex, unknown token, ...).
    fn check(&self, _ctx: &CheckCtx<'_>) -> Vec<FieldIssue> {
        Vec::new()
    }

    /// Templates a guided step builds from its settings, for metadata
    /// prefetch (the raw settings are not templates).
    fn templates(&self) -> Vec<String> {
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
    let mut out = check_refs(field, &t.references(), ctx, true);
    for e in t.check_filters() {
        out.push(issue(format!("{} (at position {})", e.message, e.span.start + 1)));
    }
    let calls: Vec<&crate::template::FilterCall> = t.filter_calls().collect();
    out.extend(check_tables(field, &calls, ctx));
    out
}

/// Where a condition is used: counters only exist for step conditions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CondPlace {
    Step,
    Filter,
}

/// Checks a condition setting (`when`).
pub fn check_condition(field: &str, source: &str, ctx: &CheckCtx<'_>, place: CondPlace) -> Vec<FieldIssue> {
    let issue = |message: String| FieldIssue { field: field.to_owned(), message };
    let c = match Condition::parse(source) {
        Ok(c) => c,
        Err(e) => return vec![issue(format!("{} (at position {})", e.message, e.span.start + 1))],
    };
    let mut out = check_refs(field, &c.references(), ctx, place == CondPlace::Step);
    for e in c.check_filters() {
        out.push(issue(format!("{} (at position {})", e.message, e.span.start + 1)));
    }
    out.extend(check_tables(field, &c.filter_calls(), ctx));
    out
}

fn check_tables(field: &str, calls: &[&crate::template::FilterCall], ctx: &CheckCtx<'_>) -> Vec<FieldIssue> {
    let mut out = Vec::new();
    for f in calls.iter().filter(|f| f.name == "lookup") {
        if let Some(crate::template::Arg::Str(name)) = f.args.first()
            && !ctx.tables.iter().any(|t| t == name)
        {
            out.push(FieldIssue {
                field: field.to_owned(),
                message: format!("unknown lookup table \"{name}\" (at position {})", f.span.start + 1),
            });
        }
    }
    out
}

fn check_refs(field: &str, refs: &[Reference], ctx: &CheckCtx<'_>, counters: bool) -> Vec<FieldIssue> {
    let issue = |message: String| FieldIssue { field: field.to_owned(), message };
    let mut out = Vec::new();
    for r in refs {
        if !counters && matches!(r.primary, Primary::Counter(_)) {
            out.push(issue(format!(
                "counters can't be used here: numbers are given after filtering (at position {})",
                r.span.start + 1
            )));
            continue;
        }
        let at = r.span.start + 1;
        match &r.primary {
            // {part.NAME} comes from an "extract" step; its names are free.
            Primary::Token(name) if name.starts_with("part.") && name.len() > 5 => {}
            Primary::Token(name) if tokens::find(name).is_none() => {
                let hint = suggest(name, tokens::TOKENS.iter().map(|t| t.name))
                    .map(|s| format!("; did you mean \"{s}\"?"))
                    .unwrap_or_default();
                out.push(issue(format!("unknown token \"{name}\" (at position {at}){hint}")));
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
    out
}

/// The closest known name within two edits, for "did you mean" hints.
pub fn suggest<'a>(name: &str, known: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    // Edit distance where swapping two neighbouring letters counts as one.
    fn distance(a: &str, b: &str) -> usize {
        let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
        let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
        for (i, row) in d.iter_mut().enumerate() {
            row[0] = i;
        }
        for (j, cell) in d[0].iter_mut().enumerate() {
            *cell = j;
        }
        for i in 1..=a.len() {
            for j in 1..=b.len() {
                let cost = usize::from(a[i - 1] != b[j - 1]);
                d[i][j] = (d[i - 1][j - 1] + cost).min(d[i - 1][j] + 1).min(d[i][j - 1] + 1);
                if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                    d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
                }
            }
        }
        d[a.len()][b.len()]
    }
    let lower = name.to_lowercase();
    known.map(|k| (distance(&lower, k), k)).filter(|(d, _)| *d <= 2).min_by_key(|(d, _)| *d).map(|(_, k)| k)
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
    Clean(Clean),
    Clear(Clear),
    Number(Number),
    Date(AddDate),
    Info(Info),
    Folders(Folders),
    PadNumbers(PadNumbers),
    Extract(Extract),
    Swap(Swap),
    Shorten(Shorten),
    Set(SetName),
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
            StepConfig::Clean($s) => $e,
            StepConfig::Clear($s) => $e,
            StepConfig::Number($s) => $e,
            StepConfig::Date($s) => $e,
            StepConfig::Info($s) => $e,
            StepConfig::Folders($s) => $e,
            StepConfig::PadNumbers($s) => $e,
            StepConfig::Extract($s) => $e,
            StepConfig::Swap($s) => $e,
            StepConfig::Shorten($s) => $e,
            StepConfig::Set($s) => $e,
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

    /// The named block this step belongs to, if any.
    pub fn group(&self) -> Option<&str> {
        each_step!(self, s => s.group.as_deref(), unknown => None)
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
        let tables = Tables::new();
        let ctx = EvalCtx { tokens: &tokens, index: 0, batch: &batch, counters: &counters, tables: &tables, step: 0 };
        let mut parts = NameParts::from_item(&item).map_err(|p| StepError::Other(p.to_string()))?;
        step.apply(&ctx, &mut parts)?;
        let mut comps = parts.dir.clone();
        comps.push(parts.file_name());
        Ok(comps.join("/"))
    }

    pub fn ctx() -> CheckCtx<'static> {
        CheckCtx { params: &[], counters: &[], tables: &[] }
    }
}
