//! The recipe-wide settings: counter, order, file filter, output, companions
//! and the lookup table.

use edict_engine::recipe::Recipe;
use edict_engine::steps::{CondPlace, check_condition};

use super::form::{FieldView, Kind, cond_spans, place_in};
use super::{Edit, with_check_ctx};
use crate::messages::{Code, Notice};

const ORDER_KEYS: &[&str] = &["added", "name", "modified", "created", "size"];

/// Recipe-wide options shown above the steps: default counter, order, file filter.
pub fn options(recipe: &Recipe) -> Vec<FieldView> {
    use edict_engine::counter::Pad;
    let def = recipe.counters.iter().find(|c| c.name.is_none()).cloned().unwrap_or_default();
    let (by, desc) = match recipe.order.by.as_slice() {
        [] => ("added".to_owned(), false),
        [k] => (k.trim_start_matches('-').to_owned(), k.starts_with('-')),
        // Each key keeps its own direction.
        keys => (keys.join(", "), false),
    };
    let view = |key: &'static str, kind: Kind, value: String, checked: bool, choices: &[&'static str]| FieldView {
        hidden: false,
        key,
        kind,
        current: place_in(choices, &value),
        value,
        checked,
        choices: choices.to_vec(),
        spans: Vec::new(),
        errors: Vec::new(),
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
        FieldView { hidden: recipe.order.by.len() > 1, ..view("order.desc", Kind::Switch, String::new(), desc, &[]) },
        view("filter.extensions", Kind::Text, recipe.filter.extensions.join(", "), false, &[]),
        {
            let w = recipe.filter.when.clone().unwrap_or_default();
            let issues = if w.trim().is_empty() {
                Vec::new()
            } else {
                with_check_ctx(recipe, &[], |ctx| check_condition("when", &w, ctx, CondPlace::Filter))
            };
            let errors = issues.iter().map(|i| (&i.message).into()).collect();
            FieldView { spans: cond_spans(&w), errors, ..view("filter.when", Kind::Condition, w, false, &[]) }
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
        view(
            "lookup.file",
            Kind::Folder,
            recipe.lookups.iter().find(|l| l.name == "map").and_then(|l| l.file.clone()).unwrap_or_default(),
            false,
            &[],
        ),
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

pub fn apply_option(recipe: &mut Recipe, key: &str, edit: Edit) -> Result<(), Notice> {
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
    let number = |s: &str| -> Result<Option<i64>, Code> {
        let s = s.trim();
        if s.is_empty() { Ok(None) } else { s.parse().map(Some).map_err(|_| Code::WholeNumber) }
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
                return Err(Code::NotZero.into());
            }
            let i = counter(recipe);
            recipe.counters[i].step = v;
        }
        ("counter.pad", Edit::Text(s)) => {
            let pad = match number(&s)? {
                None => Pad::None,
                Some(0) => Pad::Auto,
                Some(n) if (1..=64).contains(&n) => Pad::Width(n as usize),
                Some(_) => return Err(Code::PadRange.into()),
            };
            let i = counter(recipe);
            recipe.counters[i].pad = pad;
        }
        ("counter.reset_on", Edit::Choice(c)) => {
            let v = ["batch", "folder"].get(c).ok_or(Code::NotAccepted)?;
            let i = counter(recipe);
            recipe.counters[i].reset_on = (*v).to_owned();
        }
        ("order.by", Edit::Choice(c)) => {
            let k = ORDER_KEYS.get(c).ok_or(Code::NotAccepted)?;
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
        ("companions.enabled", Edit::Switch(on)) => match &mut recipe.companions {
            Some(c) => c.enabled = on,
            None => recipe.companions = on.then(Default::default),
        },
        ("output.mode", Edit::Choice(c)) => {
            use edict_engine::recipe::{Output, OutputMode};
            let mode =
                [OutputMode::Rename, OutputMode::Move, OutputMode::Copy].get(c).copied().ok_or(Code::NotAccepted)?;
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
                let (a, b) = pair.split_once('=').ok_or_else(|| Notice::new(Code::WritePairs, [pair]))?;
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
        ("lookup.file", Edit::Text(s)) => {
            let path = s.trim();
            if path.is_empty() {
                if let Some(l) = recipe.lookups.iter_mut().find(|l| l.name == "map") {
                    l.file = None;
                    l.loaded = None;
                }
            } else {
                // Read now, so a file that can't be used is refused at once.
                let table =
                    edict_engine::lookup::read_csv(std::path::Path::new(path), false).map_err(|e| Notice::from(&e))?;
                if !recipe.lookups.iter().any(|l| l.name == "map") {
                    recipe.lookups.push(edict_engine::lookup::LookupDef { name: "map".into(), ..Default::default() });
                }
                if let Some(l) = recipe.lookups.iter_mut().find(|l| l.name == "map") {
                    l.file = Some(path.to_owned());
                    l.loaded = Some(table);
                }
            }
            recipe.lookups.retain(|l| l.name != "map" || !l.entries.is_empty() || l.file.is_some());
        }
        _ => return Err(Code::NotAccepted.into()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use edict_engine::recipe::parse;

    use super::super::tests::recipe;
    use super::*;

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
        assert_eq!(get("filter.when").errors, [Code::NoCounters.into()]);
        let text = edict_engine::recipe::save("", &r).unwrap();
        let back = parse(&text).unwrap().recipe;
        assert_eq!(back.output.unwrap().to.as_deref(), Some("/backup"));
        assert!(back.companions.is_some());
        assert_eq!(back.lookups[0].entries.len(), 2);
        apply_option(&mut r, "lookup.map", Edit::Text(String::new())).unwrap();
        assert!(r.lookups.is_empty());
    }

    #[test]
    fn a_lookup_table_can_come_from_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let csv = dir.path().join("names.csv");
        std::fs::write(&csv, "AC/DC,ACDC\nBjörk,Bjork\n").unwrap();
        let mut r = parse("schema = 1\nname = \"t\"\n").unwrap().recipe;
        apply_option(&mut r, "lookup.file", Edit::Text(csv.display().to_string())).unwrap();
        let get = |r: &Recipe| options(r).into_iter().find(|f| f.key == "lookup.file").unwrap().value;
        assert_eq!(get(&r), csv.display().to_string());
        assert_eq!(r.lookups[0].loaded.as_ref().map(|t| t.len()), Some(2));
        // A file that isn't there is refused and nothing changes.
        assert!(apply_option(&mut r, "lookup.file", Edit::Text("/no/such.csv".into())).is_err());
        assert_eq!(get(&r), csv.display().to_string());
        apply_option(&mut r, "lookup.file", Edit::Text(String::new())).unwrap();
        assert!(r.lookups.is_empty());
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
    fn options_show_values_the_lists_do_not_offer() {
        let option = |r: &Recipe, key: &str| options(r).into_iter().find(|f| f.key == key).unwrap();
        let mut r = recipe(
            "[order]\nby = [\"audio.disc\", \"-audio.track\"]\n[[counter]]\nreset_on = \"{parent}\"\n\
             [companions]\nsidecars = [\"txt\"]\n",
        );
        let by = option(&r, "order.by");
        assert_eq!((by.value.as_str(), by.current), ("audio.disc, -audio.track", usize::MAX));
        assert!(option(&r, "order.desc").hidden, "one switch can't say it for two keys");
        let reset = option(&r, "counter.reset_on");
        assert_eq!((reset.value.as_str(), reset.current), ("{parent}", usize::MAX));
        // Changing other settings leaves them alone.
        apply_option(&mut r, "counter.start", Edit::Text("5".into())).unwrap();
        assert_eq!(r.order.by, ["audio.disc", "-audio.track"]);
        assert_eq!(r.counters[0].reset_on, "{parent}");
        apply_option(&mut r, "companions.enabled", Edit::Switch(false)).unwrap();
        assert!(!option(&r, "companions.enabled").checked);
        apply_option(&mut r, "companions.enabled", Edit::Switch(true)).unwrap();
        assert_eq!(r.companions.unwrap().sidecars, ["txt"]);

        let r = recipe("[order]\nby = [\"-path\"]\n");
        let by = option(&r, "order.by");
        assert_eq!((by.value.as_str(), by.current), ("path", usize::MAX));
        assert!(option(&r, "order.desc").checked && !option(&r, "order.desc").hidden);
        assert_eq!(option(&recipe(""), "order.by").value, "added");
    }
}
