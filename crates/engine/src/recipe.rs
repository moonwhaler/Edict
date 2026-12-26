//! Recipe files (TOML, one recipe per file).
//!
//! Loading never loses information: keys and step types this version does not
//! understand are reported as issues. A recipe with a blocking issue loads and
//! displays, but cannot run.
//! Saving edits the original document in place, so comments and unknown keys
//! survive.

mod save;

use std::collections::{BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::counter::CounterDef;
use crate::fault::{Fault, IoFault, Message};
use crate::lookup::LookupDef;
use crate::metadata::Family;
use crate::model::Item;
use crate::scan::KindFilter;
use crate::steps::{CheckCtx, CondPlace, StepConfig, check_condition, check_reset};
use crate::template::{Condition, Primary, Reference, Template};
use crate::tokens;
use crate::value::Value;

pub use save::save;

pub const SCHEMA: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Recipe {
    pub schema: u32,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub filter: Filter,
    #[serde(default, rename = "param")]
    pub params: Vec<Param>,
    #[serde(default, rename = "counter")]
    pub counters: Vec<CounterDef>,
    #[serde(default, rename = "lookup")]
    pub lookups: Vec<LookupDef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub companions: Option<crate::companions::Companions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<Output>,
    #[serde(default)]
    pub order: Order,
    #[serde(default, rename = "step")]
    pub steps: Vec<StepConfig>,
}

/// Where results go: renamed in place, moved or copied to a folder.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Output {
    #[serde(default)]
    pub mode: OutputMode,
    /// Destination folder; may use `{$param}`. Without it, targets stay
    /// below each item's own folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// Compare the content of copies before finishing them.
    #[serde(default)]
    pub verify: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputMode {
    #[default]
    Rename,
    Move,
    Copy,
}

/// The resolved output of a batch.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OutputTarget {
    pub action: crate::plan::Action,
    /// Targets are built below this folder instead of each item's root.
    pub dest: Option<std::path::PathBuf>,
    pub verify: bool,
}

/// Which items a recipe applies to.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Filter {
    /// Only these extensions (case-insensitive, without the dot).
    #[serde(default)]
    pub extensions: Vec<String>,
    /// Glob patterns on the file name, e.g. `"IMG_*"`. Empty: everything.
    #[serde(default)]
    pub include: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub kind: Option<KindFilter>,
    #[serde(default)]
    pub recursive: Option<bool>,
    #[serde(default)]
    pub max_depth: Option<usize>,
    #[serde(default)]
    pub hidden: Option<bool>,
    /// A condition every item must meet, e.g. `"exists(exif.date)"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
}

impl Filter {
    fn globs(patterns: &[String]) -> Result<Option<globset::GlobSet>, Fault> {
        if patterns.is_empty() {
            return Ok(None);
        }
        let mut b = globset::GlobSetBuilder::new();
        for p in patterns {
            let g =
                globset::GlobBuilder::new(&crate::text::nfc(p)).case_insensitive(true).literal_separator(true).build();
            b.add(g.map_err(|e| Fault::Glob { pattern: p.clone(), why: e.to_string() })?);
        }
        b.build().map(Some).map_err(|e| Fault::Glob { pattern: patterns.join(", "), why: e.to_string() })
    }

    /// Keeps the items that pass the filter. Returns how many were removed.
    /// A companion group stays as a whole when any member that is not a
    /// sidecar passes.
    pub fn retain(&self, items: &mut Vec<Item>) -> Result<usize, Issue> {
        use crate::companions::Role;
        let include = Self::globs(&self.include).map_err(|e| Issue::blocking("filter.include", e))?;
        let exclude = Self::globs(&self.exclude).map_err(|e| Issue::blocking("filter.exclude", e))?;
        let exts: Vec<String> = self.extensions.iter().map(|e| e.trim_start_matches('.').to_lowercase()).collect();
        let before = items.len();
        let pass: Vec<bool> = items
            .iter()
            .map(|item| {
                let Some(name) = item.path.file_name() else { return false };
                let name_str = name.to_string_lossy();
                if !exts.is_empty() {
                    let (_, ext) = crate::model::split_name(&name_str, item.kind);
                    if !ext.is_some_and(|e| exts.contains(&e.to_lowercase())) {
                        return false;
                    }
                }
                let name = &*crate::text::nfc(&name_str);
                if include.as_ref().is_some_and(|g| !g.is_match(name)) {
                    return false;
                }
                !exclude.as_ref().is_some_and(|g| g.is_match(name))
            })
            .collect();
        let mut group_ok: HashMap<std::sync::Arc<std::path::Path>, bool> = HashMap::new();
        for (item, ok) in items.iter().zip(&pass) {
            if let Some(g) = &item.group
                && matches!(g.role, Role::Primary | Role::Alternate)
            {
                *group_ok.entry(g.primary.clone()).or_default() |= *ok;
            }
        }
        let mut k = pass.into_iter();
        items.retain(|item| {
            let ok = k.next().unwrap_or(false);
            match &item.group {
                Some(g) => group_ok.get(&g.primary).copied().unwrap_or(false),
                None => ok,
            }
        });
        Ok(before - items.len())
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParamKind {
    #[default]
    Text,
    Number,
}

/// A value the recipe asks for when it runs, used as `{$id}`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Param {
    pub id: String,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default, rename = "type")]
    pub kind: ParamKind,
    #[serde(default)]
    pub default: Option<String>,
}

impl Param {
    pub fn prompt(&self) -> &str {
        self.prompt.as_deref().unwrap_or(&self.id)
    }
}

/// Order of the batch, which decides counter numbering. Keys are `name`,
/// `path` or any token, prefixed with `-` for descending. Empty: the order
/// the items were added in.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Order {
    #[serde(default)]
    pub by: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[error("{path}: {message}")]
pub struct Issue {
    /// Location in the file, e.g. `step[2].pattern`.
    pub path: String,
    pub message: Message,
    pub blocks_run: bool,
}

impl Issue {
    pub fn blocking(path: impl Into<String>, message: impl Into<Message>) -> Self {
        Self { path: path.into(), message: message.into(), blocks_run: true }
    }
}

#[derive(Debug, Clone)]
pub struct Loaded {
    pub recipe: Recipe,
    pub issues: Vec<Issue>,
}

impl Loaded {
    pub fn runnable(&self) -> bool {
        !self.issues.iter().any(|i| i.blocks_run)
    }
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum RecipeError {
    /// The file can't be read or written.
    #[error("{0}")]
    File(IoFault),
    #[error("not a valid TOML file: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("recipe format {found} is newer than this version supports ({SCHEMA}); please update")]
    TooNew { found: i64 },
    #[error("{0}")]
    Invalid(String),
}

#[derive(Debug, thiserror::Error)]
pub enum ParamError {
    #[error("the recipe needs a value for \"{id}\" ({prompt}): pass --param {id}=…")]
    Missing { id: String, prompt: String },
    #[error("\"{id}\" must be a number, not \"{value}\"")]
    NotANumber { id: String, value: String },
    #[error("the recipe has no parameter \"{0}\"")]
    Unknown(String),
}

impl Recipe {
    /// Resolves parameter values: given ones first, then defaults.
    pub fn param_values(&self, given: &HashMap<String, String>) -> Result<HashMap<String, Value>, ParamError> {
        if let Some(k) = given.keys().find(|k| !self.params.iter().any(|p| &p.id == *k)) {
            return Err(ParamError::Unknown(k.clone()));
        }
        let mut out = HashMap::new();
        for p in &self.params {
            let raw = given
                .get(&p.id)
                .or(p.default.as_ref())
                .ok_or_else(|| ParamError::Missing { id: p.id.clone(), prompt: p.prompt().to_owned() })?;
            let v = match p.kind {
                ParamKind::Text => Value::Str(raw.clone()),
                ParamKind::Number => Value::Int(
                    raw.trim().parse().map_err(|_| ParamError::NotANumber { id: p.id.clone(), value: raw.clone() })?,
                ),
            };
            out.insert(p.id.clone(), v);
        }
        Ok(out)
    }

    /// Names the "extract" steps before step `index` produce.
    pub fn parts_before(&self, index: usize) -> Vec<String> {
        let extracts = self.steps.iter().take(index).filter_map(|s| match s {
            StepConfig::Extract(e) => Some(e.parts()),
            _ => None,
        });
        extracts.flatten().collect()
    }

    /// Checks settings and references. Every problem blocks running, except
    /// those of steps that are switched off.
    pub fn check(&self) -> Vec<Issue> {
        let mut out = Vec::new();
        let mut issue = |path: String, message: Message| out.push(Issue::blocking(path, message));
        let is_ident = |s: &str| {
            let mut c = s.chars();
            c.next().is_some_and(|f| f.is_alphabetic() || f == '_') && c.all(|x| x.is_alphanumeric() || x == '_')
        };

        let mut seen = HashSet::new();
        for (i, p) in self.params.iter().enumerate() {
            if !is_ident(&p.id) {
                issue(format!("param[{i}].id"), Fault::NotAnIdentifier.into());
            } else if !seen.insert(p.id.as_str()) {
                issue(format!("param[{i}].id"), Fault::DefinedTwice(p.id.clone()).into());
            }
            if p.kind == ParamKind::Number && p.default.as_ref().is_some_and(|d| d.trim().parse::<i64>().is_err()) {
                issue(format!("param[{i}].default"), Fault::DefaultNotANumber.into());
            }
        }
        let params: Vec<String> = self.params.iter().map(|p| p.id.clone()).collect();

        let mut seen = HashSet::new();
        for (i, l) in self.lookups.iter().enumerate() {
            if l.name.trim().is_empty() {
                issue(format!("lookup[{i}].name"), Fault::UnnamedTable.into());
            } else if !seen.insert(l.name.as_str()) {
                issue(format!("lookup[{i}].name"), Fault::DefinedTwice(l.name.clone()).into());
            }
        }
        let tables: Vec<String> = self.lookups.iter().map(|l| l.name.clone()).collect();

        let mut seen = HashSet::new();
        for (i, c) in self.counters.iter().enumerate() {
            if c.name.as_deref().is_some_and(|n| !is_ident(n)) {
                issue(format!("counter[{i}].name"), Fault::NotAnIdentifier.into());
            } else if !seen.insert(c.name.clone()) {
                let twice = c.name.clone().map_or(Fault::DefaultCounterTwice, Fault::DefinedTwice);
                issue(format!("counter[{i}].name"), twice.into());
            }
            if c.step == 0 {
                issue(format!("counter[{i}].step"), Fault::Zero.into());
            }
            let ctx = CheckCtx { params: &params, counters: &[], tables: &tables, parts: &[] };
            for f in check_reset("reset_on", &c.reset_on, &ctx) {
                issue(format!("counter[{i}].reset_on"), f.message);
            }
        }
        let mut counters: Vec<Option<String>> = self.counters.iter().map(|c| c.name.clone()).collect();
        if !counters.contains(&None) {
            counters.push(None); // the implicit default counter {n}
        }

        for (i, key) in self.order.by.iter().enumerate() {
            let k = key.strip_prefix('-').unwrap_or(key);
            if tokens::find(k).is_none() {
                issue(format!("order.by[{i}]"), Fault::UnknownSortKey(k.to_owned()).into());
            }
        }
        for (field, pats) in [("include", &self.filter.include), ("exclude", &self.filter.exclude)] {
            if let Err(e) = Filter::globs(pats) {
                issue(format!("filter.{field}"), e.into());
            }
        }

        let ctx = CheckCtx { params: &params, counters: &counters, tables: &tables, parts: &[] };
        out.extend(self.check_steps(&ctx));
        if let Some(w) = self.filter.when.as_deref().filter(|w| !w.trim().is_empty()) {
            let found = check_condition("when", w, &ctx, CondPlace::Filter);
            out.extend(found.into_iter().map(|f| Issue::blocking("filter.when", f.message)));
        }
        if let Some(to) = self.output.as_ref().and_then(|o| o.to.as_deref()) {
            match Template::parse(to) {
                Err(e) => out.push(Issue::blocking("output.to", e)),
                Ok(t) => {
                    for r in t.references() {
                        let fault = match r.primary {
                            Primary::Param(p) if params.contains(&p) => continue,
                            Primary::Param(p) => Fault::UnknownParam(p),
                            _ => Fault::ValueInDestination,
                        };
                        out.push(Issue::blocking("output.to", fault));
                    }
                }
            }
        }
        out
    }

    /// Checks every step with what the recipe declares and the parts found by
    /// the steps before it.
    fn check_steps(&self, declared: &CheckCtx<'_>) -> Vec<Issue> {
        let mut out = Vec::new();
        for (i, step) in self.steps.iter().enumerate() {
            let ctx = CheckCtx { parts: &self.parts_before(i), ..*declared };
            let mut found = step.as_step().map(|s| s.check(&ctx)).unwrap_or_default();
            if let Some(w) = step.when().filter(|w| !w.trim().is_empty()) {
                found.extend(check_condition("when", w, &ctx, step.when_place()));
            }
            // A step that is switched off doesn't run, so it can't stand in the way.
            out.extend(found.into_iter().map(|f| Issue {
                path: format!("step[{i}].{}", f.field),
                message: f.message,
                blocks_run: step.enabled(),
            }));
        }
        out
    }
}

impl Recipe {
    /// An empty recipe in the current format.
    pub fn new(name: impl Into<String>) -> Self {
        Recipe {
            schema: SCHEMA,
            name: name.into(),
            description: None,
            tags: Vec::new(),
            filter: Filter::default(),
            params: Vec::new(),
            counters: Vec::new(),
            lookups: Vec::new(),
            companions: None,
            output: None,
            order: Order::default(),
            steps: Vec::new(),
        }
    }

    /// Metadata families that `phase` reads.
    pub fn families(&self, phase: Phase) -> BTreeSet<Family> {
        let names = self.references(phase);
        names.iter().filter_map(|n| tokens::find(n)).map(|t| t.family).filter(|f| *f != Family::File).collect()
    }

    /// Names of all tokens that `phase` reads: in conditions, in the
    /// templates of enabled steps, in counter resets and in the order.
    pub fn references(&self, phase: Phase) -> BTreeSet<String> {
        fn tokens_in(refs: Vec<Reference>) -> impl Iterator<Item = String> {
            refs.into_iter().filter_map(|r| if let Primary::Token(name) = r.primary { Some(name) } else { None })
        }
        let when = |w: &str| Condition::parse(w).map(|c| c.references()).unwrap_or_default();
        if phase == Phase::Filter {
            return tokens_in(self.filter.when.as_deref().map(when).unwrap_or_default()).collect();
        }
        let mut out: BTreeSet<String> = self.order.by.iter().map(|k| k.trim_start_matches('-').to_owned()).collect();
        let steps = || self.steps.iter().filter(|s| s.enabled());
        out.extend(steps().filter_map(|s| s.when()).flat_map(|w| tokens_in(when(w))));
        let of_steps = steps().filter_map(|s| s.as_step()).flat_map(|s| s.templates());
        for t in of_steps.chain(self.counters.iter().map(|c| c.reset_on.clone())) {
            if let Ok(t) = Template::parse(&t) {
                out.extend(tokens_in(t.references()));
            }
        }
        out
    }

    /// Resolves `[output]`. `override_` (CLI `--copy-to` / `--move-to`)
    /// replaces the recipe's mode and folder. Relative folders are taken
    /// from the current directory.
    pub fn output_target(
        &self,
        params: &HashMap<String, Value>,
        override_: Option<(OutputMode, std::path::PathBuf)>,
    ) -> Result<OutputTarget, Issue> {
        use crate::plan::Action;
        let refused = |message: Message| Issue::blocking("output.to", message);
        let out = self.output.clone().unwrap_or_default();
        let (mode, dest) = match override_ {
            Some((m, p)) => (m, Some(p)),
            None => {
                let dest = match out.to.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
                    None => None,
                    Some(t) => {
                        let tpl = Template::parse(t).map_err(|e| refused(e.into()))?;
                        Some(std::path::PathBuf::from(
                            tpl.render_path(&ParamLookup(params)).map_err(|e| refused(e.into()))?,
                        ))
                    }
                };
                (out.mode, dest)
            }
        };
        let dest = match dest {
            Some(d) => Some(std::path::absolute(&d).map_err(|e| refused(Fault::Destination((&e).into()).into()))?),
            None => None,
        };
        let action = match (mode, &dest) {
            (OutputMode::Copy, _) => Action::Copy,
            (OutputMode::Move, Some(_)) => Action::MoveTo,
            _ => Action::Rename,
        };
        // Rename keeps files below their own folders.
        let dest = if mode == OutputMode::Rename { None } else { dest };
        Ok(OutputTarget { action, dest, verify: out.verify })
    }

    /// The recipe's lookup tables, ready for evaluation.
    pub fn tables(&self) -> crate::lookup::Tables {
        crate::lookup::tables(&self.lookups)
    }
}

/// When metadata is needed: for the filter condition, or for evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Filter,
    Evaluate,
}

/// Parameters only: `output.to` is resolved once per batch, not per file.
struct ParamLookup<'a>(&'a HashMap<String, Value>);

impl crate::template::Lookup for ParamLookup<'_> {
    fn token(&self, _name: &str) -> Value {
        Value::Missing
    }
    fn param(&self, name: &str) -> Option<Value> {
        self.0.get(name).cloned()
    }
    fn counter(&self, _name: Option<&str>) -> Option<crate::template::CounterValue> {
        None
    }
    fn tz(&self) -> &jiff::tz::TimeZone {
        static UTC: jiff::tz::TimeZone = jiff::tz::TimeZone::UTC;
        &UTC
    }
}

pub fn parse(text: &str) -> Result<Loaded, RecipeError> {
    parse_with_base(text, None)
}

/// Like [`parse`]; `base` is the folder of the recipe file, used to read
/// lookup files. Recipes without a file (starters, unsaved ones) have none.
pub fn parse_with_base(text: &str, base: Option<&std::path::Path>) -> Result<Loaded, RecipeError> {
    let mut loaded = parse_inner(text)?;
    for (i, l) in loaded.recipe.lookups.iter_mut().enumerate() {
        let Some(f) = l.file.as_deref().filter(|f| !f.trim().is_empty()) else { continue };
        let path = std::path::Path::new(f);
        let full = match base {
            _ if path.is_absolute() => path.to_path_buf(),
            Some(b) => b.join(path),
            None => {
                loaded.issues.push(Issue::blocking(format!("lookup[{i}].file"), Fault::UnsavedRecipe));
                continue;
            }
        };
        match crate::lookup::read_csv(&full, l.header) {
            Ok(entries) => l.loaded = Some(entries),
            Err(e) => loaded.issues.push(Issue::blocking(format!("lookup[{i}].file"), e)),
        }
    }
    Ok(loaded)
}

fn parse_inner(text: &str) -> Result<Loaded, RecipeError> {
    let raw: toml::Table = toml::from_str(text)?;
    let schema = raw.get("schema").and_then(toml::Value::as_integer);
    let recipe: Recipe = match toml::Value::Table(raw.clone()).try_into() {
        Ok(r) => r,
        Err(e) => {
            return Err(match schema {
                Some(found) if found > i64::from(SCHEMA) => RecipeError::TooNew { found },
                _ => RecipeError::Invalid(e.to_string()),
            });
        }
    };
    let mut issues = Vec::new();
    if recipe.schema > SCHEMA {
        issues.push(Issue::blocking("schema", Fault::NewerFormat(recipe.schema)));
    }
    // Keys that do not survive a typed round trip are unknown to this version.
    let back = toml::Value::try_from(&recipe).map_err(|e| RecipeError::Invalid(e.to_string()))?;
    for (i, step) in recipe.steps.iter().enumerate() {
        if let Some(name) = step.unknown_type() {
            issues.push(Issue::blocking(format!("step[{i}].type"), Fault::UnknownStep(name.to_owned())));
        }
    }
    diff(&toml::Value::Table(raw), &back, "", &mut issues);
    issues.extend(recipe.check());
    Ok(Loaded { recipe, issues })
}

fn diff(raw: &toml::Value, back: &toml::Value, path: &str, issues: &mut Vec<Issue>) {
    match (raw, back) {
        (toml::Value::Table(r), toml::Value::Table(b)) => {
            for (k, v) in r {
                let p = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
                match b.get(k) {
                    Some(bv) => diff(v, bv, &p, issues),
                    None => issues.push(Issue::blocking(p, Fault::UnknownSetting)),
                }
            }
        }
        (toml::Value::Array(r), toml::Value::Array(b)) => {
            for (i, (rv, bv)) in r.iter().zip(b).enumerate() {
                diff(rv, bv, &format!("{path}[{i}]"), issues);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_minimal_recipe() {
        let l =
            parse("schema = 1\nname = \"x\"\n[[step]]\ntype = \"replace\"\nfind = \"a\"\nreplace = \"b\"\n").unwrap();
        assert!(l.runnable(), "{:?}", l.issues);
        assert_eq!(l.recipe.steps.len(), 1);
    }

    #[test]
    fn unknown_keys_block_run() {
        let l =
            parse("schema = 1\nname = \"x\"\nfuture = 3\n[[step]]\ntype = \"replace\"\nfind = \"a\"\nmystery = true\n")
                .unwrap();
        let paths: Vec<_> = l.issues.iter().map(|i| i.path.as_str()).collect();
        assert_eq!(paths, vec!["future", "step[0].mystery"]);
        assert!(!l.runnable());
    }

    #[test]
    fn defaults_written_out_are_known_settings() {
        let l = parse(
            r#"schema = 1
name = "x"
description = ""
tags = []
[filter]
when = ""
[companions]
enabled = true
[output]
mode = "rename"
to = ""
verify = false
[[lookup]]
name = "a"
entries = {}
file = ""
header = false
case_sensitive = false
[[step]]
type = "sanitize"
ascii = false
group = ""
[[step]]
type = "extract"
pattern = ""
remove = false
"#,
        )
        .unwrap();
        assert_eq!(l.issues, []);
        assert!(parse("schema = 1\nname = \"x\"\nlookup = []\nstep = []\n").unwrap().runnable());
    }

    #[test]
    fn what_decides_the_numbers_is_checked() {
        let issues = |text: &str| -> Vec<String> {
            let l = parse(&format!("schema = 1\nname = \"x\"\n{text}")).unwrap();
            l.issues.into_iter().map(|i| i.to_string()).collect()
        };
        let number = |setting: &str| issues(&format!("[[step]]\ntype = \"number\"\n{setting}\n"));
        assert_eq!(
            number("reset = \"{parnet}\""),
            ["step[0].reset: unknown token \"parnet\" (at position 2); did you mean \"parent\"?"]
        );
        for fine in ["reset = \"batch\"", "reset = \"folder\"", "reset = \"{parent}\"", "when = \"size > 1\""] {
            assert!(number(fine).is_empty(), "{fine}");
        }
        let counters = "counters can't be used here: this decides which number a file gets (at position";
        let parts = "extracted parts can't be used here: this is checked before the steps run (at position";
        assert_eq!(number("when = \"n > 1\""), [format!("step[0].when: {counters} 1)")]);
        assert_eq!(number("reset = \"{n}\""), [format!("step[0].reset: {counters} 2)")]);
        assert_eq!(number("when = \"exists(part.x)\""), [format!("step[0].when: {parts} 1)")]);
        assert_eq!(issues("[[counter]]\nreset_on = \"{part.x}\"\n"), [format!("counter[0].reset_on: {parts} 2)")]);
        let found = "[[step]]\ntype = \"extract\"\nwhat = \"pattern\"\npattern = \"(?<x>.)\"\n";
        assert!(
            issues(&format!("{found}[[step]]\ntype = \"clear\"\nwhen = \"n > 1 and exists(part.x)\"\n")).is_empty()
        );
        for same in ["Folder", "parent", "{$p}"] {
            let text = format!("[[param]]\nid = \"p\"\n[[step]]\ntype = \"number\"\nreset = \"{same}\"\n");
            let found = issues(&text);
            assert_eq!(found.len(), 1, "{same}");
            assert!(found[0].contains("is the same for every file"), "{found:?}");
        }
    }

    #[test]
    fn parts_must_come_from_an_earlier_step() {
        let messages = |text: &str| -> Vec<String> {
            let l = parse(&format!("schema = 1\nname = \"x\"\n{text}")).unwrap();
            l.issues.into_iter().map(|i| i.to_string()).collect()
        };
        let extract = "[[step]]\ntype = \"extract\"\n";
        let set = |text: &str| format!("[[step]]\ntype = \"set\"\ntext = \"{text}\"\n");
        assert_eq!(messages(&format!("{extract}{}", set("{part.season} {part.title ?? stem}"))), [""; 0]);
        assert_eq!(
            messages(&format!("{extract}{}", set("{part.sesaon}"))),
            ["step[1].text: unknown token \"part.sesaon\" (at position 2); did you mean \"part.season\"?"]
        );
        let unknown = |step: usize| format!("step[{step}].text: unknown token \"part.season\" (at position 2)");
        assert_eq!(messages(&format!("{}{extract}", set("{part.season}"))), [unknown(0)]);
        // Switching the step off is no error: a fallback may be written for it.
        assert_eq!(messages(&format!("{extract}enabled = false\n{}", set("{part.season ?? 1}"))), [""; 0]);
    }

    #[test]
    fn a_disabled_step_with_an_error_does_not_block() {
        let text =
            "schema = 1\nname = \"x\"\n[[step]]\ntype = \"replace\"\nfind = \"(\"\nregex = true\nwhen = \"nope\"\n";
        assert!(!parse(text).unwrap().runnable());
        let off = parse(&format!("{text}enabled = false\n")).unwrap();
        assert_eq!(off.issues.len(), 2, "still reported: {:?}", off.issues);
        assert!(off.runnable());
        // What this version doesn't know blocks also when it is switched off.
        let unknown = "schema = 1\nname = \"x\"\n[[step]]\ntype = \"teleport\"\nenabled = false\n";
        assert!(!parse(unknown).unwrap().runnable());
    }

    #[test]
    fn name_filters_match_accents_however_they_are_spelled() {
        let filter = Filter { include: vec!["Café*".into()], ..Filter::default() };
        let item = |n: &str| Item::new(format!("/r/{n}").into(), "/r".into(), crate::ItemKind::File);
        let mut items = vec![item("Cafe\u{301} 1.jpg"), item("Café 2.jpg"), item("Cafe 3.jpg")];
        assert_eq!(filter.retain(&mut items), Ok(1));
    }

    #[test]
    fn unreadable_dates_block_run() {
        for when in ["modified >= '2024-7-1'", "modified >= '01.07.2024'"] {
            let l = parse(&format!("schema = 1\nname = \"x\"\n[filter]\nwhen = \"{when}\"\n")).unwrap();
            assert!(!l.runnable(), "{when}");
            assert!(l.issues[0].message.to_string().starts_with("unreadable date \""), "{:?}", l.issues);
        }
    }

    #[test]
    fn unknown_step_and_when_block_run() {
        let l = parse(
            "schema = 1\nname = \"x\"\n[[step]]\ntype = \"teleport\"\nspeed = 9\n[[step]]\ntype = \"replace\"\nfind = \"a\"\nwhen = \"ext == 'jpg'\"\n",
        )
        .unwrap();
        let paths: Vec<_> = l.issues.iter().map(|i| i.path.as_str()).collect();
        assert_eq!(paths, vec!["step[0].type"], "a valid condition no longer blocks");
        let l = parse(
            "schema = 1\nname = \"x\"\n[filter]\nwhen = \"n > 1\"\n[[step]]\ntype = \"replace\"\nfind = \"a\"\nwhen = \"ext = 'jpg'\"\n[[step]]\ntype = \"case\"\nmode = \"upper\"\nwhen = \"nope.token\"\n",
        )
        .unwrap();
        let paths: Vec<_> = l.issues.iter().map(|i| i.path.as_str()).collect();
        assert_eq!(paths, vec!["step[0].when", "step[1].when", "filter.when"], "{:?}", l.issues);
        assert!(l.issues[2].message.to_string().contains("counters"));
    }

    #[test]
    fn documented_example_loads() {
        let doc = include_str!("../../../docs/recipe-format.md");
        let start = doc.find("```toml\n").unwrap() + 8;
        let end = start + doc[start..].find("```").unwrap();
        let l = parse(&doc[start..end]).unwrap();
        assert!(l.runnable(), "{:?}", l.issues);
        assert!(l.recipe.companions.is_some() && l.recipe.output.is_some());
    }

    #[test]
    fn families_per_phase() {
        let l = parse(
            r#"schema = 1
name = "x"
[filter]
when = "exists(exif.date)"
[order]
by = ["audio.track"]
[[counter]]
reset_on = "{video.date}"
[[step]]
type = "template"
pattern = "{hash.crc32} {media.date}"
when = "audio.year > 2000"
"#,
        )
        .unwrap();
        assert!(l.runnable(), "{:?}", l.issues);
        use crate::metadata::{Family, HashAlg};
        let f: Vec<Family> = l.recipe.families(Phase::Filter).into_iter().collect();
        assert_eq!(f, vec![Family::Image]);
        let e: Vec<Family> = l.recipe.families(Phase::Evaluate).into_iter().collect();
        assert_eq!(e, vec![Family::Audio, Family::Video, Family::Media, Family::Hash(HashAlg::Crc32)]);
    }

    #[test]
    fn lookup_tables_load_and_check() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.csv"), "Beatles,The Beatles\n").unwrap();
        let text = "schema = 1\nname = \"x\"\n[[lookup]]\nname = \"a\"\nfile = \"a.csv\"\n[[step]]\ntype = \"template\"\npattern = \"{stem|lookup('a') ?? stem}{stem|lookup('b')}\"\n";
        let l = parse_with_base(text, Some(dir.path())).unwrap();
        assert_eq!(l.issues.len(), 1, "{:?}", l.issues);
        assert!(l.issues[0].message.to_string().contains("unknown lookup table \"b\""));
        assert_eq!(l.recipe.tables()["a"].get("beatles"), Some("The Beatles"));
        let l = parse(text).unwrap();
        assert!(
            l.issues.iter().any(|i| i.path == "lookup[0].file" && i.message.to_string().contains("save the recipe"))
        );
        // Saving keeps the file reference and never inlines the CSV.
        let saved = save(text, &l.recipe).unwrap();
        assert!(saved.contains("file = \"a.csv\"") && !saved.contains("The Beatles"), "{saved}");
    }

    #[test]
    fn newer_schema_is_reported() {
        let l = parse("schema = 2\nname = \"x\"\n").unwrap();
        assert!(!l.runnable());
    }

    #[test]
    fn full_recipe_checks_references() {
        let text = r#"
schema = 1
name = "Album"

[filter]
extensions = ["flac", "mp3"]

[[param]]
id = "year"
type = "number"

[[counter]]
pad = "auto"

[[counter]]
name = "disc"
reset_on = "folder"

[order]
by = ["path", "-modified"]

[[step]]
type = "template"
pattern = "{$year} {n.disc}-{n} {stem}"

[[step]]
type = "template"
pattern = "{$nope} {n.other} {artst}"
"#;
        let l = parse(text).unwrap();
        let msgs: Vec<String> = l.issues.iter().map(|i| i.to_string()).collect();
        assert_eq!(msgs.len(), 3, "{msgs:#?}");
        assert!(msgs.iter().all(|m| m.starts_with("step[1].pattern")));
    }

    #[test]
    fn params_resolve() {
        let l = parse("schema = 1\nname = \"x\"\n[[param]]\nid = \"y\"\ntype = \"number\"\n[[param]]\nid = \"t\"\ndefault = \"d\"\n")
            .unwrap();
        let mut given = HashMap::new();
        assert!(matches!(l.recipe.param_values(&given), Err(ParamError::Missing { .. })));
        given.insert("y".to_owned(), "x".to_owned());
        assert!(matches!(l.recipe.param_values(&given), Err(ParamError::NotANumber { .. })));
        given.insert("y".to_owned(), "1997".to_owned());
        let v = l.recipe.param_values(&given).unwrap();
        assert_eq!(v["y"], Value::Int(1997));
        assert_eq!(v["t"], Value::Str("d".into()));
        given.insert("zzz".to_owned(), "1".to_owned());
        assert!(matches!(l.recipe.param_values(&given), Err(ParamError::Unknown(_))));
    }

    #[test]
    fn save_preserves_comments_and_unknown_keys() {
        let original = "# my recipe\nschema = 1\nname = \"Old\" # inline\nfuture = true\n\n[[step]]\n# step comment\ntype = \"replace\"\nfind = \"a\"\n";
        let mut l = parse(original).unwrap();
        l.recipe.name = "New".into();
        let saved = save(original, &l.recipe).unwrap();
        assert!(saved.contains("# my recipe"), "{saved}");
        assert!(saved.contains("# step comment"), "{saved}");
        assert!(saved.contains("future = true"), "{saved}");
        assert!(saved.contains("name = \"New\""), "{saved}");
        // Defaults that were left out by hand are not added.
        assert!(!saved.contains("enabled"), "{saved}");
        assert!(!saved.contains("[filter]"), "{saved}");
        let again = parse(&saved).unwrap();
        assert_eq!(again.recipe.name, "New");
    }
}
