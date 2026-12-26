//! The settings of a step as editor fields, made from the engine's
//! description of the step type.

use edict_engine::recipe::Recipe;
use edict_engine::steps::{COMMON_FIELDS, DATE_FORMATS, Field, FieldKind, StepType, check_condition};

use super::form::{FieldView, Kind, cond_spans, place_in, spans};
use super::{Edit, insert_place, table, with_check_ctx};
use crate::messages::{Code, Notice};

/// The last entry of a date format's menu. It reveals a text field, which
/// edits the same setting as the menu.
const CUSTOM: &str = "custom";
const CUSTOM_FORMAT: &str = "custom_format";
/// The menu entry that leaves a setting out.
const KEEP: &str = "keep";

/// The settings shown for a step of this type.
fn edited(kind: &StepType) -> impl Iterator<Item = &'static Field> + use<> {
    kind.fields.iter().chain(COMMON_FIELDS.iter().filter(|f| f.key == "when"))
}

/// Whether a step can go without this setting, and has no default for it.
fn is_optional(kind: &StepType, field: &Field) -> bool {
    !field.required && !kind.defaults().contains_key(field.key)
}

/// How a setting is edited, and the entries of its menu.
fn editor(kind: &StepType, field: &Field) -> (Kind, Vec<&'static str>) {
    let mut choices = field.choices.to_vec();
    let control = match field.kind {
        FieldKind::List | FieldKind::Map => return (Kind::Text, Vec::new()),
        FieldKind::DateFormat => {
            choices.push(CUSTOM);
            Kind::Choice
        }
        _ if !choices.is_empty() => {
            if is_optional(kind, field) {
                choices.insert(0, KEEP);
            }
            Kind::Choice
        }
        FieldKind::Text => Kind::Text,
        FieldKind::Template => Kind::Template,
        FieldKind::Condition => Kind::Condition,
        FieldKind::Switch => Kind::Switch,
        FieldKind::Number { .. } | FieldKind::NonZero => Kind::Number,
        FieldKind::Choice => Kind::Choice,
    };
    (control, choices)
}

/// A setting as text: lists as "digits, punctuation", maps as "jpeg=jpg, tif=tiff".
fn text_of(value: &toml::Value) -> String {
    match value {
        toml::Value::String(s) => s.clone(),
        toml::Value::Array(a) => a.iter().map(text_of).collect::<Vec<_>>().join(", "),
        toml::Value::Table(t) => t.iter().map(|(k, v)| format!("{k}={}", text_of(v))).collect::<Vec<_>>().join(", "),
        toml::Value::Boolean(_) => String::new(),
        other => other.to_string(),
    }
}

fn parse_map(s: &str) -> Result<toml::Table, Notice> {
    let mut t = toml::Table::new();
    for pair in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let incomplete = || Notice::new(Code::WritePairs, [pair]);
        let (a, b) = pair.split_once('=').ok_or_else(incomplete)?;
        let (a, b) = (a.trim().trim_start_matches('.'), b.trim().trim_start_matches('.'));
        if a.is_empty() {
            return Err(incomplete());
        }
        t.insert(a.to_owned(), toml::Value::String(b.to_owned()));
    }
    Ok(t)
}

/// The entries of a list, each one of `allowed`.
fn parse_list(s: &str, allowed: &[&str]) -> Result<Vec<String>, Notice> {
    let entries = s.split(',').map(|c| c.trim().to_lowercase().replace([' ', '-'], "_")).filter(|c| !c.is_empty());
    entries
        .map(|c| match allowed.contains(&&*c) {
            true => Ok(c),
            false => Err(Notice::new(Code::NotOneOf, [&c, &allowed.join(", ")])),
        })
        .collect()
}

pub fn fields(recipe: &Recipe, index: usize) -> Vec<FieldView> {
    let Some(step) = recipe.steps.get(index) else { return Vec::new() };
    let (Some(kind), Some(checks)) = (step.step_type(), step.as_step()) else { return Vec::new() };
    let t = table(step);
    let issues = with_check_ctx(recipe, &recipe.parts_before(index), |ctx| {
        let mut issues = checks.check(ctx);
        if let Some(when) = step.when().filter(|w| !w.trim().is_empty()) {
            issues.extend(check_condition("when", when, ctx, step.when_place()));
        }
        issues
    });
    let mut out = Vec::new();
    for field in edited(kind) {
        let raw = t.get(field.key);
        let value = raw.map(text_of).unwrap_or_default();
        let (control, choices) = editor(kind, field);
        let view = FieldView {
            key: field.key,
            kind: control,
            checked: raw.and_then(toml::Value::as_bool).unwrap_or(false),
            current: place_in(&choices, &value),
            spans: match control {
                Kind::Template => spans(&value),
                Kind::Condition => cond_spans(&value),
                _ => Vec::new(),
            },
            errors: issues.iter().filter(|i| i.field == field.key).map(|i| (&i.message).into()).collect(),
            hidden: !field.matters(&t),
            value,
            choices,
        };
        if field.kind == FieldKind::DateFormat {
            out.extend(date_format(view));
        } else {
            out.push(view);
        }
    }
    if kind.name == "insert" {
        insert_place::show(&mut out, &t);
    }
    out
}

/// A date format as a menu and a text field for other formats, where its
/// problems show.
fn date_format(view: FieldView) -> [FieldView; 2] {
    let preset = DATE_FORMATS.contains(&&*view.value);
    let text = FieldView {
        key: CUSTOM_FORMAT,
        kind: Kind::Text,
        choices: Vec::new(),
        current: 0,
        hidden: view.hidden || preset,
        ..view.clone()
    };
    if preset { [view, text] } else { [choose_custom(FieldView { errors: Vec::new(), ..view }), text] }
}

fn choose_custom(menu: FieldView) -> FieldView {
    FieldView { value: CUSTOM.into(), current: place_in(&menu.choices, CUSTOM), ..menu }
}

/// Leaves a date format that was typed in its text field, also when the text
/// is one the list offers ("%Y" on the way to "%Y_%H").
pub fn keep_custom_format(fields: &mut [FieldView], typed: &str) {
    let Some(i) = fields.iter().position(|f| f.key == CUSTOM_FORMAT && f.value == typed) else { return };
    fields[i].hidden = false;
    // The menu is right before its text field.
    fields[i - 1] = choose_custom(fields[i - 1].clone());
}

/// Applies an edit to step `index`. Says why for values the step cannot take
/// (the step stays unchanged).
pub fn apply(recipe: &mut Recipe, index: usize, key: &str, edit: Edit) -> Result<(), Notice> {
    let step = recipe.steps.get_mut(index).ok_or(Code::NotAccepted)?;
    let kind = step.step_type().ok_or(Code::UnknownStep)?;
    if kind.name == "insert" && insert_place::KEYS.contains(&key) {
        let mut t = table(step);
        insert_place::apply(&mut t, key, edit)?;
        *step = t.try_into().map_err(|_: toml::de::Error| Code::NotAccepted)?;
        return Ok(());
    }
    let typed_format = key == CUSTOM_FORMAT;
    let field = edited(kind)
        .find(|f| if typed_format { f.kind == FieldKind::DateFormat } else { f.key == key })
        .ok_or(Code::NotAccepted)?;
    let (control, choices) = if typed_format { (Kind::Text, Vec::new()) } else { editor(kind, field) };
    let mut t = table(step);
    let value: Option<toml::Value> = match (control, edit) {
        (Kind::Switch, Edit::Switch(b)) => Some(b.into()),
        (Kind::Choice, Edit::Choice(i)) => match *choices.get(i).ok_or(Code::NotAccepted)? {
            KEEP => None,
            // Keep a custom format; from a preset start with one to edit.
            CUSTOM => match t.get(field.key) {
                Some(v) if v.as_str().is_some_and(|f| !DATE_FORMATS.contains(&f)) => Some(v.clone()),
                _ => Some("%d %B %Y".into()),
            },
            v => match (field.kind, v.parse::<i64>()) {
                (FieldKind::Number { .. }, Ok(n)) => Some(n.into()),
                _ => Some(v.into()),
            },
        },
        (Kind::Number, Edit::Text(s)) if s.trim().is_empty() => None,
        (Kind::Number, Edit::Text(s)) => Some(s.trim().parse::<i64>().map_err(|_| Code::WholeNumber)?.into()),
        (Kind::Condition, Edit::Text(s)) => (!s.trim().is_empty()).then(|| s.into()),
        (Kind::Text | Kind::Template, Edit::Text(s)) => match field.kind {
            FieldKind::Map => Some(parse_map(&s)?.into()),
            FieldKind::List => Some(parse_list(&s, field.choices)?.into()),
            _ if s.is_empty() && is_optional(kind, field) => None,
            _ => Some(s.into()),
        },
        _ => return Err(Code::NotAccepted.into()),
    };
    let number = value.as_ref().and_then(toml::Value::as_integer);
    match value {
        Some(v) => t.insert(field.key.into(), v),
        None => t.remove(field.key),
    };
    *step = t.try_into().map_err(|_: toml::de::Error| match (field.kind, number) {
        (FieldKind::Number { min, .. }, Some(n)) if n < min => Notice::new(Code::AtLeast, [&min.to_string()]),
        (FieldKind::Number { max, .. }, Some(n)) if n > max => Notice::new(Code::AtMost, [&max.to_string()]),
        _ => Code::NotAccepted.into(),
    })?;
    Ok(())
}

/// Appends `{token}` to a template field of step `index`.
pub fn insert_token(recipe: &mut Recipe, index: usize, key: &str, token: &str) -> Result<(), Notice> {
    let current = fields(recipe, index).into_iter().find(|f| f.key == key).map(|f| f.value).unwrap_or_default();
    apply(recipe, index, key, Edit::Text(format!("{current}{{{token}}}")))
}

#[cfg(test)]
mod tests {
    use super::super::tests::recipe;
    use super::*;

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
    fn template_fields_get_spans_and_errors() {
        let r = recipe("[[step]]\ntype = \"template\"\npattern = \"{stem} - {artst}\"\n");
        let f = &fields(&r, 0)[0];
        assert_eq!(f.spans, vec![("{stem}".into(), 1), (" - ".into(), 0), ("{artst}".into(), 1)]);
        assert_eq!(f.errors, [Notice::new(Code::UnknownToken, ["artst", ""])]);
        assert_eq!(spans("a{b"), vec![("a".into(), 0), ("{b".into(), 2)]);
    }

    #[test]
    fn a_setting_without_text_shows_what_it_says() {
        let mut r = recipe("[[step]]\ntype = \"number\"\nseparator = \"\"\n[[step]]\ntype = \"extension\"\n");
        let get = |r: &Recipe, i: usize, key: &str| fields(r, i).into_iter().find(|f| f.key == key).unwrap();
        let separator = get(&r, 0, "separator");
        assert_eq!(separator.choices[separator.current], "");
        // Without a default, a menu starts with leaving the setting out.
        assert_eq!((get(&r, 1, "case").choices[0], get(&r, 1, "case").current), (KEEP, 0));
        apply(&mut r, 1, "case", Edit::Choice(1)).unwrap();
        assert_eq!(get(&r, 1, "case").value, "lower");
        apply(&mut r, 1, "case", Edit::Choice(0)).unwrap();
        assert_eq!(get(&r, 1, "case").value, "");
    }

    #[test]
    fn invalid_values_are_rejected_and_reported() {
        let mut r = recipe("[[step]]\ntype = \"remove\"\n");
        assert!(apply(&mut r, 0, "first", Edit::Text("-3".into())).is_err(), "usize field rejects negatives");
        let mut r = recipe("[[step]]\ntype = \"replace\"\nfind = \"(\"\nregex = true\n");
        let f = fields(&r, 0);
        assert!(!f.iter().find(|x| x.key == "find").unwrap().errors.is_empty());
        apply(&mut r, 0, "regex", Edit::Switch(false)).unwrap();
        assert!(fields(&r, 0).iter().find(|x| x.key == "find").unwrap().errors.is_empty());
    }

    #[test]
    fn conditions_maps_and_classes() {
        let mut r = recipe("[[step]]\ntype = \"extension\"\n");
        apply(&mut r, 0, "when", Edit::Text("ext ==".into())).unwrap();
        let f = fields(&r, 0);
        let when = f.iter().find(|x| x.key == "when").unwrap();
        assert!(!when.errors.is_empty() && when.spans.iter().any(|s| s.1 == 2), "{when:?}");
        apply(&mut r, 0, "when", Edit::Text("n > 1".into())).unwrap();
        assert!(fields(&r, 0).iter().find(|x| x.key == "when").unwrap().errors.is_empty());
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
    fn tokens_are_appended() {
        let mut r = recipe("[[step]]\ntype = \"template\"\npattern = \"{stem} \"\n");
        insert_token(&mut r, 0, "pattern", "modified").unwrap();
        assert_eq!(fields(&r, 0)[0].value, "{stem} {modified}");
    }

    #[test]
    fn guided_step_editors() {
        let mut r = recipe("[[step]]\ntype = \"date\"\n");
        let keys = |r: &Recipe| fields(r, 0).into_iter().filter(|f| !f.hidden).map(|f| f.key).collect::<Vec<_>>();
        assert!(!keys(&r).contains(&"custom_format"));
        apply(&mut r, 0, "format", Edit::Choice(DATE_FORMATS.len())).unwrap();
        assert!(keys(&r).contains(&"custom_format"));
        apply(&mut r, 0, "custom_format", Edit::Text("%Y_%m".into())).unwrap();
        let f = fields(&r, 0);
        assert_eq!(f.iter().find(|f| f.key == "format").unwrap().value, "custom");
        assert_eq!(f.iter().find(|f| f.key == "custom_format").unwrap().value, "%Y_%m");
        apply(&mut r, 0, "custom_format", Edit::Text("%Y}".into())).unwrap();
        let f = fields(&r, 0);
        assert!(!f.iter().find(|f| f.key == "custom_format").unwrap().errors.is_empty());
        assert!(f.iter().find(|f| f.key == "format").unwrap().errors.is_empty());
        apply(&mut r, 0, "source", Edit::Choice(1)).unwrap();
        assert!(!keys(&r).contains(&"fallback"), "no fallback for the modified date");

        // Number: digits are numbers in the recipe, "auto" stays text.
        let mut r = recipe("[[step]]\ntype = \"number\"\n");
        let digits = fields(&r, 0).into_iter().find(|f| f.key == "digits").unwrap();
        let three = digits.choices.iter().position(|c| *c == "3").unwrap();
        apply(&mut r, 0, "digits", Edit::Choice(three)).unwrap();
        let text = edict_engine::recipe::save("", &r).unwrap();
        assert!(text.contains("digits = 3"), "{text}");
        assert_eq!(fields(&r, 0).iter().find(|f| f.key == "digits").unwrap().value, "3");

        // Info: the fallback text only shows when chosen.
        let mut r = recipe("[[step]]\ntype = \"info\"\n");
        assert!(!keys(&r).contains(&"missing_text"));
        apply(&mut r, 0, "if_missing", Edit::Choice(2)).unwrap();
        assert!(keys(&r).contains(&"missing_text"));

        // Folders: date settings only for date sorting.
        let mut r = recipe("[[step]]\ntype = \"folders\"\nby = \"camera\"\n");
        assert!(!keys(&r).contains(&"source"));
        apply(&mut r, 0, "by", Edit::Choice(0)).unwrap();
        assert!(keys(&r).contains(&"source"));

        // Summaries read well.
        let label = |k: &str, v: &str| format!("{k}:{v}");
        let s = |toml: &str| recipe(toml).steps[0].summary(&label);
        assert_eq!(s("[[step]]\ntype = \"number\"\ndigits = 3\n"), "001, 002, … · position:start");
        assert_eq!(s("[[step]]\ntype = \"date\"\n"), "source:taken · 2024-07-15");
        assert_eq!(s("[[step]]\ntype = \"info\"\nfield = \"album\"\n"), "+ field:album");
        assert_eq!(s("[[step]]\ntype = \"folders\"\n"), "by:year_slash_day");
        assert_eq!(s("[[step]]\ntype = \"pad_numbers\"\ndigits = 3\n"), "1 → 001");
        assert_eq!(
            s("[[step]]\ntype = \"number\"\nstyle = \"roman_upper\"\nstart = 3\n"),
            "III, IV, … · position:start"
        );
    }

    #[test]
    fn insert_token_takes_formats() {
        let mut r = recipe("[[step]]\ntype = \"template\"\npattern = \"{stem} \"\n");
        insert_token(&mut r, 0, "pattern", "modified:%Y-%m-%d").unwrap();
        assert_eq!(fields(&r, 0)[0].value, "{stem} {modified:%Y-%m-%d}");
        assert!(fields(&r, 0)[0].errors.is_empty());
    }
}
