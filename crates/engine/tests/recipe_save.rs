//! Saving an edited recipe into its file: the meaning is exactly the edited
//! recipe, and text of untouched entries stays with them.

#![allow(clippy::unwrap_used)]

use edict_engine::recipe::{Filter, Output, Recipe, parse, save};
use edict_engine::steps::STEP_TYPES;
use proptest::prelude::*;

/// Steps as people write them: defaults left out, set on purpose, nested and
/// inline tables, unknown types and keys.
const STEPS: &[&str] = &[
    "type = \"date\"",
    "type = \"date\"\nposition = \"end\"\nseparator = \" - \"",
    "type = \"info\"",
    "type = \"info\"\nfield = \"parent\"\nposition = \"start\"\nseparator = \" \"",
    "type = \"number\"",
    "type = \"number\"\ndigits = 2\nseparator = \" - \"\nwhen = \"ext == 'jpg'\"",
    "type = \"pad_numbers\"",
    "type = \"extract\"\nwhat = \"before\"\nremove = true",
    "type = \"swap\"\nseparator = \" \"",
    "type = \"case\"\nmode = \"upper\"",
    "type = \"case\"\nmode = \"lower\"\nscope = \"ext\"\ngroup = \"Tidy\"",
    "type = \"remove\"\nclasses = [\"digits\"]\ntrim = true",
    "type = \"extension\"\nmap = { jpeg = \"jpg\" }",
    "type = \"extension\"\ncase = \"lower\"\n[step.map]\ntiff = \"tif\"\nhtm = \"html\"",
    "type = \"extension\"",
    "type = \"teleport\"\nspeed = 9\ntags = []",
    "type = \"beam\"\n[step.to]\nname = \"x\"\n[[step.to.stop]]\nat = 1\n[[step.to.stop]]\nat = 2",
];
const PARAMS: &[&str] =
    &["id = \"a\"", "id = \"b\"\ntype = \"number\"\ndefault = \"3\"", "id = \"c\"\nprompt = \"C?\""];
const COUNTERS: &[&str] = &["pad = 3", "name = \"disc\"\nreset_on = \"folder\"", "name = \"x\"\nstart = 5\nstep = 5"];
const LOOKUPS: &[&str] = &[
    "name = \"l\"\nentries = { \"AC/DC\" = \"ACDC\" }",
    "name = \"m\"\ncase_sensitive = true\n[lookup.entries]\nx = \"y\"",
    "name = \"o\"",
];

fn text(steps: &[usize], params: &[usize], counters: &[usize], lookups: &[usize]) -> String {
    let mut out = "schema = 1\nname = \"x\"\n\n[filter]\nextensions = [\"jpg\"]\n".to_owned();
    let mut push = |key: &str, pool: &[&str], picks: &[usize]| {
        for (n, &i) in picks.iter().enumerate() {
            out.push_str(&format!("\n# {key} {n}\n[[{key}]]\n{}\n", pool[i]));
        }
    };
    push("param", PARAMS, params);
    push("step", STEPS, steps);
    push("counter", COUNTERS, counters);
    push("lookup", LOOKUPS, lookups);
    out.push_str("\n[order]\nby = [\"name\"]\n");
    out
}

/// The same recipe with inline tables only.
fn inline(text: &str) -> String {
    let mut doc: toml_edit::DocumentMut = text.parse().unwrap();
    doc.iter_mut().for_each(|(_, item)| item.make_value());
    doc.to_string()
}

fn recipe(steps: &[usize], params: &[usize], counters: &[usize], lookups: &[usize]) -> Recipe {
    parse(&text(steps, params, counters, lookups)).unwrap().recipe
}

/// Inserts, deletes, swaps or replaces one entry.
fn change<T: Clone>(list: &mut Vec<T>, pool: &[T], (op, at, with): (u8, prop::sample::Index, prop::sample::Index)) {
    let new = with.get(pool).clone();
    if op == 0 || list.is_empty() {
        list.insert(at.index(list.len() + 1), new);
        return;
    }
    let (i, j) = (at.index(list.len()), with.index(list.len()));
    match op {
        1 => drop(list.remove(i)),
        2 => list.swap(i, j),
        _ => list[i] = new,
    }
}

fn picks(pool: &[&str], most: usize) -> impl Strategy<Value = Vec<usize>> + use<> {
    prop::collection::vec(0..pool.len(), 0..=most)
}

fn all(pool: &[&str]) -> Vec<usize> {
    (0..pool.len()).collect()
}

proptest! {
    #[test]
    fn a_saved_recipe_means_what_was_edited(
        steps in picks(STEPS, 6),
        params in picks(PARAMS, 3),
        counters in picks(COUNTERS, 3),
        lookups in picks(LOOKUPS, 3),
        edits in prop::collection::vec(
            (0u8..4, (0u8..4, any::<prop::sample::Index>(), any::<prop::sample::Index>())), 1..8),
        name in prop::option::of("[a-z]{1,5}"),
    ) {
        let original = text(&steps, &params, &counters, &lookups);
        let mut r = parse(&original).unwrap().recipe;
        let pool = recipe(&all(STEPS), &all(PARAMS), &all(COUNTERS), &all(LOOKUPS));
        for (list, edit) in edits {
            match list {
                0 => change(&mut r.params, &pool.params, edit),
                1 => change(&mut r.counters, &pool.counters, edit),
                2 => change(&mut r.lookups, &pool.lookups, edit),
                _ => change(&mut r.steps, &pool.steps, edit),
            }
        }
        if let Some(name) = name {
            r.name = name;
        }
        for original in ["", &original, &inline(&original)] {
            let saved = save(original, &r).unwrap();
            let back = parse(&saved).unwrap().recipe;
            prop_assert_eq!(
                toml::Table::try_from(&back).unwrap(),
                toml::Table::try_from(&r).unwrap(),
                "{}", saved
            );
        }
    }
}

#[test]
fn comments_and_hand_written_text_follow_their_step() {
    let original = "schema = 1\nname = \"x\"\n\n# shout\n[[step]]\ntype = \"case\"\nmode = \"upper\" # loud\n\n\
        # strip junk\n[[step]]\ntype = \"clean\"\n\n# the date\n[[step]]\ntype = \"date\"\n";
    let mut r = parse(original).unwrap().recipe;
    r.steps.remove(0);
    r.steps.swap(0, 1);
    let saved = save(original, &r).unwrap();
    assert_eq!(
        saved,
        "schema = 1\nname = \"x\"\n\n# the date\n[[step]]\ntype = \"date\"\n\n# strip junk\n[[step]]\ntype = \"clean\"\n"
    );
}

#[test]
fn an_edited_step_keeps_its_comment_when_it_moves() {
    let original = "schema = 1\nname = \"x\"\n\n# first\n[[step]]\ntype = \"replace\"\nfind = \"a\"\n\n\
        # second\n[[step]]\ntype = \"replace\"\nfind = \"b\"\nreplace = \"c\"\n";
    let mut r = parse(original).unwrap().recipe;
    let edited = "schema = 1\nname = \"x\"\n[[step]]\ntype = \"replace\"\nfind = \"b\"\nreplace = \"d\"\n";
    r.steps = parse(edited).unwrap().recipe.steps;
    let saved = save(original, &r).unwrap();
    assert_eq!(
        saved,
        "schema = 1\nname = \"x\"\n\n# second\n[[step]]\ntype = \"replace\"\nfind = \"b\"\nreplace = \"d\"\n"
    );
}

#[test]
fn unknown_steps_survive_with_all_their_keys() {
    let original = "schema = 1\nname = \"x\"\n[[step]]\ntype = \"case\"\nmode = \"upper\"\n\
        [[step]]\ntype = \"teleport\"\nspeed = 9 # fast\nvia = []\n";
    let mut l = parse(original).unwrap();
    assert!(!l.runnable());
    l.recipe.steps.remove(0);
    let saved = save(original, &l.recipe).unwrap();
    assert!(saved.contains("[[step]]\ntype = \"teleport\"\nspeed = 9 # fast\nvia = []\n"), "{saved}");
    let fresh = save("", &l.recipe).unwrap();
    assert!(
        fresh.contains("type = \"teleport\"") && fresh.contains("speed = 9") && fresh.contains("via = []"),
        "{fresh}"
    );
}

/// An unknown setting blocks the run, so it must not get lost in an edit
/// next to it.
#[test]
fn unknown_settings_survive_however_the_table_is_written() {
    for settings in [
        "[filter]\nhidden = true\nfuture = 1\n[[step]]\ntype = \"clean\"\nfuture = 1\n",
        "[filter]\nfuture = 1\n[[step]]\ntype = \"clean\"\nfuture = 1\n",
        "filter.future = 1\nstep = [{ type = \"clean\", future = 1 }]\n",
        "filter = { hidden = true, future = 1 }\nstep = [{ type = \"case\", mode = \"upper\" }, { type = \"clean\", future = 1 }]\n",
        "filter = { hidden = false, future = 1 }\nstep = [{ type = \"clean\", future = 1 }]\n",
    ] {
        let original = format!("schema = 1\nname = \"x\"\n{settings}");
        for recursive in [Some(true), None] {
            let mut r = parse(&original).unwrap().recipe;
            r.filter = Filter { recursive, ..Default::default() };
            r.steps.insert(
                0,
                parse("schema = 1\nname = \"x\"\n[[step]]\ntype = \"date\"").unwrap().recipe.steps.remove(0),
            );
            let saved = save(&original, &r).unwrap();
            let back = parse(&saved).unwrap();
            assert_eq!(saved.matches("future = 1").count(), 2, "{saved}");
            assert_eq!(toml::Table::try_from(&back.recipe).unwrap(), toml::Table::try_from(&r).unwrap(), "{saved}");
        }
    }
}

#[test]
fn empty_companion_lists_are_kept() {
    let mut r = Recipe::new("x");
    r.companions = Some(Default::default());
    r.companions.as_mut().unwrap().sidecars.clear();
    for original in ["", "schema = 1\nname = \"x\"\n"] {
        let saved = save(original, &r).unwrap();
        assert!(parse(&saved).unwrap().recipe.companions.unwrap().sidecars.is_empty(), "{saved}");
    }
}

/// A recipe with every step type, where nothing differs from the defaults.
fn untouched() -> Recipe {
    let mut r = recipe(&[], &[], &[], &[]);
    r.filter = Default::default();
    r.order = Default::default();
    r.steps = STEP_TYPES.iter().map(|t| t.new_step()).collect();
    r.counters = vec![toml::from_str("").unwrap()];
    r.params = vec![toml::from_str("id = \"a\"").unwrap()];
    r.lookups = vec![toml::from_str("name = \"l\"").unwrap()];
    r.output = Some(Output::default());
    r
}

#[test]
fn settings_with_their_default_value_are_not_written() {
    let r = untouched();
    let head = "schema = 1\nname = \"x\"\n";
    for original in ["", head] {
        let saved: toml::Table = save(original, &r).unwrap().parse().unwrap();
        assert_eq!(
            saved.keys().collect::<Vec<_>>(),
            ["counter", "lookup", "name", "output", "param", "schema", "step"]
        );
        assert_eq!(saved["counter"], vec![toml::Table::new()].into());
        assert_eq!(saved["lookup"], vec![toml::Table::from_iter([("name".to_owned(), "l".into())])].into());
        assert_eq!(saved["param"], vec![toml::Table::from_iter([("id".to_owned(), "a".into())])].into());
        assert_eq!(saved["output"], toml::Table::new().into());
        for (step, t) in saved["step"].as_array().unwrap().iter().zip(STEP_TYPES) {
            let required = t.fields.iter().filter(|f| f.required).map(|f| f.key);
            let mut expected: Vec<&str> = required.chain(["type"]).collect();
            expected.sort_unstable();
            assert_eq!(step.as_table().unwrap().keys().collect::<Vec<_>>(), expected, "{}", t.name);
        }
    }
}

#[test]
fn a_default_written_by_hand_stays_and_a_setting_back_at_its_default_goes() {
    let original = "schema = 1\nname = \"x\"\n\n[output]\nmode = \"copy\"\nverify = true\n\n\
        [[step]]\ntype = \"sanitize\"\nascii = false # keep umlauts\n";
    let mut r = parse(original).unwrap().recipe;
    r.output.as_mut().unwrap().verify = false;
    assert_eq!(save(original, &r).unwrap(), original.replace("verify = true\n", ""));
}
