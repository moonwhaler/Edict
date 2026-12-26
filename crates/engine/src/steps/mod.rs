//! Rename steps. Each step transforms [`NameParts`] in place.

mod case;
mod clean;
mod clear;
mod date;
pub mod episode;
mod extension;
mod extract;
mod fields;
mod folders;
mod found_date;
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
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};

pub use case::{Case, CaseMode};
pub use clean::Clean;
pub use clear::Clear;
pub use date::AddDate;
pub use extension::{ExtCase, Extension};
pub use extract::{Extract, What};
pub use fields::{COMMON_FIELDS, Field, FieldKind, StepType};
pub use folders::{FolderBy, Folders};
pub use guided::{DATE_FORMATS, DateSource, Place, SEPARATORS, check_date_format, date_expr};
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

use crate::fault::{Fault, Message};
use crate::fs::{Fs, RealFs};
use crate::lookup::{LookupTable, Tables};
use crate::metadata::MetaSource;
use crate::model::{Item, NameParts, split_name};
use crate::names::NameRules;
use crate::template::{Condition, CounterValue, FilterCall, Lookup, Primary, Reference, Template};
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
    pub(crate) step_counters: HashMap<usize, StepNumbers>,
}

/// The numbers one number step gives, and which files get one.
#[derive(Debug)]
pub(crate) struct StepNumbers {
    pub column: CounterColumn,
    /// The outcome of the step's condition for every item.
    pub verdicts: Vec<Result<bool, Fault>>,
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
        let c = &self.step_counters.get(&step)?.column;
        let value = c.values.get(index)?.clone();
        if value == Value::Missing {
            return None;
        }
        Some(CounterValue { value, width: c.width, auto_width: c.auto_width })
    }

    /// Whether a number step numbers the item at `index`.
    pub(crate) fn numbers(&self, step: usize, index: usize) -> Result<bool, Fault> {
        self.step_counters.get(&step).and_then(|n| n.verdicts.get(index).cloned()).unwrap_or(Ok(false))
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
    pub fn render(&self, t: &Template, parts: &NameParts) -> Result<String, Fault> {
        t.render(&StepLookup { ctx: self, parts })
    }

    /// Evaluates a condition against the current name.
    pub fn test(&self, c: &Condition, parts: &NameParts) -> Result<bool, Fault> {
        c.eval(&StepLookup { ctx: self, parts })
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

/// A problem with one setting of a step, found when the recipe loads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldIssue {
    pub field: String,
    pub message: Message,
}

impl FieldIssue {
    pub(crate) fn new(field: &str, message: impl Into<Message>) -> Self {
        Self { field: field.to_owned(), message: message.into() }
    }
}

/// What a recipe declares, for checking references in templates.
pub struct CheckCtx<'a> {
    pub params: &'a [String],
    pub counters: &'a [Option<String>],
    /// Names of the recipe's lookup tables.
    pub tables: &'a [String],
    /// Names the "extract" steps before this one produce, for `{part.NAME}`.
    pub parts: &'a [String],
}

/// Names a setting's value for people: `label(key, value)`.
pub type Label<'a> = &'a dyn Fn(&str, &str) -> String;

/// The value of a choice as recipes write it.
fn choice_value<T: Serialize>(value: &T) -> String {
    toml::Value::try_from(value).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default()
}

pub trait Step {
    fn apply(&self, ctx: &EvalCtx<'_>, parts: &mut NameParts) -> Result<(), Fault>;

    /// Problems detectable before running (invalid regex, unknown token, ...).
    fn check(&self, _ctx: &CheckCtx<'_>) -> Vec<FieldIssue> {
        Vec::new()
    }

    /// What the step does in a few signs, for its card in an editor.
    fn summary(&self, label: Label<'_>) -> String;

    /// Every template the step renders, as written or as built from its
    /// settings.
    fn templates(&self) -> Vec<String> {
        Vec::new()
    }
}

/// Checks a template a step renders: syntax, tokens, parameters, counters, filters.
pub fn check_template(field: &str, source: &str, ctx: &CheckCtx<'_>) -> Vec<FieldIssue> {
    check_template_at(field, source, ctx, CondPlace::Step)
}

/// Checks when a counter starts again (`"batch"`, `"folder"` or a template).
pub(crate) fn check_reset(field: &str, reset: &str, ctx: &CheckCtx<'_>) -> Vec<FieldIssue> {
    match reset {
        "batch" | "folder" | "" => Vec::new(),
        template => {
            let mut out = check_template_at(field, template, ctx, CondPlace::Numbering);
            let varies = |r: &Reference| matches!(r.primary, Primary::Token(_));
            if out.is_empty() && !Template::parse(template).is_ok_and(|t| t.references().iter().any(varies)) {
                out.push(FieldIssue::new(field, Fault::ConstantReset(template.to_owned())));
            }
            out
        }
    }
}

fn check_template_at(field: &str, source: &str, ctx: &CheckCtx<'_>, place: CondPlace) -> Vec<FieldIssue> {
    let t = match Template::parse(source) {
        Ok(t) => t,
        Err(e) => return vec![FieldIssue::new(field, e)],
    };
    let mut out = check_refs(field, &t.references(), ctx, place);
    out.extend(t.check_filters().into_iter().map(|e| FieldIssue::new(field, e)));
    let calls: Vec<&FilterCall> = t.filter_calls().collect();
    out.extend(check_tables(field, &calls, ctx));
    out
}

/// Where a condition or template is evaluated. Only steps see counters and
/// `{part.NAME}`; the filter and the numbering come before them and see the
/// original name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CondPlace {
    Step,
    Filter,
    /// What decides which number a file gets.
    Numbering,
}

/// Checks a condition setting (`when`).
pub fn check_condition(field: &str, source: &str, ctx: &CheckCtx<'_>, place: CondPlace) -> Vec<FieldIssue> {
    let c = match Condition::parse(source) {
        Ok(c) => c,
        Err(e) => return vec![FieldIssue::new(field, e)],
    };
    let mut out = check_refs(field, &c.references(), ctx, place);
    let found = c.check_filters().into_iter().chain(c.unreadable_dates(&HashMap::new()));
    out.extend(found.map(|e| FieldIssue::new(field, e)));
    out.extend(check_tables(field, &c.filter_calls(), ctx));
    out
}

fn check_tables(field: &str, calls: &[&FilterCall], ctx: &CheckCtx<'_>) -> Vec<FieldIssue> {
    let mut out = Vec::new();
    for f in calls.iter().filter(|f| f.name == "lookup") {
        if let Some(crate::template::Arg::Str(name)) = f.args.first()
            && !ctx.tables.iter().any(|t| t == name)
        {
            let message = Message { fault: Fault::UnknownTable(name.clone()), at: Some(f.span.start + 1) };
            out.push(FieldIssue::new(field, message));
        }
    }
    out
}

fn check_refs(field: &str, refs: &[Reference], ctx: &CheckCtx<'_>, place: CondPlace) -> Vec<FieldIssue> {
    let mut out = Vec::new();
    for r in refs {
        let fault = match &r.primary {
            Primary::Counter(_) if place == CondPlace::Numbering => Fault::CounterInNumbering,
            Primary::Counter(_) if place == CondPlace::Filter => Fault::CounterInFilter,
            Primary::Token(name) if name.starts_with("part.") && place != CondPlace::Step => Fault::PartBeforeSteps,
            Primary::Token(name)
                if name.strip_prefix("part.").is_some_and(|part| ctx.parts.iter().any(|p| p == part)) =>
            {
                continue;
            }
            Primary::Token(name) if tokens::find(name).is_none() => {
                Fault::UnknownToken { name: name.clone(), meant: suggest_token(name, ctx.parts) }
            }
            Primary::Param(name) if !ctx.params.contains(name) => Fault::UnknownParam(name.clone()),
            Primary::Counter(Some(name)) if !ctx.counters.iter().any(|c| c.as_ref() == Some(name)) => {
                Fault::UnknownCounter(name.clone())
            }
            _ => continue,
        };
        out.push(FieldIssue::new(field, Message { fault, at: Some(r.span.start + 1) }));
    }
    out
}

/// The token meant by `name`: `title` is `audio.title`, `stme` is `stem`.
fn suggest_token(name: &str, parts: &[String]) -> Option<String> {
    if name.starts_with("part.") {
        let parts: Vec<String> = parts.iter().map(|p| format!("part.{p}")).collect();
        return suggest(name, parts.iter().map(String::as_str)).map(str::to_owned);
    }
    let last = |t: &&str| t.rsplit_once('.').is_some_and(|(_, last)| last.eq_ignore_ascii_case(name));
    let same_ending = || tokens::TOKENS.iter().map(|t| t.name).filter(last);
    // `media.*` reads the value from any kind of file.
    same_ending()
        .find(|t| t.starts_with("media."))
        .or_else(|| same_ending().next())
        .or_else(|| suggest(name, tokens::TOKENS.iter().map(|t| t.name)))
        .map(str::to_owned)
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

impl Scope {
    const CHOICES: &[&str] = &["stem", "name", "ext", "path"];

    /// A name around the text a step with this scope edits: what comes before
    /// it, the text, and what comes after it.
    pub fn split(self, parts: &NameParts) -> [String; 3] {
        let ext = parts.ext.clone().unwrap_or_default();
        let dotted = if ext.is_empty() { String::new() } else { format!(".{ext}") };
        match self {
            Scope::Stem => [String::new(), parts.stem.clone(), dotted],
            Scope::Ext => [format!("{}.", parts.stem), ext, String::new()],
            Scope::Name => [String::new(), parts.file_name(), String::new()],
            Scope::Path => [String::new(), join_path(parts), dotted],
        }
    }
}

macro_rules! step_types {
    ($($variant:ident($step:ty) = $name:literal,)*) => {
        /// A step as stored in a recipe (`[[step]]` tables, tagged by `type`).
        #[derive(Debug, Clone, Serialize)]
        #[serde(tag = "type")]
        pub enum StepConfig {
            $(#[serde(rename = $name)] $variant($step),)*
            /// A step type this version does not know, with all its keys. The
            /// recipe loads and saves intact, but cannot run.
            #[serde(untagged)]
            Unknown(toml::Table),
        }

        impl<'de> Deserialize<'de> for StepConfig {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let table = toml::Table::deserialize(d)?;
                let kind = table.get("type").and_then(toml::Value::as_str);
                let step: Result<_, toml::de::Error> = match kind.ok_or_else(|| D::Error::missing_field("type"))? {
                    $($name => table.try_into().map(StepConfig::$variant),)*
                    _ => Ok(StepConfig::Unknown(table)),
                };
                step.map_err(|e| D::Error::custom(e.to_string().trim_end()))
            }
        }

        /// Every step type this version knows.
        pub const STEP_TYPES: &[StepType] = &[$(StepType { name: $name, fields: <$step>::FIELDS },)*];

        impl StepConfig {
            /// The step's type; `None` when this version does not know it.
            pub fn step_type(&self) -> Option<&'static StepType> {
                match self {
                    $(StepConfig::$variant(_) => step_type($name),)*
                    StepConfig::Unknown(_) => None,
                }
            }

            pub fn enabled(&self) -> bool {
                match self {
                    $(StepConfig::$variant(s) => s.enabled,)*
                    StepConfig::Unknown(_) => true,
                }
            }

            pub fn when(&self) -> Option<&str> {
                match self {
                    $(StepConfig::$variant(s) => s.when.as_deref(),)*
                    StepConfig::Unknown(_) => None,
                }
            }

            /// The named block this step belongs to, if any.
            pub fn group(&self) -> Option<&str> {
                match self {
                    $(StepConfig::$variant(s) => s.group.as_deref(),)*
                    StepConfig::Unknown(_) => None,
                }
            }

            /// Where `when` is evaluated. A number step's condition decides
            /// which files are counted, before any step runs.
            pub fn when_place(&self) -> CondPlace {
                match self {
                    StepConfig::Number(_) => CondPlace::Numbering,
                    _ => CondPlace::Step,
                }
            }

            pub fn as_step(&self) -> Option<&dyn Step> {
                match self {
                    $(StepConfig::$variant(s) => Some(s),)*
                    StepConfig::Unknown(_) => None,
                }
            }
        }
    };
}

impl StepConfig {
    /// The type of a step this version doesn't know.
    pub fn unknown_type(&self) -> Option<&str> {
        let StepConfig::Unknown(step) = self else { return None };
        Some(step.get("type").and_then(toml::Value::as_str).unwrap_or_default())
    }
}

step_types! {
    Template(TemplateStep) = "template",
    Replace(Replace) = "replace",
    Case(Case) = "case",
    Insert(Insert) = "insert",
    Remove(Remove) = "remove",
    Extension(Extension) = "extension",
    Sanitize(Sanitize) = "sanitize",
    Clean(Clean) = "clean",
    Clear(Clear) = "clear",
    Number(Number) = "number",
    Date(AddDate) = "date",
    Info(Info) = "info",
    Folders(Folders) = "folders",
    PadNumbers(PadNumbers) = "pad_numbers",
    Extract(Extract) = "extract",
    Swap(Swap) = "swap",
    Shorten(Shorten) = "shorten",
    Set(SetName) = "set",
}

impl StepConfig {
    /// What the step does in a few signs; empty for an unknown type.
    pub fn summary(&self, label: Label<'_>) -> String {
        self.as_step().map(|s| s.summary(label)).unwrap_or_default()
    }
}

/// The step type called `name` in recipes.
pub fn step_type(name: &str) -> Option<&'static StepType> {
    STEP_TYPES.iter().find(|t| t.name == name)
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
    f: impl FnOnce(&str) -> Result<String, Fault>,
) -> Result<(), Fault> {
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
    pub fn run(step: &dyn Step, path: &str) -> Result<String, Fault> {
        let item = Item::new(path.into(), "/r".into(), ItemKind::File);
        let batch = Batch { tz: TimeZone::UTC, rules: NameRules::Portable, ..Default::default() };
        let tokens = ItemTokens::new(&item, &*batch.fs);
        let counters = CounterTable::default();
        let tables = Tables::new();
        let ctx = EvalCtx { tokens: &tokens, index: 0, batch: &batch, counters: &counters, tables: &tables, step: 0 };
        let mut parts = NameParts::from_item(&item).expect("a name");
        step.apply(&ctx, &mut parts)?;
        Ok(parts.relative())
    }

    pub fn ctx() -> CheckCtx<'static> {
        CheckCtx { params: &[], counters: &[], tables: &[], parts: &[] }
    }
}
