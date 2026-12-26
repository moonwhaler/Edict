//! Editing a recipe. Every step is edited through its TOML table, so all
//! step types share one code path and the engine's own deserialisation and
//! checks validate the result.

mod form;
mod insert_place;
mod library;
mod options;
mod place;
mod step;

use edict_engine::recipe::Recipe;
use edict_engine::steps::{CheckCtx, StepConfig};

pub use form::{FieldView, Form, Kind, Piece, form};
pub use library::{LIBRARY, info_key, keywords, new_step, search_library};
pub use options::{apply_option, options};
pub use place::{pick, places};
pub use step::{apply, fields, insert_token, keep_custom_format};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    Text(String),
    Switch(bool),
    Choice(usize),
}

/// The step's type as recipes write it.
pub fn kind_of(step: &StepConfig) -> &'static str {
    step.step_type().map_or("unknown", |t| t.name)
}

fn table(step: &StepConfig) -> toml::Table {
    match toml::Value::try_from(step) {
        Ok(toml::Value::Table(t)) => t,
        _ => toml::Table::new(),
    }
}

/// Runs `f` with what the recipe declares, for checking templates and
/// conditions. `parts` are the pieces taken out of the name so far.
fn with_check_ctx<R>(recipe: &Recipe, parts: &[String], f: impl FnOnce(&CheckCtx<'_>) -> R) -> R {
    let params: Vec<String> = recipe.params.iter().map(|p| p.id.clone()).collect();
    let mut counters: Vec<Option<String>> = recipe.counters.iter().map(|c| c.name.clone()).collect();
    if !counters.contains(&None) {
        counters.push(None);
    }
    let tables: Vec<String> = recipe.lookups.iter().map(|l| l.name.clone()).collect();
    f(&CheckCtx { params: &params, counters: &counters, tables: &tables, parts })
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

/// Puts step `index` into the named group, or takes it out (`None`).
pub fn set_group(recipe: &mut Recipe, index: usize, group: Option<&str>) {
    let Some(step) = recipe.steps.get(index) else { return };
    let mut t = table(step);
    match group.map(str::trim).filter(|g| !g.is_empty()) {
        Some(g) => {
            t.insert("group".into(), toml::Value::String(g.to_owned()));
        }
        None => {
            t.remove("group");
        }
    }
    if let Ok(s) = toml::Value::Table(t).try_into() {
        recipe.steps[index] = s;
    }
}

/// The run of neighbouring steps that share step `index`'s group (just the
/// step itself when it has none).
pub fn block(recipe: &Recipe, index: usize) -> std::ops::Range<usize> {
    let group = |i: usize| recipe.steps.get(i).and_then(StepConfig::group);
    let Some(name) = group(index) else { return index..(index + 1).min(recipe.steps.len()) };
    let mut start = index;
    while start > 0 && group(start - 1) == Some(name) {
        start -= 1;
    }
    let mut end = index + 1;
    while group(end) == Some(name) {
        end += 1;
    }
    start..end
}

/// After step `index` was moved: between two steps of one group it joins
/// that group; away from its own group it leaves it.
pub fn settle_group(recipe: &mut Recipe, index: usize) {
    let group =
        |r: &Recipe, i: Option<usize>| i.and_then(|i| r.steps.get(i)).and_then(StepConfig::group).map(str::to_owned);
    let (prev, next) = (group(recipe, index.checked_sub(1)), group(recipe, Some(index + 1)));
    let own = group(recipe, Some(index));
    if prev.is_some() && prev == next {
        set_group(recipe, index, prev.as_deref());
    } else if own.is_some() && own != prev && own != next {
        set_group(recipe, index, None);
    }
}

/// Moves a whole block one place up (`-1`) or down (`1`), past the step or
/// block next to it. Returns where the block starts afterwards.
pub fn move_block(recipe: &mut Recipe, index: usize, direction: i32) -> usize {
    let r = block(recipe, index);
    if direction < 0 && r.start > 0 {
        let target = block(recipe, r.start - 1).start;
        let moved: Vec<StepConfig> = recipe.steps.drain(r.clone()).collect();
        recipe.steps.splice(target..target, moved);
        target
    } else if direction > 0 && r.end < recipe.steps.len() {
        let past = block(recipe, r.end).end;
        let moved: Vec<StepConfig> = recipe.steps.drain(r.clone()).collect();
        let target = past - moved.len();
        recipe.steps.splice(target..target, moved);
        target
    } else {
        r.start
    }
}

pub fn set_enabled(recipe: &mut Recipe, index: usize, enabled: bool) {
    let Some(step) = recipe.steps.get(index) else { return };
    let mut t = table(step);
    t.insert("enabled".into(), toml::Value::Boolean(enabled));
    if let Ok(s) = toml::Value::Table(t).try_into() {
        recipe.steps[index] = s;
    }
}

#[cfg(test)]
mod tests {
    use edict_engine::recipe::parse;

    use super::*;

    pub(super) fn recipe(steps: &str) -> Recipe {
        parse(&format!("schema = 1\nname = \"x\"\n{steps}")).unwrap().recipe
    }

    #[test]
    fn steps_form_groups_that_move_together() {
        let step = |kind: &str| new_step(kind).unwrap();
        let mut r = parse("schema = 1\nname = \"t\"\n").unwrap().recipe;
        r.steps = ["clean", "case", "number", "date", "clear"].map(step).to_vec();
        let kinds = |r: &Recipe| r.steps.iter().map(kind_of).collect::<Vec<_>>();
        let groups = |r: &Recipe| r.steps.iter().map(|s| s.group().unwrap_or("-").to_owned()).collect::<Vec<_>>();
        set_group(&mut r, 1, Some("Tidy"));
        set_group(&mut r, 2, Some("Tidy"));
        assert_eq!(groups(&r), ["-", "Tidy", "Tidy", "-", "-"]);
        assert_eq!((block(&r, 1), block(&r, 2), block(&r, 0)), (1..3, 1..3, 0..1));
        // The group survives saving and loading.
        let text = edict_engine::recipe::save("", &r).unwrap();
        assert!(text.contains("group = \"Tidy\""), "{text}");
        assert_eq!(groups(&parse(&text).unwrap().recipe), groups(&r));

        // The block moves past its neighbour as one.
        assert_eq!(move_block(&mut r, 1, 1), 2);
        assert_eq!(kinds(&r), ["clean", "date", "case", "number", "clear"]);
        assert_eq!(move_block(&mut r, 2, -1), 1);
        assert_eq!(move_block(&mut r, 1, -1), 0);
        assert_eq!(kinds(&r), ["case", "number", "clean", "date", "clear"]);
        assert_eq!(move_block(&mut r, 0, -1), 0, "already first");

        // A step dropped between two members joins; one moved away leaves.
        let moved = move_to(&mut r.steps, 4, 1).unwrap();
        settle_group(&mut r, moved);
        assert_eq!(groups(&r), ["Tidy", "Tidy", "Tidy", "-", "-"]);
        let moved = move_to(&mut r.steps, 0, 5).unwrap();
        settle_group(&mut r, moved);
        assert_eq!(groups(&r), ["Tidy", "Tidy", "-", "-", "-"]);
        set_group(&mut r, 0, None);
        assert_eq!(block(&r, 1), 1..2, "a group of one is still a group");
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
}
