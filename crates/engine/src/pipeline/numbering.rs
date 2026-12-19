//! The order of a batch and the numbers its files get.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::Path;

use rayon::prelude::*;

use crate::counter::{self, CounterDef, Pad, Reset};
use crate::lookup::Tables;
use crate::natural;
use crate::recipe::Recipe;
use crate::steps::{Batch, CounterColumn, CounterTable, EvalCtx, StepConfig, StepNumbers};
use crate::template::Condition;
use crate::tokens::ItemTokens;
use crate::value::Value;

/// Indexes of the items sorted by `keys`, every companion right after its
/// primary.
pub(super) fn order(tokens: &[ItemTokens<'_>], keys: &[String], batch: &Batch) -> Vec<usize> {
    companions_follow(sort_order(tokens, keys, batch), tokens)
}

/// Reorders so that every companion directly follows its primary (by name).
fn companions_follow(order: Vec<usize>, tokens: &[ItemTokens<'_>]) -> Vec<usize> {
    if !tokens.iter().any(|t| t.item().group.is_some()) {
        return order;
    }
    let mut by_primary: HashMap<&Path, Vec<usize>> = HashMap::new();
    for &i in &order {
        if let Some(g) = tokens[i].item().group.as_ref().filter(|g| g.is_companion()) {
            by_primary.entry(&g.primary).or_default().push(i);
        }
    }
    for v in by_primary.values_mut() {
        v.sort_by(|&a, &b| {
            natural::compare(&tokens[a].item().path.to_string_lossy(), &tokens[b].item().path.to_string_lossy())
        });
    }
    let present: HashSet<&Path> = order.iter().map(|&i| tokens[i].item().path.as_path()).collect();
    let mut out = Vec::with_capacity(order.len());
    for &i in &order {
        let it = tokens[i].item();
        match &it.group {
            // Companions are placed after their primary; an orphan stays where it is.
            Some(g) if g.is_companion() && present.contains(&*g.primary) => {}
            _ => {
                out.push(i);
                if let Some(cs) = by_primary.get(it.path.as_path()) {
                    out.extend(cs);
                }
            }
        }
    }
    out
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

/// Evaluates on the original names: numbers are given before the steps run.
pub(super) fn counter_table(
    tokens: &[ItemTokens<'_>],
    order: &[usize],
    recipe: &Recipe,
    batch: &Batch,
    tables: &Tables,
) -> CounterTable {
    let empty = CounterTable::default();
    let ctx =
        |pos: usize| EvalCtx { tokens: &tokens[order[pos]], index: pos, batch, counters: &empty, tables, step: 0 };
    // Companions take no number.
    let numbered: Vec<usize> = (0..order.len())
        .filter(|&pos| !tokens[order[pos]].item().group.as_ref().is_some_and(|g| g.is_companion()))
        .collect();
    let mut defs = recipe.counters.clone();
    if !defs.iter().any(|d| d.name.is_none()) {
        defs.push(CounterDef::default());
    }
    let counters = defs.iter().map(|d| counter_column(d, &numbered, order.len(), &ctx)).collect();
    // Number steps: their own sequence, over the files their condition
    // matches, so there are no gaps.
    let mut step_counters = HashMap::new();
    for (index, step) in recipe.steps.iter().enumerate() {
        let StepConfig::Number(n) = step else { continue };
        if !n.enabled {
            continue;
        }
        let cond = n.when.as_deref().filter(|w| !w.trim().is_empty()).and_then(|w| Condition::parse(w).ok());
        let mut verdicts = vec![Ok(false); order.len()];
        for &pos in &numbered {
            let ctx = ctx(pos);
            verdicts[pos] = match (&cond, ctx.tokens.original()) {
                (None, _) => Ok(true),
                (Some(c), Some(original)) => ctx.test(c, original),
                (Some(_), None) => Ok(false),
            };
        }
        let matching: Vec<usize> = numbered.iter().copied().filter(|&pos| verdicts[pos] == Ok(true)).collect();
        let column = counter_column(&n.counter_def(), &matching, order.len(), &ctx);
        step_counters.insert(index, StepNumbers { column, verdicts });
    }
    CounterTable { counters, step_counters }
}

/// Numbers the items at `positions` with one counter. The other ones of the
/// `len` items get no value.
fn counter_column<'a>(
    def: &CounterDef,
    positions: &[usize],
    len: usize,
    ctx: &impl Fn(usize) -> EvalCtx<'a>,
) -> CounterColumn {
    let reset = def.reset().unwrap_or(Reset::Batch);
    let keys: Vec<String> = positions
        .iter()
        .map(|&pos| ctx(pos))
        .map(|ctx| match &reset {
            Reset::Batch => String::new(),
            Reset::Folder => ctx.item().path.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
            Reset::Template(t) => {
                ctx.tokens.original().and_then(|original| ctx.render(t, original).ok()).unwrap_or_default()
            }
        })
        .collect();
    let numbers = counter::assign(def, &keys);
    let auto_width = numbers.iter().map(|n| counter::digits(*n)).max().unwrap_or(1);
    let width = match def.pad {
        Pad::None => None,
        Pad::Width(w) => Some(w),
        Pad::Auto => Some(auto_width),
    };
    let mut values = vec![Value::Missing; len];
    for (&pos, n) in positions.iter().zip(numbers) {
        values[pos] = def.render(n);
    }
    CounterColumn { name: def.name.clone(), values, width, auto_width }
}
