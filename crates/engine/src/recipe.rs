//! Recipe files (TOML, one recipe per file).
//!
//! Loading never loses information: keys this version does not understand,
//! unknown step types and features that are not implemented yet are reported
//! as issues. A recipe with a blocking issue loads and displays, but cannot run.
//! Saving edits the original document in place, so comments and unknown keys
//! survive.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::counter::CounterDef;
use crate::lookup::LookupDef;
use crate::metadata::Family;
use crate::model::Item;
use crate::scan::KindFilter;
use crate::steps::{CheckCtx, CondPlace, StepConfig, check_condition, check_template};
use crate::tokens;
use crate::value::Value;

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
    #[serde(default, rename = "lookup", skip_serializing_if = "Vec::is_empty")]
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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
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
    fn globs(patterns: &[String]) -> Result<Option<globset::GlobSet>, String> {
        if patterns.is_empty() {
            return Ok(None);
        }
        let mut b = globset::GlobSetBuilder::new();
        for p in patterns {
            let g = globset::GlobBuilder::new(p).case_insensitive(true).literal_separator(true).build();
            b.add(g.map_err(|e| format!("\"{p}\": {e}"))?);
        }
        b.build().map(Some).map_err(|e| e.to_string())
    }

    /// Keeps the items that pass the filter. Returns how many were removed.
    /// A companion group stays as a whole when any member that is not a
    /// sidecar passes.
    pub fn retain(&self, items: &mut Vec<Item>) -> Result<usize, String> {
        use crate::companions::Role;
        let include = Self::globs(&self.include)?;
        let exclude = Self::globs(&self.exclude)?;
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Issue {
    /// Location in the file, e.g. `step[2].pattern`.
    pub path: String,
    pub message: String,
    pub blocks_run: bool,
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

#[derive(Debug, thiserror::Error)]
pub enum RecipeError {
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

    /// Checks settings and references; every problem blocks running.
    pub fn check(&self) -> Vec<Issue> {
        let mut out = Vec::new();
        let mut issue = |path: String, message: String| out.push(Issue { path, message, blocks_run: true });
        let is_ident = |s: &str| {
            let mut c = s.chars();
            c.next().is_some_and(|f| f.is_alphabetic() || f == '_') && c.all(|x| x.is_alphanumeric() || x == '_')
        };

        let mut seen = HashSet::new();
        for (i, p) in self.params.iter().enumerate() {
            if !is_ident(&p.id) {
                issue(format!("param[{i}].id"), "use letters, digits and _ only".into());
            } else if !seen.insert(p.id.as_str()) {
                issue(format!("param[{i}].id"), format!("\"{}\" is defined twice", p.id));
            }
            if p.kind == ParamKind::Number && p.default.as_ref().is_some_and(|d| d.trim().parse::<i64>().is_err()) {
                issue(format!("param[{i}].default"), "must be a number".into());
            }
        }
        let params: Vec<String> = self.params.iter().map(|p| p.id.clone()).collect();

        let mut seen = HashSet::new();
        for (i, l) in self.lookups.iter().enumerate() {
            if l.name.trim().is_empty() {
                issue(format!("lookup[{i}].name"), "a lookup table needs a name".into());
            } else if !seen.insert(l.name.as_str()) {
                issue(format!("lookup[{i}].name"), format!("\"{}\" is defined twice", l.name));
            }
        }
        let tables: Vec<String> = self.lookups.iter().map(|l| l.name.clone()).collect();

        let mut seen = HashSet::new();
        for (i, c) in self.counters.iter().enumerate() {
            if c.name.as_deref().is_some_and(|n| !is_ident(n)) {
                issue(format!("counter[{i}].name"), "use letters, digits and _ only".into());
            } else if !seen.insert(c.name.clone()) {
                let what = c.name.as_deref().map_or("the default counter".to_owned(), |n| format!("\"{n}\""));
                issue(format!("counter[{i}].name"), format!("{what} is defined twice"));
            }
            if c.step == 0 {
                issue(format!("counter[{i}].step"), "must not be 0".into());
            }
            if !matches!(c.reset_on.as_str(), "batch" | "folder" | "") {
                let ctx = CheckCtx { params: &params, counters: &[], tables: &tables };
                for f in check_template("reset_on", &c.reset_on, &ctx) {
                    issue(format!("counter[{i}].reset_on"), f.message);
                }
            }
        }
        let mut counters: Vec<Option<String>> = self.counters.iter().map(|c| c.name.clone()).collect();
        if !counters.contains(&None) {
            counters.push(None); // the implicit default counter {n}
        }

        for (i, key) in self.order.by.iter().enumerate() {
            let k = key.strip_prefix('-').unwrap_or(key);
            if tokens::find(k).is_none() {
                issue(format!("order.by[{i}]"), format!("unknown sort key \"{k}\""));
            }
        }
        for (field, pats) in [("include", &self.filter.include), ("exclude", &self.filter.exclude)] {
            if let Err(e) = Filter::globs(pats) {
                issue(format!("filter.{field}"), format!("invalid pattern {e}"));
            }
        }

        let ctx = CheckCtx { params: &params, counters: &counters, tables: &tables };
        for (i, step) in self.steps.iter().enumerate() {
            if let Some(s) = step.as_step() {
                for f in s.check(&ctx) {
                    issue(format!("step[{i}].{}", f.field), f.message);
                }
            }
            if let Some(w) = step.when().filter(|w| !w.trim().is_empty()) {
                for f in check_condition("when", w, &ctx, CondPlace::Step) {
                    issue(format!("step[{i}].when"), f.message);
                }
            }
        }
        if let Some(w) = self.filter.when.as_deref().filter(|w| !w.trim().is_empty()) {
            for f in check_condition("when", w, &ctx, CondPlace::Filter) {
                issue("filter.when".into(), f.message);
            }
        }
        if let Some(to) = self.output.as_ref().and_then(|o| o.to.as_deref()) {
            match crate::template::Template::parse(to) {
                Err(e) => issue("output.to".into(), e.message),
                Ok(t) => {
                    for r in t.references() {
                        match &r.primary {
                            crate::template::Primary::Param(p) if params.contains(p) => {}
                            crate::template::Primary::Param(p) => {
                                issue("output.to".into(), format!("unknown parameter \"${p}\""))
                            }
                            _ => issue("output.to".into(), "only {$parameters} can be used in the destination".into()),
                        }
                    }
                }
            }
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

    /// Metadata families the recipe refers to anywhere (step settings,
    /// conditions, order keys, counter resets). Over-approximates: every
    /// string setting that parses as a template counts.
    pub fn families(&self, phase: Phase) -> std::collections::BTreeSet<Family> {
        let mut names: Vec<String> = Vec::new();
        let push_refs = |refs: Vec<crate::template::Reference>, names: &mut Vec<String>| {
            for r in refs {
                if let crate::template::Primary::Token(n) = r.primary {
                    names.push(n);
                }
            }
        };
        let from_cond = |s: &str, names: &mut Vec<String>| {
            if let Ok(c) = crate::template::Condition::parse(s) {
                push_refs(c.references(), names);
            }
        };
        if phase == Phase::Filter {
            if let Some(w) = &self.filter.when {
                from_cond(w, &mut names);
            }
            return family_set(&names);
        }
        for step in self.steps.iter().filter(|s| s.enabled()) {
            if let Some(w) = step.when() {
                from_cond(w, &mut names);
            }
        }
        let mut from_template = |s: &str| {
            if let Ok(t) = crate::template::Template::parse(s) {
                for r in t.references() {
                    if let crate::template::Primary::Token(n) = r.primary {
                        names.push(n);
                    }
                }
            }
        };
        for step in self.steps.iter().filter(|s| s.enabled()) {
            if let Ok(toml::Value::Table(t)) = toml::Value::try_from(step) {
                for v in t.values() {
                    if let toml::Value::String(s) = v {
                        from_template(s);
                    }
                }
            }
        }
        for step in self.steps.iter().filter(|s| s.enabled()) {
            if let Some(s) = step.as_step() {
                for t in s.templates() {
                    from_template(&t);
                }
            }
        }
        for c in &self.counters {
            from_template(&c.reset_on);
        }
        for k in &self.order.by {
            names.push(k.trim_start_matches('-').to_owned());
        }
        family_set(&names)
    }

    /// Resolves `[output]`. `override_` (CLI `--copy-to` / `--move-to`)
    /// replaces the recipe's mode and folder. Relative folders are taken
    /// from the current directory.
    pub fn output_target(
        &self,
        params: &HashMap<String, Value>,
        override_: Option<(OutputMode, std::path::PathBuf)>,
    ) -> Result<OutputTarget, String> {
        use crate::plan::Action;
        let out = self.output.clone().unwrap_or_default();
        let (mode, dest) = match override_ {
            Some((m, p)) => (m, Some(p)),
            None => {
                let dest = match out.to.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
                    None => None,
                    Some(t) => {
                        let tpl =
                            crate::template::Template::parse(t).map_err(|e| format!("output.to: {}", e.message))?;
                        Some(std::path::PathBuf::from(
                            tpl.render_path(&ParamLookup(params)).map_err(|e| format!("output.to: {e}"))?,
                        ))
                    }
                };
                (out.mode, dest)
            }
        };
        let dest = match dest {
            Some(d) => Some(std::path::absolute(&d).map_err(|e| format!("output.to: {e}"))?),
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

fn family_set(names: &[String]) -> std::collections::BTreeSet<Family> {
    let mut out = std::collections::BTreeSet::new();
    for n in names {
        if let Some(info) = tokens::find(n)
            && info.family != Family::File
        {
            out.insert(info.family);
        }
    }
    out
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
                loaded.issues.push(Issue {
                    path: format!("lookup[{i}].file"),
                    message: "save the recipe before using a lookup file (its path is relative to the recipe)".into(),
                    blocks_run: true,
                });
                continue;
            }
        };
        match crate::lookup::read_csv(&full, l.header) {
            Ok(m) => l.loaded = Some(std::sync::Arc::new(m)),
            Err(e) => loaded.issues.push(Issue { path: format!("lookup[{i}].file"), message: e, blocks_run: true }),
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
        issues.push(Issue {
            path: "schema".into(),
            message: format!("written for format {}, this version supports {SCHEMA}", recipe.schema),
            blocks_run: true,
        });
    }
    // Keys that do not survive a typed round trip are unknown to this version.
    let back = toml::Value::try_from(&recipe).map_err(|e| RecipeError::Invalid(e.to_string()))?;
    let raw_steps = raw.get("step").and_then(toml::Value::as_array);
    for (i, step) in recipe.steps.iter().enumerate() {
        let p = format!("step[{i}]");
        if matches!(step, StepConfig::Unknown) {
            let name = raw_steps
                .and_then(|s| s.get(i))
                .and_then(|s| s.get("type"))
                .and_then(toml::Value::as_str)
                .unwrap_or("?");
            issues.push(Issue {
                path: format!("{p}.type"),
                message: format!("unknown step type \"{name}\""),
                blocks_run: true,
            });
        }
    }
    diff(&toml::Value::Table(raw), &back, "", &recipe, &mut issues);
    issues.extend(recipe.check());
    Ok(Loaded { recipe, issues })
}

fn diff(raw: &toml::Value, back: &toml::Value, path: &str, recipe: &Recipe, issues: &mut Vec<Issue>) {
    match (raw, back) {
        (toml::Value::Table(r), toml::Value::Table(b)) => {
            for (k, v) in r {
                let p = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
                match b.get(k) {
                    Some(bv) => diff(v, bv, &p, recipe, issues),
                    None => issues.push(Issue { path: p, message: "unknown setting".into(), blocks_run: true }),
                }
            }
        }
        (toml::Value::Array(r), toml::Value::Array(b)) => {
            for (i, (rv, bv)) in r.iter().zip(b).enumerate() {
                if path == "step" && matches!(recipe.steps.get(i), Some(StepConfig::Unknown)) {
                    continue;
                }
                diff(rv, bv, &format!("{path}[{i}]"), recipe, issues);
            }
        }
        _ => {}
    }
}

/// Writes `recipe` into `original` (the file's current text). Only values
/// that differ from what `original` already says are touched, so comments,
/// formatting, defaults left out by hand and keys unknown to this version
/// all survive.
pub fn save(original: &str, recipe: &Recipe) -> Result<String, RecipeError> {
    let invalid = |e: &dyn std::fmt::Display| RecipeError::Invalid(e.to_string());
    let to_doc = |r: &Recipe| -> Result<toml_edit::DocumentMut, RecipeError> {
        toml::to_string(r).map_err(|e| invalid(&e))?.parse().map_err(|e: toml_edit::TomlError| invalid(&e))
    };
    let new = to_doc(recipe)?;
    if original.trim().is_empty() {
        let mut doc = new;
        prune_empty(doc.as_table_mut());
        return Ok(doc.to_string());
    }
    let mut doc: toml_edit::DocumentMut = original.parse().map_err(|e: toml_edit::TomlError| invalid(&e))?;
    let old = to_doc(&parse(original)?.recipe)?;
    merge_table(doc.as_table_mut(), new.as_table(), Some(old.as_table()));
    Ok(doc.to_string())
}

fn same(a: &toml_edit::Item, b: &toml_edit::Item) -> bool {
    a.to_string().trim() == b.to_string().trim()
}

/// Applies the difference between `old` and `new` to `dst`.
fn merge_table(dst: &mut toml_edit::Table, new: &toml_edit::Table, old: Option<&toml_edit::Table>) {
    for (key, item) in new.iter() {
        let old_item = old.and_then(|o| o.get(key));
        if old_item.is_some_and(|o| same(o, item)) {
            continue;
        }
        match (dst.get_mut(key), item) {
            (Some(toml_edit::Item::Table(d)), toml_edit::Item::Table(s)) => {
                merge_table(d, s, old_item.and_then(toml_edit::Item::as_table));
            }
            (Some(toml_edit::Item::ArrayOfTables(d)), toml_edit::Item::ArrayOfTables(s)) => {
                let olds = old_item.and_then(toml_edit::Item::as_array_of_tables);
                for (i, st) in s.iter().enumerate() {
                    match d.get_mut(i) {
                        Some(dt) => merge_table(dt, st, olds.and_then(|o| o.get(i))),
                        None => {
                            let mut t = st.clone();
                            prune_empty(&mut t);
                            d.push(t);
                        }
                    }
                }
                while d.len() > s.len() {
                    d.remove(d.len() - 1);
                }
            }
            (Some(toml_edit::Item::Value(d)), toml_edit::Item::Value(s)) => {
                let decor = d.decor().clone();
                *d = s.clone();
                *d.decor_mut() = decor;
            }
            (_, item) => {
                let mut item = item.clone();
                if let Some(t) = item.as_table_mut() {
                    prune_empty(t);
                }
                dst.insert(key, item);
            }
        }
    }
    // Keys this version knows that the recipe no longer has.
    if let Some(old) = old {
        for (key, _) in old.iter() {
            if !new.contains_key(key) {
                dst.remove(key);
            }
        }
    }
}

/// Drops empty arrays and tables (defaults) from freshly written tables.
fn prune_empty(t: &mut toml_edit::Table) {
    let keys: Vec<String> = t.iter().map(|(k, _)| k.to_owned()).collect();
    for k in keys {
        let empty = match t.get_mut(&k) {
            Some(toml_edit::Item::Table(sub)) => {
                prune_empty(sub);
                sub.is_empty()
            }
            Some(toml_edit::Item::Value(toml_edit::Value::Array(a))) => a.is_empty(),
            Some(toml_edit::Item::ArrayOfTables(a)) => a.is_empty(),
            _ => false,
        };
        if empty {
            t.remove(&k);
        }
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
        assert!(l.issues[2].message.contains("counters"));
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
        assert!(l.issues[0].message.contains("unknown lookup table \"b\""));
        assert_eq!(l.recipe.tables()["a"].get("beatles"), Some("The Beatles"));
        let l = parse(text).unwrap();
        assert!(l.issues.iter().any(|i| i.path == "lookup[0].file" && i.message.contains("save the recipe")));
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
        let msgs: Vec<String> = l.issues.iter().map(|i| format!("{}: {}", i.path, i.message)).collect();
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
