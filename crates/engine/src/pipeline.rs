//! Evaluates a recipe for a batch: order, counters, then every item's steps
//! (in parallel), then validation of the resulting names.

use std::cmp::Ordering;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

use rayon::prelude::*;

use crate::counter::{self, CounterDef, Pad, Reset};
use crate::model::{Item, ItemKind, NameParts};
use crate::names::{NameRules, check_dir_component, check_name, check_path_len};
use crate::natural;
use crate::plan::Candidate;
use crate::problem::Problem;
use crate::recipe::Recipe;
use crate::steps::{Batch, CounterColumn, CounterTable, EvalCtx, StepConfig, StepError};
use crate::tokens::ItemTokens;
use crate::value::Value;

/// Result of evaluating a batch: candidates in batch order, and for each one
/// the index of its item in the input.
#[derive(Debug)]
pub struct Evaluation {
    pub order: Vec<usize>,
    pub candidates: Vec<Candidate>,
}

pub fn evaluate(items: &[Item], recipe: &Recipe, batch: &Batch) -> Evaluation {
    match evaluate_cancellable(items, recipe, batch, &AtomicBool::new(false)) {
        Some(e) => e,
        None => unreachable!("not cancelled"),
    }
}

/// [`evaluate`] that stops early, returning `None`, once `cancel` is set.
pub fn evaluate_cancellable(items: &[Item], recipe: &Recipe, batch: &Batch, cancel: &AtomicBool) -> Option<Evaluation> {
    let cancelled = || cancel.load(AtomicOrdering::Relaxed);
    let tokens: Vec<ItemTokens<'_>> = items.iter().map(|i| ItemTokens::new(i, &*batch.fs)).collect();
    let order = sort_order(&tokens, &recipe.order.by, batch);
    if cancelled() {
        return None;
    }
    let counters = counter_table(&tokens, &order, recipe, batch);
    if cancelled() {
        return None;
    }
    let candidates = order
        .par_iter()
        .enumerate()
        .map(|(pos, &i)| {
            if cancelled() {
                return None;
            }
            let ctx = EvalCtx { tokens: &tokens[i], index: pos, batch, counters: &counters };
            Some(Candidate {
                source: items[i].path.clone(),
                kind: items[i].kind,
                target: evaluate_item(&ctx, &recipe.steps, batch.rules),
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Evaluation { order, candidates })
}

/// Computes the target of one item.
pub fn evaluate_item(ctx: &EvalCtx<'_>, steps: &[StepConfig], rules: NameRules) -> Result<PathBuf, Vec<Problem>> {
    let item = ctx.item();
    let original = NameParts::from_item(item).map_err(|p| vec![p])?;
    let mut parts = original.clone();
    for step in steps.iter().filter(|s| s.enabled()) {
        let Some(step) = step.as_step() else {
            return Err(vec![Problem::Step { message: "unknown step type".into() }]);
        };
        step.apply(ctx, &mut parts).map_err(|e| {
            vec![match e {
                StepError::Missing(token) => Problem::MissingValue { token },
                StepError::Other(message) => Problem::Step { message },
            }]
        })?;
    }
    if parts == original {
        return Ok(item.path.clone());
    }
    let mut problems = Vec::new();
    for d in &parts.dir {
        problems.extend(check_dir_component(d, rules));
    }
    problems.extend(check_name(&parts.file_name(), rules));
    if item.kind == ItemKind::Dir && parts.dir != original.dir {
        problems.push(Problem::DirMove);
    }
    let target = parts.target_path(&item.root);
    problems.extend(check_path_len(&target, rules));
    if problems.is_empty() {
        Ok(target)
    } else {
        problems.dedup();
        Err(problems)
    }
}

fn cmp_values(a: &Value, b: &Value, desc: bool) -> Ordering {
    let o = match (a, b) {
        // Missing values sort last in both directions.
        (Value::Missing, Value::Missing) => return Ordering::Equal,
        (Value::Missing, _) => return Ordering::Greater,
        (_, Value::Missing) => return Ordering::Less,
        (Value::Int(x), Value::Int(y)) => x.cmp(y),
        (Value::Float(x), Value::Float(y)) => x.total_cmp(y),
        (Value::Int(x), Value::Float(y)) => (*x as f64).total_cmp(y),
        (Value::Float(x), Value::Int(y)) => x.total_cmp(&(*y as f64)),
        (Value::DateTime(x), Value::DateTime(y)) => x.timestamp().cmp(&y.timestamp()),
        _ => natural::compare(&a.to_string(), &b.to_string()),
    };
    if desc { o.reverse() } else { o }
}

/// Stable sort by the recipe's keys; with no keys, the input order.
fn sort_order(tokens: &[ItemTokens<'_>], keys: &[String], batch: &Batch) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..tokens.len()).collect();
    if keys.is_empty() {
        return idx;
    }
    let keys: Vec<(&str, bool)> =
        keys.iter().map(|k| k.strip_prefix('-').map_or((k.as_str(), false), |s| (s, true))).collect();
    let values: Vec<Vec<Value>> =
        tokens.par_iter().map(|t| keys.iter().map(|(k, _)| t.resolve(k, None, &batch.tz)).collect()).collect();
    idx.sort_by(|&a, &b| {
        keys.iter()
            .enumerate()
            .map(|(j, (_, desc))| cmp_values(&values[a][j], &values[b][j], *desc))
            .find(|o| *o != Ordering::Equal)
            .unwrap_or(Ordering::Equal)
    });
    idx
}

fn counter_table(tokens: &[ItemTokens<'_>], order: &[usize], recipe: &Recipe, batch: &Batch) -> CounterTable {
    let mut defs = recipe.counters.clone();
    if !defs.iter().any(|d| d.name.is_none()) {
        defs.push(CounterDef::default());
    }
    let empty = CounterTable::default();
    let mut table = CounterTable::default();
    for def in defs {
        let reset = def.reset().unwrap_or(Reset::Batch);
        let keys: Vec<String> = order
            .iter()
            .enumerate()
            .map(|(pos, &i)| match &reset {
                Reset::Batch => String::new(),
                Reset::Folder => {
                    tokens[i].item().path.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
                }
                Reset::Template(t) => {
                    let Some(orig) = tokens[i].original() else { return String::new() };
                    let ctx = EvalCtx { tokens: &tokens[i], index: pos, batch, counters: &empty };
                    ctx.render(t, orig).unwrap_or_default()
                }
            })
            .collect();
        let numbers = counter::assign(&def, &keys);
        let auto_width = numbers.iter().map(|n| counter::digits(*n)).max().unwrap_or(1);
        let width = match def.pad {
            Pad::None => None,
            Pad::Width(w) => Some(w),
            Pad::Auto => Some(auto_width),
        };
        table.counters.push(CounterColumn {
            name: def.name.clone(),
            values: numbers.iter().map(|n| def.render(*n)).collect(),
            width,
            auto_width,
        });
    }
    table
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipe::parse;

    fn items(names: &[&str]) -> Vec<Item> {
        names.iter().map(|n| Item::new(format!("/r/{n}").into(), "/r".into(), ItemKind::File)).collect()
    }

    fn targets(recipe: &str, names: &[&str]) -> Vec<String> {
        let l = parse(recipe).unwrap();
        assert!(l.runnable(), "{:?}", l.issues);
        let batch = Batch { tz: jiff::tz::TimeZone::UTC, ..Default::default() };
        evaluate(&items(names), &l.recipe, &batch)
            .candidates
            .into_iter()
            .map(|c| match c.target {
                Ok(p) => p.strip_prefix("/r").unwrap().to_string_lossy().into_owned(),
                Err(e) => format!("ERR {e:?}"),
            })
            .collect()
    }

    #[test]
    fn implicit_counter_and_order() {
        let r = "schema = 1\nname = \"x\"\n[order]\nby = [\"-name\"]\n[[step]]\ntype = \"template\"\npattern = \"{n:auto} {stem}\"\n";
        // 10 items so auto padding needs two digits.
        let names: Vec<String> = (1..=10).map(|i| format!("f{i}.txt")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let t = targets(r, &refs);
        assert_eq!(t[0], "01 f10.txt");
        assert_eq!(t[9], "10 f1.txt");
    }

    #[test]
    fn counter_styles_and_reset_by_template() {
        let r = r#"schema = 1
name = "x"
[[counter]]
start = 1
pad = 2
reset_on = "{stem[0..1]}"
[[counter]]
name = "letter"
style = "alpha_upper"
[[step]]
type = "template"
pattern = "{stem[0..1]}-{n}-{n.letter}"
"#;
        assert_eq!(targets(r, &["a1.txt", "b1.txt", "a2.txt"]), vec!["a-01-A.txt", "b-01-B.txt", "a-02-C.txt"]);
    }

    #[test]
    fn missing_values_become_row_problems() {
        let r = "schema = 1\nname = \"x\"\n[[step]]\ntype = \"template\"\npattern = \"{size}\"\n";
        let t = targets(r, &["nope.txt"]);
        assert!(t[0].contains("MissingValue"), "{t:?}");
    }

    #[test]
    fn steps_compose_on_current_name() {
        let r = r#"schema = 1
name = "x"
[[step]]
type = "replace"
find = "_"
replace = " "
[[step]]
type = "case"
mode = "title"
[[step]]
type = "template"
pattern = "{stem} ({orig.stem})"
[[step]]
type = "sanitize"
"#;
        assert_eq!(targets(r, &["the_dark:side.flac"]), vec!["The Dark_side (the_dark_side).flac"]);
    }

    #[test]
    fn path_template_moves_into_folders() {
        let r = "schema = 1\nname = \"x\"\n[[step]]\ntype = \"template\"\nscope = \"path\"\npattern = \"{ext|upper}/{stem}\"\n";
        assert_eq!(targets(r, &["a.jpg", "b.png"]), vec!["JPG/a.jpg", "PNG/b.png"]);
        let r = "schema = 1\nname = \"x\"\n[[step]]\ntype = \"template\"\nscope = \"path\"\npattern = \"../{stem}\"\n";
        assert!(targets(r, &["a.jpg"])[0].contains("EscapesRoot"));
    }
}
