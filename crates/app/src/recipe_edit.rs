//! Step cards and field editors. Every step is edited through its TOML
//! table, so all step types share one code path and the engine's own
//! deserialisation and checks validate the result.

use edict_engine::recipe::Recipe;
use edict_engine::steps::{CheckCtx, StepConfig, check_template};
use edict_engine::template::{Part, Template};

/// How a field is edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text = 0,
    Switch = 1,
    Choice = 2,
    Number = 3,
    Template = 4,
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

const TEMPLATE: &[Spec] = &[f("pattern", Kind::Template), c("scope", SCOPES)];
const REPLACE: &[Spec] = &[
    f("find", Kind::Text),
    f("replace", Kind::Text),
    f("regex", Kind::Switch),
    f("case_sensitive", Kind::Switch),
    f("occurrence", Kind::Number),
    c("scope", SCOPES),
];
const CASE: &[Spec] = &[c("mode", &["title", "sentence", "lower", "upper"]), c("scope", SCOPES)];
const INSERT: &[Spec] =
    &[f("text", Kind::Template), c("position", &["end", "start"]), f("index", Kind::Number), c("scope", SCOPES)];
const REMOVE: &[Spec] = &[
    f("first", Kind::Number),
    f("last", Kind::Number),
    f("from", Kind::Number),
    f("count", Kind::Number),
    f("bracketed", Kind::Switch),
    f("trim", Kind::Switch),
    f("trim_chars", Kind::Text),
    f("collapse_spaces", Kind::Switch),
    c("scope", SCOPES),
];
const EXTENSION: &[Spec] = &[f("set", Kind::Text), c("case", &["keep", "lower", "upper"])];
const SANITIZE: &[Spec] = &[c("target", &["portable", "current_os"]), f("replacement", Kind::Text)];

pub fn specs(kind: &str) -> &'static [Spec] {
    match kind {
        "template" => TEMPLATE,
        "replace" => REPLACE,
        "case" => CASE,
        "insert" => INSERT,
        "remove" => REMOVE,
        "extension" => EXTENSION,
        "sanitize" => SANITIZE,
        _ => &[],
    }
}

/// Defaults that differ from "absent" (switches whose serde default is true).
fn default_true(key: &str) -> bool {
    matches!(key, "case_sensitive" | "enabled")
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
    let ctx = CheckCtx { params: &params, counters: &counters };
    let issues = step.as_step().map(|s| s.check(&ctx)).unwrap_or_default();
    specs(kind_of(step))
        .iter()
        .map(|spec| {
            let raw = t.get(spec.key);
            let value = match raw {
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
            let spans = if spec.kind == Kind::Template { spans(&value) } else { Vec::new() };
            let error = if spec.kind == Kind::Template && error.is_empty() {
                check_template(spec.key, &value, &ctx).into_iter().map(|i| i.message).collect::<Vec<_>>().join("; ")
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
        (Kind::Text | Kind::Template, Edit::Text(s)) => {
            t.insert(key.into(), toml::Value::String(s));
        }
        _ => return Err("wrong kind of value".into()),
    }
    let new: StepConfig = toml::Value::Table(t).try_into().map_err(|e: toml::de::Error| e.message().to_owned())?;
    recipe.steps[index] = new;
    Ok(())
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
        "photos" => {
            vec![parse("type = \"template\"\nscope = \"path\"\npattern = \"{modified:%Y}/{modified:%Y-%m-%d}/{stem}\"")]
        }
        "clean" => vec![
            parse("type = \"remove\"\nbracketed = true\ntrim = true\ntrim_chars = \"-_.\"\ncollapse_spaces = true"),
            parse("type = \"sanitize\""),
        ],
        _ => Vec::new(),
    };
    steps.into_iter().flatten().collect()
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
    ]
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
    fn new_steps_and_quick_actions_are_valid() {
        for k in ["template", "replace", "case", "insert", "remove", "extension", "sanitize"] {
            assert!(new_step(k).is_some(), "{k}");
        }
        for q in ["number", "replace", "case", "date", "photos", "clean"] {
            assert!(!quick_action(q).is_empty(), "{q}");
        }
        let mut r = recipe("");
        r.steps.push(new_step("extension").unwrap());
        apply(&mut r, 0, "case", Edit::Choice(0)).unwrap();
        assert_eq!(fields(&r, 0)[1].current, 0);
        set_enabled(&mut r, 0, false);
        assert!(!r.steps[0].enabled());
    }
}
