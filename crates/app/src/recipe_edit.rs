//! Step cards and field editors. Every step is edited through its TOML
//! table, so all step types share one code path and the engine's own
//! deserialisation and checks validate the result.

use edict_engine::recipe::Recipe;
use edict_engine::steps::{CheckCtx, CondPlace, StepConfig, check_condition, check_template};
use edict_engine::template::{Condition, Part, Template};

/// How a field is edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text = 0,
    Switch = 1,
    Choice = 2,
    Number = 3,
    Template = 4,
    /// A folder path with a picker button.
    Folder = 5,
    /// A condition (`when`), coloured and checked like a template.
    Condition = 6,
}

pub struct Spec {
    pub key: &'static str,
    pub kind: Kind,
    pub choices: &'static [&'static str],
}

const fn f(key: &'static str, kind: Kind) -> Spec {
    Spec { key, kind, choices: &[] }
}

const fn c(key: &'static str, choices: &'static [&'static str]) -> Spec {
    Spec { key, kind: Kind::Choice, choices }
}

const SCOPES: &[&str] = &["stem", "name", "ext", "path"];

const WHEN: Spec = f("when", Kind::Condition);

const TEMPLATE: &[Spec] = &[f("pattern", Kind::Template), c("scope", SCOPES), WHEN];
const REPLACE: &[Spec] = &[
    f("find", Kind::Text),
    f("replace", Kind::Text),
    f("regex", Kind::Switch),
    f("case_sensitive", Kind::Switch),
    f("occurrence", Kind::Number),
    c("scope", SCOPES),
    WHEN,
];
const CASE: &[Spec] = &[c("mode", &["title", "sentence", "lower", "upper"]), c("scope", SCOPES), WHEN];
const INSERT: &[Spec] =
    &[f("text", Kind::Template), c("position", &["end", "start"]), f("index", Kind::Number), c("scope", SCOPES), WHEN];
const REMOVE: &[Spec] = &[
    f("first", Kind::Number),
    f("last", Kind::Number),
    f("from", Kind::Number),
    f("count", Kind::Number),
    f("bracketed", Kind::Switch),
    f("classes", Kind::Text),
    f("trim", Kind::Switch),
    f("trim_chars", Kind::Text),
    f("collapse_spaces", Kind::Switch),
    c("scope", SCOPES),
    WHEN,
];
const EXTENSION: &[Spec] = &[f("set", Kind::Text), c("case", &["keep", "lower", "upper"]), f("map", Kind::Text), WHEN];
const SANITIZE: &[Spec] =
    &[c("target", &["portable", "current_os"]), f("replacement", Kind::Text), f("ascii", Kind::Switch), WHEN];
const CLEAN: &[Spec] = &[
    f("square", Kind::Switch),
    f("curly", Kind::Switch),
    f("round", Kind::Switch),
    f("separators", Kind::Text),
    c("scope", SCOPES),
    WHEN,
];
const CLEAR: &[Spec] = &[WHEN];

pub fn specs(kind: &str) -> &'static [Spec] {
    match kind {
        "template" => TEMPLATE,
        "replace" => REPLACE,
        "case" => CASE,
        "insert" => INSERT,
        "remove" => REMOVE,
        "extension" => EXTENSION,
        "sanitize" => SANITIZE,
        "clean" => CLEAN,
        "clear" => CLEAR,
        _ => &[],
    }
}

/// Defaults that differ from "absent" (switches whose serde default is true).
fn default_true(key: &str) -> bool {
    matches!(key, "case_sensitive" | "enabled" | "square" | "curly")
}

pub fn kind_of(step: &StepConfig) -> &'static str {
    match step {
        StepConfig::Template(_) => "template",
        StepConfig::Replace(_) => "replace",
        StepConfig::Case(_) => "case",
        StepConfig::Insert(_) => "insert",
        StepConfig::Remove(_) => "remove",
        StepConfig::Extension(_) => "extension",
        StepConfig::Sanitize(_) => "sanitize",
        StepConfig::Clean(_) => "clean",
        StepConfig::Clear(_) => "clear",
        StepConfig::Unknown => "unknown",
    }
}

fn table(step: &StepConfig) -> toml::Table {
    match toml::Value::try_from(step) {
        Ok(toml::Value::Table(t)) => t,
        _ => toml::Table::new(),
    }
}

/// One field as shown in the editor.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldView {
    pub key: &'static str,
    pub kind: Kind,
    pub value: String,
    pub checked: bool,
    pub choices: &'static [&'static str],
    pub current: usize,
    pub spans: Vec<(String, i32)>,
    pub error: String,
}

/// Literal (0), expression (1) and error (2) spans of a template, using the
/// engine's parser.
pub fn spans(pattern: &str) -> Vec<(String, i32)> {
    let mut out = Vec::new();
    let mut push = |text: &str, kind: i32| {
        if !text.is_empty() {
            out.push((text.to_owned(), kind));
        }
    };
    match Template::parse(pattern) {
        Ok(t) => {
            let mut pos = 0;
            for part in &t.parts {
                if let Part::Expr(e) = part {
                    push(&pattern[pos..e.span.start], 0);
                    push(&pattern[e.span.clone()], 1);
                    pos = e.span.end;
                }
            }
            push(&pattern[pos..], 0);
        }
        Err(e) => {
            let (a, b) = (e.span.start.min(pattern.len()), e.span.end.min(pattern.len()));
            let (a, b) = (floor_boundary(pattern, a), floor_boundary(pattern, b));
            push(&pattern[..a], 0);
            push(&pattern[a..b], 2);
            push(&pattern[b..], 0);
        }
    }
    out
}

/// Spans of a condition: all literal, or the error range marked.
pub fn cond_spans(src: &str) -> Vec<(String, i32)> {
    if src.trim().is_empty() {
        return Vec::new();
    }
    match Condition::parse(src) {
        Ok(_) => vec![(src.to_owned(), 1)],
        Err(e) => {
            let (mut a, b) =
                (floor_boundary(src, e.span.start.min(src.len())), floor_boundary(src, e.span.end.min(src.len())));
            // An error at the very end (something missing) marks the last character.
            if a >= src.len() {
                a = src.char_indices().next_back().map_or(0, |(i, _)| i);
            }
            let b = if b <= a { src.len() } else { b };
            [(src[..a].to_owned(), 0), (src[a..b].to_owned(), 2), (src[b..].to_owned(), 0)]
                .into_iter()
                .filter(|(t, _)| !t.is_empty())
                .collect()
        }
    }
}

/// "jpeg=jpg, tif=tiff" ⇄ the extension step's map.
fn map_text(v: Option<&toml::Value>) -> String {
    match v {
        Some(toml::Value::Table(t)) => {
            t.iter().map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or_default())).collect::<Vec<_>>().join(", ")
        }
        _ => String::new(),
    }
}

fn parse_map(s: &str) -> Result<toml::Table, String> {
    let mut t = toml::Table::new();
    for pair in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (a, b) = pair.split_once('=').ok_or_else(|| format!("\"{pair}\": write from=to"))?;
        let (a, b) = (a.trim().trim_start_matches('.'), b.trim().trim_start_matches('.'));
        if a.is_empty() {
            return Err(format!("\"{pair}\": write from=to"));
        }
        t.insert(a.to_owned(), toml::Value::String(b.to_owned()));
    }
    Ok(t)
}

/// "digits, punctuation" ⇄ a list of strings.
fn list_text(v: Option<&toml::Value>) -> String {
    match v {
        Some(toml::Value::Array(a)) => a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", "),
        _ => String::new(),
    }
}

fn floor_boundary(s: &str, mut i: usize) -> usize {
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn check_ctx_parts(recipe: &Recipe) -> (Vec<String>, Vec<Option<String>>) {
    let params = recipe.params.iter().map(|p| p.id.clone()).collect();
    let mut counters: Vec<Option<String>> = recipe.counters.iter().map(|c| c.name.clone()).collect();
    if !counters.contains(&None) {
        counters.push(None);
    }
    (params, counters)
}

pub fn fields(recipe: &Recipe, index: usize) -> Vec<FieldView> {
    let Some(step) = recipe.steps.get(index) else { return Vec::new() };
    let t = table(step);
    let (params, counters) = check_ctx_parts(recipe);
    let tables: Vec<String> = recipe.lookups.iter().map(|l| l.name.clone()).collect();
    let ctx = CheckCtx { params: &params, counters: &counters, tables: &tables };
    let issues = step.as_step().map(|s| s.check(&ctx)).unwrap_or_default();
    specs(kind_of(step))
        .iter()
        .map(|spec| {
            let raw = t.get(spec.key);
            let value = match raw {
                _ if spec.key == "map" => map_text(raw),
                _ if spec.key == "classes" => list_text(raw),
                Some(toml::Value::String(s)) => s.clone(),
                Some(toml::Value::Integer(i)) => i.to_string(),
                Some(other) if spec.kind != Kind::Switch => other.to_string(),
                _ => String::new(),
            };
            let checked = match raw {
                Some(toml::Value::Boolean(b)) => *b,
                _ => default_true(spec.key),
            };
            let current = spec.choices.iter().position(|c| *c == value).unwrap_or(0);
            let error =
                issues.iter().filter(|i| i.field == spec.key).map(|i| i.message.clone()).collect::<Vec<_>>().join("; ");
            let spans = match spec.kind {
                Kind::Template => spans(&value),
                Kind::Condition => cond_spans(&value),
                _ => Vec::new(),
            };
            let error = if spec.kind == Kind::Template && error.is_empty() {
                check_template(spec.key, &value, &ctx).into_iter().map(|i| i.message).collect::<Vec<_>>().join("; ")
            } else if spec.kind == Kind::Condition && !value.trim().is_empty() {
                check_condition(spec.key, &value, &ctx, CondPlace::Step)
                    .into_iter()
                    .map(|i| i.message)
                    .collect::<Vec<_>>()
                    .join("; ")
            } else {
                error
            };
            FieldView { key: spec.key, kind: spec.kind, value, checked, choices: spec.choices, current, spans, error }
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    Text(String),
    Switch(bool),
    Choice(usize),
}

/// Applies an edit to step `index`. Returns an error message for values the
/// step cannot take (the step stays unchanged).
pub fn apply(recipe: &mut Recipe, index: usize, key: &str, edit: Edit) -> Result<(), String> {
    let Some(step) = recipe.steps.get(index) else { return Err("no such step".into()) };
    let kind = kind_of(step);
    let Some(spec) = specs(kind).iter().find(|s| s.key == key) else { return Err(format!("unknown field {key}")) };
    let mut t = table(step);
    match (spec.kind, edit) {
        (Kind::Switch, Edit::Switch(b)) => {
            t.insert(key.into(), toml::Value::Boolean(b));
        }
        (Kind::Choice, Edit::Choice(i)) => {
            let v = spec.choices.get(i).ok_or("invalid choice")?;
            if *v == "keep" {
                t.remove(key);
            } else {
                t.insert(key.into(), toml::Value::String((*v).to_owned()));
            }
        }
        (Kind::Number, Edit::Text(s)) => {
            let s = s.trim();
            if s.is_empty() {
                t.remove(key);
            } else {
                let n: i64 = s.parse().map_err(|_| "not a whole number".to_owned())?;
                t.insert(key.into(), toml::Value::Integer(n));
            }
        }
        (Kind::Text, Edit::Text(s)) if key == "set" && s.is_empty() => {
            t.remove(key);
        }
        (Kind::Text, Edit::Text(s)) if key == "map" => {
            t.insert(key.into(), toml::Value::Table(parse_map(&s)?));
        }
        (Kind::Text, Edit::Text(s)) if key == "classes" => {
            let items: Vec<toml::Value> = s
                .split(',')
                .map(|c| c.trim().to_lowercase().replace([' ', '-'], "_"))
                .filter(|c| !c.is_empty())
                .map(toml::Value::String)
                .collect();
            t.insert(key.into(), toml::Value::Array(items));
        }
        (Kind::Condition, Edit::Text(s)) => {
            if s.trim().is_empty() {
                t.remove(key);
            } else {
                t.insert(key.into(), toml::Value::String(s));
            }
        }
        (Kind::Text | Kind::Template, Edit::Text(s)) => {
            t.insert(key.into(), toml::Value::String(s));
        }
        _ => return Err("wrong kind of value".into()),
    }
    let new: StepConfig = toml::Value::Table(t).try_into().map_err(|e: toml::de::Error| e.message().to_owned())?;
    recipe.steps[index] = new;
    Ok(())
}

/// Moves step `from` into gap `slot` (0 = before the first step, `len` =
/// after the last) and returns where it ends up, or `None` when nothing moves.
pub fn move_to<T>(items: &mut Vec<T>, from: usize, slot: usize) -> Option<usize> {
    if from >= items.len() || slot > items.len() || slot == from || slot == from + 1 {
        return None;
    }
    let item = items.remove(from);
    let to = if slot > from { slot - 1 } else { slot };
    items.insert(to, item);
    Some(to)
}

/// Where a selected index goes when the step at `from` moves to `to`.
pub fn follow_move(selected: i32, from: usize, to: usize) -> i32 {
    let Ok(s) = usize::try_from(selected) else { return selected };
    let s = if s == from {
        to
    } else if from < s && s <= to {
        s - 1
    } else if to <= s && s < from {
        s + 1
    } else {
        s
    };
    i32::try_from(s).unwrap_or(-1)
}

pub fn set_enabled(recipe: &mut Recipe, index: usize, enabled: bool) {
    let Some(step) = recipe.steps.get(index) else { return };
    let mut t = table(step);
    t.insert("enabled".into(), toml::Value::Boolean(enabled));
    if let Ok(s) = toml::Value::Table(t).try_into() {
        recipe.steps[index] = s;
    }
}

/// A new step of `kind` with useful defaults.
pub fn new_step(kind: &str) -> Option<StepConfig> {
    let body = match kind {
        "template" => "pattern = \"{stem}\"",
        "replace" => "find = \"\"\nreplace = \"\"",
        "case" => "mode = \"title\"",
        "insert" => "text = \"\"\nposition = \"end\"",
        "remove" => "trim = true\ncollapse_spaces = true",
        "extension" => "case = \"lower\"",
        "sanitize" => "target = \"portable\"",
        "clean" => "square = true\ncurly = true\nseparators = \"_\"",
        "clear" => "",
        _ => return None,
    };
    toml::from_str(&format!("type = \"{kind}\"\n{body}")).ok()
}

/// Steps added by a quick action.
pub fn quick_action(id: &str) -> Vec<StepConfig> {
    let parse = |s: &str| toml::from_str::<StepConfig>(s).ok();
    let steps: Vec<Option<StepConfig>> = match id {
        "number" => vec![parse("type = \"template\"\npattern = \"{n:auto} - {stem}\"")],
        "replace" => vec![parse("type = \"replace\"\nfind = \"_\"\nreplace = \" \"")],
        "case" => vec![parse("type = \"case\"\nmode = \"title\"")],
        "date" => vec![parse("type = \"template\"\npattern = \"{modified:%Y-%m-%d} {stem}\"")],
        "photos" => vec![parse(
            "type = \"template\"\nscope = \"path\"\npattern = \"{media.date ?? modified:%Y}/{media.date ?? modified:%Y-%m-%d}/{stem}\"",
        )],
        "music" => vec![parse(
            "type = \"template\"\nscope = \"path\"\npattern = \"{audio.albumartist ?? audio.artist ?? 'Unknown Artist'}/{audio.album ?? 'Unknown Album'}/{audio.track ?? n:02} {audio.title ?? stem}\"",
        )],
        "clean" => vec![
            parse("type = \"clean\"\nround = true\nseparators = \"_\""),
            parse("type = \"sanitize\"\nascii = true"),
        ],
        "hash" => vec![parse("type = \"insert\"\ntext = \" [{hash.crc32}]\"\nposition = \"end\"")],
        _ => Vec::new(),
    };
    steps.into_iter().flatten().collect()
}

/// Whether a quick action also turns on companion groups (RAW + JPG + XMP).
pub fn quick_action_companions(id: &str) -> bool {
    id == "photos"
}

/// One-line summary of a step for its card. `label` translates choice values.
pub fn summary(step: &StepConfig, label: &dyn Fn(&str) -> String) -> String {
    let q = |s: &str| format!("“{s}”");
    match step {
        StepConfig::Template(s) => s.pattern.clone(),
        StepConfig::Replace(s) => format!("{} → {}{}", q(&s.find), q(&s.replace), if s.regex { "  (.*)" } else { "" }),
        StepConfig::Case(s) => label(match s.mode {
            edict_engine::steps::CaseMode::Lower => "lower",
            edict_engine::steps::CaseMode::Upper => "upper",
            edict_engine::steps::CaseMode::Title => "title",
            edict_engine::steps::CaseMode::Sentence => "sentence",
        }),
        StepConfig::Insert(s) => match s.index {
            Some(i) => format!("+ {} @ {i}", q(&s.text)),
            None => format!(
                "+ {} · {}",
                q(&s.text),
                label(if s.position == edict_engine::steps::Position::Start { "start" } else { "end" })
            ),
        },
        StepConfig::Remove(s) => {
            let mut parts = Vec::new();
            if s.first > 0 {
                parts.push(format!("−{}…", s.first));
            }
            if s.last > 0 {
                parts.push(format!("…−{}", s.last));
            }
            if s.from.is_some() && s.count > 0 {
                parts.push(format!("−{}@{}", s.count, s.from.unwrap_or(0)));
            }
            if s.bracketed {
                parts.push("( ) [ ]".into());
            }
            if s.trim || s.collapse_spaces {
                parts.push("␣".into());
            }
            parts.join(" · ")
        }
        StepConfig::Extension(s) => {
            let mut parts: Vec<String> = s.map.iter().map(|(a, b)| format!(".{a} → .{b}")).collect();
            if let Some(set) = &s.set {
                parts.push(if set.is_empty() { "−.ext".into() } else { format!(".{set}") });
            }
            if let Some(c) = s.case {
                parts.push(label(match c {
                    edict_engine::steps::ExtCase::Lower => "lower",
                    edict_engine::steps::ExtCase::Upper => "upper",
                }));
            }
            parts.join(" · ")
        }
        StepConfig::Sanitize(s) => {
            label(if s.target == edict_engine::names::NameRules::Portable { "portable" } else { "current_os" })
        }
        StepConfig::Clean(s) => {
            let mut parts = Vec::new();
            if s.square {
                parts.push("[ ]");
            }
            if s.curly {
                parts.push("{ }");
            }
            if s.round {
                parts.push("( )");
            }
            let mut out = parts.join(" ");
            if !s.separators.is_empty() {
                if !out.is_empty() {
                    out.push_str(" · ");
                }
                out.push_str(&format!("{} → ␣", s.separators));
            }
            out
        }
        // The title says it all ("Clear name").
        StepConfig::Clear(_) => String::new(),
        StepConfig::Unknown => String::new(),
    }
}

const ORDER_KEYS: &[&str] = &["added", "name", "modified", "created", "size"];

/// Recipe-wide options shown above the steps: default counter, order, file filter.
pub fn options(recipe: &Recipe) -> Vec<FieldView> {
    use edict_engine::counter::Pad;
    let def = recipe.counters.iter().find(|c| c.name.is_none()).cloned().unwrap_or_default();
    let (by, desc) = match recipe.order.by.first() {
        Some(k) => (k.trim_start_matches('-').to_owned(), k.starts_with('-')),
        None => ("added".to_owned(), false),
    };
    let view =
        |key: &'static str, kind: Kind, value: String, checked: bool, choices: &'static [&'static str]| FieldView {
            key,
            kind,
            current: choices.iter().position(|c| *c == value).unwrap_or(0),
            value,
            checked,
            choices,
            spans: Vec::new(),
            error: String::new(),
        };
    vec![
        view("counter.start", Kind::Number, def.start.to_string(), false, &[]),
        view("counter.step", Kind::Number, def.step.to_string(), false, &[]),
        view(
            "counter.pad",
            Kind::Number,
            match def.pad {
                Pad::None => String::new(),
                Pad::Auto => "0".into(),
                Pad::Width(w) => w.to_string(),
            },
            false,
            &[],
        ),
        view("counter.reset_on", Kind::Choice, def.reset_on.clone(), false, &["batch", "folder"]),
        view("order.by", Kind::Choice, by, false, ORDER_KEYS),
        view("order.desc", Kind::Switch, String::new(), desc, &[]),
        view("filter.extensions", Kind::Text, recipe.filter.extensions.join(", "), false, &[]),
        {
            let w = recipe.filter.when.clone().unwrap_or_default();
            let (params, counters) = check_ctx_parts(recipe);
            let tables: Vec<String> = recipe.lookups.iter().map(|l| l.name.clone()).collect();
            let ctx = CheckCtx { params: &params, counters: &counters, tables: &tables };
            let error = if w.trim().is_empty() {
                String::new()
            } else {
                check_condition("when", &w, &ctx, CondPlace::Filter)
                    .into_iter()
                    .map(|i| i.message)
                    .collect::<Vec<_>>()
                    .join("; ")
            };
            FieldView { spans: cond_spans(&w), error, ..view("filter.when", Kind::Condition, w, false, &[]) }
        },
        view(
            "companions.enabled",
            Kind::Switch,
            String::new(),
            recipe.companions.as_ref().is_some_and(|c| c.enabled),
            &[],
        ),
        view("output.mode", Kind::Choice, output_mode(recipe).to_owned(), false, OUTPUT_MODES),
        view(
            "output.to",
            Kind::Folder,
            recipe.output.as_ref().and_then(|o| o.to.clone()).unwrap_or_default(),
            false,
            &[],
        ),
        view("output.verify", Kind::Switch, String::new(), recipe.output.as_ref().is_some_and(|o| o.verify), &[]),
        view("lookup.map", Kind::Text, lookup_text(recipe), false, &[]),
    ]
}

const OUTPUT_MODES: &[&str] = &["rename", "move", "copy"];

fn output_mode(recipe: &Recipe) -> &'static str {
    use edict_engine::recipe::OutputMode;
    match recipe.output.as_ref().map(|o| o.mode) {
        Some(OutputMode::Move) => "move",
        Some(OutputMode::Copy) => "copy",
        _ => "rename",
    }
}

/// The inline lookup table named "map": "from = to; from = to".
fn lookup_text(recipe: &Recipe) -> String {
    recipe
        .lookups
        .iter()
        .find(|l| l.name == "map")
        .map(|l| l.entries.iter().map(|(k, v)| format!("{k} = {v}")).collect::<Vec<_>>().join("; "))
        .unwrap_or_default()
}

pub fn apply_option(recipe: &mut Recipe, key: &str, edit: Edit) -> Result<(), String> {
    use edict_engine::counter::{CounterDef, Pad};
    let counter = |r: &mut Recipe| -> usize {
        match r.counters.iter().position(|c| c.name.is_none()) {
            Some(i) => i,
            None => {
                r.counters.push(CounterDef::default());
                r.counters.len() - 1
            }
        }
    };
    let number = |s: &str| -> Result<Option<i64>, String> {
        let s = s.trim();
        if s.is_empty() { Ok(None) } else { s.parse().map(Some).map_err(|_| "not a whole number".to_owned()) }
    };
    match (key, edit) {
        ("counter.start", Edit::Text(s)) => {
            let v = number(&s)?.unwrap_or(1);
            let i = counter(recipe);
            recipe.counters[i].start = v;
        }
        ("counter.step", Edit::Text(s)) => {
            let v = number(&s)?.unwrap_or(1);
            if v == 0 {
                return Err("must not be 0".into());
            }
            let i = counter(recipe);
            recipe.counters[i].step = v;
        }
        ("counter.pad", Edit::Text(s)) => {
            let pad = match number(&s)? {
                None => Pad::None,
                Some(0) => Pad::Auto,
                Some(n) if (1..=64).contains(&n) => Pad::Width(n as usize),
                Some(_) => return Err("between 0 and 64".into()),
            };
            let i = counter(recipe);
            recipe.counters[i].pad = pad;
        }
        ("counter.reset_on", Edit::Choice(c)) => {
            let v = ["batch", "folder"].get(c).ok_or("invalid choice")?;
            let i = counter(recipe);
            recipe.counters[i].reset_on = (*v).to_owned();
        }
        ("order.by", Edit::Choice(c)) => {
            let k = ORDER_KEYS.get(c).ok_or("invalid choice")?;
            let desc = recipe.order.by.first().is_some_and(|k| k.starts_with('-'));
            recipe.order.by =
                if *k == "added" { Vec::new() } else { vec![format!("{}{k}", if desc { "-" } else { "" })] };
        }
        ("order.desc", Edit::Switch(d)) => {
            if let Some(k) = recipe.order.by.first_mut() {
                let base = k.trim_start_matches('-').to_owned();
                *k = if d { format!("-{base}") } else { base };
            }
        }
        ("filter.extensions", Edit::Text(s)) => {
            recipe.filter.extensions =
                s.split(',').map(|e| e.trim().trim_start_matches('.').to_owned()).filter(|e| !e.is_empty()).collect();
        }
        ("filter.when", Edit::Text(s)) => {
            recipe.filter.when = (!s.trim().is_empty()).then_some(s);
        }
        ("companions.enabled", Edit::Switch(on)) => {
            recipe.companions = on.then(Default::default);
        }
        ("output.mode", Edit::Choice(c)) => {
            use edict_engine::recipe::{Output, OutputMode};
            let mode =
                [OutputMode::Rename, OutputMode::Move, OutputMode::Copy].get(c).copied().ok_or("invalid choice")?;
            let out = recipe.output.get_or_insert_with(Output::default);
            out.mode = mode;
            if mode == OutputMode::Rename && out.to.is_none() && !out.verify {
                recipe.output = None;
            }
        }
        ("output.to", Edit::Text(s)) => {
            let out = recipe.output.get_or_insert_with(Default::default);
            out.to = (!s.trim().is_empty()).then(|| s.trim().to_owned());
        }
        ("output.verify", Edit::Switch(v)) => {
            recipe.output.get_or_insert_with(Default::default).verify = v;
        }
        ("lookup.map", Edit::Text(s)) => {
            let mut entries = std::collections::BTreeMap::new();
            for pair in s.split(';').map(str::trim).filter(|p| !p.is_empty()) {
                let (a, b) = pair.split_once('=').ok_or_else(|| format!("\"{pair}\": write from = to"))?;
                entries.insert(a.trim().to_owned(), b.trim().to_owned());
            }
            match recipe.lookups.iter_mut().find(|l| l.name == "map") {
                Some(l) => l.entries = entries,
                None if !entries.is_empty() => recipe.lookups.push(edict_engine::lookup::LookupDef {
                    name: "map".into(),
                    entries,
                    ..Default::default()
                }),
                None => {}
            }
            recipe.lookups.retain(|l| l.name != "map" || !l.entries.is_empty() || l.file.is_some());
        }
        _ => return Err(format!("unknown option {key}")),
    }
    Ok(())
}

/// Appends `{token}` to a template field of step `index`.
pub fn insert_token(recipe: &mut Recipe, index: usize, key: &str, token: &str) -> Result<(), String> {
    let current = fields(recipe, index).into_iter().find(|f| f.key == key).map(|f| f.value).unwrap_or_default();
    apply(recipe, index, key, Edit::Text(format!("{current}{{{token}}}")))
}

#[cfg(test)]
mod tests {
    use edict_engine::recipe::parse;

    use super::*;

    fn recipe(steps: &str) -> Recipe {
        parse(&format!("schema = 1\nname = \"x\"\n{steps}")).unwrap().recipe
    }

    #[test]
    fn edits_round_trip_through_toml() {
        let mut r = recipe("[[step]]\ntype = \"replace\"\nfind = \"a\"\n");
        apply(&mut r, 0, "replace", Edit::Text("b".into())).unwrap();
        apply(&mut r, 0, "regex", Edit::Switch(true)).unwrap();
        apply(&mut r, 0, "occurrence", Edit::Text("2".into())).unwrap();
        apply(&mut r, 0, "scope", Edit::Choice(1)).unwrap();
        let f = fields(&r, 0);
        let get = |k: &str| f.iter().find(|x| x.key == k).unwrap().clone();
        assert_eq!(get("replace").value, "b");
        assert!(get("regex").checked);
        assert!(get("case_sensitive").checked, "default true is shown as on");
        assert_eq!(get("occurrence").value, "2");
        assert_eq!(get("scope").current, 1);
        apply(&mut r, 0, "occurrence", Edit::Text(String::new())).unwrap();
        assert_eq!(fields(&r, 0).iter().find(|x| x.key == "occurrence").unwrap().value, "");
        assert!(apply(&mut r, 0, "occurrence", Edit::Text("x".into())).is_err());
    }

    #[test]
    fn invalid_values_are_rejected_and_reported() {
        let mut r = recipe("[[step]]\ntype = \"remove\"\n");
        assert!(apply(&mut r, 0, "first", Edit::Text("-3".into())).is_err(), "usize field rejects negatives");
        let mut r = recipe("[[step]]\ntype = \"replace\"\nfind = \"(\"\nregex = true\n");
        let f = fields(&r, 0);
        assert!(!f.iter().find(|x| x.key == "find").unwrap().error.is_empty());
        apply(&mut r, 0, "regex", Edit::Switch(false)).unwrap();
        assert!(fields(&r, 0).iter().find(|x| x.key == "find").unwrap().error.is_empty());
    }

    #[test]
    fn conditions_maps_and_classes() {
        let mut r = recipe("[[step]]\ntype = \"extension\"\n");
        apply(&mut r, 0, "when", Edit::Text("ext ==".into())).unwrap();
        let f = fields(&r, 0);
        let when = f.iter().find(|x| x.key == "when").unwrap();
        assert!(!when.error.is_empty() && when.spans.iter().any(|s| s.1 == 2), "{when:?}");
        apply(&mut r, 0, "when", Edit::Text("n > 1".into())).unwrap();
        assert!(fields(&r, 0).iter().find(|x| x.key == "when").unwrap().error.is_empty());
        apply(&mut r, 0, "when", Edit::Text("  ".into())).unwrap();
        assert!(r.steps[0].when().is_none(), "empty removes the condition");
        apply(&mut r, 0, "map", Edit::Text("jpeg=jpg, .tiff = tif".into())).unwrap();
        assert_eq!(fields(&r, 0).iter().find(|x| x.key == "map").unwrap().value, "jpeg=jpg, tiff=tif");
        assert!(apply(&mut r, 0, "map", Edit::Text("nope".into())).is_err());
        let mut r = recipe("[[step]]\ntype = \"remove\"\n");
        apply(&mut r, 0, "classes", Edit::Text("Digits, non-ascii".into())).unwrap();
        assert_eq!(fields(&r, 0).iter().find(|x| x.key == "classes").unwrap().value, "digits, non_ascii");
        assert!(apply(&mut r, 0, "classes", Edit::Text("vowels".into())).is_err());
    }

    #[test]
    fn output_companion_and_lookup_options() {
        let mut r = recipe("");
        apply_option(&mut r, "output.mode", Edit::Choice(2)).unwrap();
        apply_option(&mut r, "output.to", Edit::Text("/backup".into())).unwrap();
        apply_option(&mut r, "output.verify", Edit::Switch(true)).unwrap();
        apply_option(&mut r, "companions.enabled", Edit::Switch(true)).unwrap();
        apply_option(&mut r, "lookup.map", Edit::Text("a = b; c=d".into())).unwrap();
        apply_option(&mut r, "filter.when", Edit::Text("n > 1".into())).unwrap();
        let o = options(&r);
        let get = |k: &str| o.iter().find(|f| f.key == k).unwrap().clone();
        assert_eq!(get("output.mode").current, 2);
        assert_eq!(get("output.to").value, "/backup");
        assert!(get("output.verify").checked && get("companions.enabled").checked);
        assert_eq!(get("lookup.map").value, "a = b; c = d");
        assert!(get("filter.when").error.contains("counters"), "{:?}", get("filter.when"));
        let text = edict_engine::recipe::save("", &r).unwrap();
        let back = parse(&text).unwrap().recipe;
        assert_eq!(back.output.unwrap().to.as_deref(), Some("/backup"));
        assert!(back.companions.is_some());
        assert_eq!(back.lookups[0].entries.len(), 2);
        apply_option(&mut r, "lookup.map", Edit::Text(String::new())).unwrap();
        assert!(r.lookups.is_empty());
    }

    #[test]
    fn template_fields_get_spans_and_errors() {
        let r = recipe("[[step]]\ntype = \"template\"\npattern = \"{stem} - {artst}\"\n");
        let f = &fields(&r, 0)[0];
        assert_eq!(f.spans, vec![("{stem}".into(), 1), (" - ".into(), 0), ("{artst}".into(), 1)]);
        assert!(f.error.contains("artst"), "{}", f.error);
        assert_eq!(spans("a{b"), vec![("a".into(), 0), ("{b".into(), 2)]);
    }

    #[test]
    fn options_edit_counter_order_and_filter() {
        let mut r = recipe("");
        apply_option(&mut r, "counter.start", Edit::Text("10".into())).unwrap();
        apply_option(&mut r, "counter.pad", Edit::Text("0".into())).unwrap();
        apply_option(&mut r, "order.by", Edit::Choice(2)).unwrap();
        apply_option(&mut r, "order.desc", Edit::Switch(true)).unwrap();
        apply_option(&mut r, "filter.extensions", Edit::Text(" .JPG, png ,".into())).unwrap();
        assert_eq!(r.counters.len(), 1);
        assert_eq!(r.counters[0].start, 10);
        assert_eq!(r.order.by, vec!["-modified"]);
        assert_eq!(r.filter.extensions, vec!["JPG", "png"]);
        let o = options(&r);
        assert_eq!(o.iter().find(|f| f.key == "counter.pad").unwrap().value, "0");
        assert!(o.iter().find(|f| f.key == "order.desc").unwrap().checked);
        assert!(apply_option(&mut r, "counter.step", Edit::Text("0".into())).is_err());
        // The recipe still loads and runs after a save round trip.
        let text = edict_engine::recipe::save("", &r).unwrap();
        assert!(parse(&text).unwrap().runnable());
    }

    #[test]
    fn tokens_are_appended() {
        let mut r = recipe("[[step]]\ntype = \"template\"\npattern = \"{stem} \"\n");
        insert_token(&mut r, 0, "pattern", "modified").unwrap();
        assert_eq!(fields(&r, 0)[0].value, "{stem} {modified}");
    }

    #[test]
    fn drag_and_drop_moves() {
        let mut v = vec!['a', 'b', 'c', 'd'];
        assert_eq!(move_to(&mut v, 0, 3), Some(2));
        assert_eq!(v, ['b', 'c', 'a', 'd']);
        assert_eq!(move_to(&mut v, 3, 0), Some(0));
        assert_eq!(v, ['d', 'b', 'c', 'a']);
        assert_eq!(move_to(&mut v, 1, 4), Some(3));
        assert_eq!(v, ['d', 'c', 'a', 'b']);
        // Dropping into the gaps right next to it changes nothing.
        assert_eq!(move_to(&mut v, 1, 1), None);
        assert_eq!(move_to(&mut v, 1, 2), None);
        assert_eq!(move_to(&mut v, 9, 0), None);
        assert_eq!(move_to(&mut v, 0, 9), None);

        // The selection stays on the same step.
        assert_eq!(follow_move(0, 0, 2), 2);
        assert_eq!(follow_move(1, 0, 2), 0);
        assert_eq!(follow_move(2, 0, 2), 1);
        assert_eq!(follow_move(3, 0, 2), 3);
        assert_eq!(follow_move(0, 3, 0), 1);
        assert_eq!(follow_move(-1, 3, 0), -1);
    }

    #[test]
    fn new_steps_and_quick_actions_are_valid() {
        for k in ["template", "replace", "case", "insert", "remove", "clean", "clear", "extension", "sanitize"] {
            assert!(new_step(k).is_some(), "{k}");
        }
        for q in ["number", "replace", "case", "date", "photos", "music", "clean", "hash"] {
            let steps = quick_action(q);
            assert!(!steps.is_empty(), "{q}");
            let mut r = recipe("");
            r.steps = steps;
            let text = edict_engine::recipe::save("", &r).unwrap();
            let l = parse(&text).unwrap();
            assert!(l.runnable(), "{q}: {:?}", l.issues);
        }
        let mut r = recipe("");
        r.steps.push(new_step("extension").unwrap());
        apply(&mut r, 0, "case", Edit::Choice(0)).unwrap();
        assert_eq!(fields(&r, 0)[1].current, 0);
        set_enabled(&mut r, 0, false);
        assert!(!r.steps[0].enabled());
    }
}
