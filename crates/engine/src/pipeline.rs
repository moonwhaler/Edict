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
use crate::template::Condition;
use crate::tokens::ItemTokens;
use crate::value::Value;

/// Result of evaluating a batch: candidates in batch order, and for each one
/// the index of its item in the input.
#[derive(Debug)]
pub struct Evaluation {
    pub order: Vec<usize>,
    pub candidates: Vec<Candidate>,
    /// Counter values, kept so one item can be traced again later.
    pub counters: CounterTable,
    /// Per recipe step: how many items its condition (`when`) left out.
    pub skipped: Vec<usize>,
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
    let tokens: Vec<ItemTokens<'_>> = items.iter().map(|i| batch.tokens(i)).collect();
    let tables = recipe.tables();
    let order = companions_follow(sort_order(&tokens, &recipe.order.by, batch), items);
    if cancelled() {
        return None;
    }
    let counters = counter_table(&tokens, &order, recipe, batch, &tables);
    if cancelled() {
        return None;
    }
    let steps = compile_steps(&recipe.steps);
    let skipped: Vec<std::sync::atomic::AtomicUsize> =
        recipe.steps.iter().map(|_| std::sync::atomic::AtomicUsize::new(0)).collect();
    let mut candidates = order
        .par_iter()
        .enumerate()
        .map(|(pos, &i)| {
            if cancelled() {
                return None;
            }
            let item = &items[i];
            if item.group.as_ref().is_some_and(|g| g.is_companion()) {
                // Filled in below from the primary's target.
                return Some(Candidate::new(item.path.clone(), item.kind, Ok(item.path.clone())));
            }
            let ctx = EvalCtx { tokens: &tokens[i], index: pos, batch, counters: &counters, tables: &tables, step: 0 };
            let target = evaluate_item_seen(&ctx, &steps, batch.rules, &mut |step, seen| {
                if matches!(seen, Seen::Skipped) {
                    skipped[step].fetch_add(1, AtomicOrdering::Relaxed);
                }
            });
            Some(Candidate::new(item.path.clone(), item.kind, target))
        })
        .collect::<Option<Vec<_>>>()?;
    for c in &mut candidates {
        c.action = batch.output.action;
        c.verify = batch.output.verify;
    }
    resolve_companions(items, &order, &mut candidates, batch.rules);
    let skipped = skipped.into_iter().map(std::sync::atomic::AtomicUsize::into_inner).collect();
    Some(Evaluation { order, candidates, counters, skipped })
}

/// Reorders so that every companion directly follows its primary (by name).
fn companions_follow(order: Vec<usize>, items: &[Item]) -> Vec<usize> {
    if !items.iter().any(|i| i.group.is_some()) {
        return order;
    }
    let mut by_primary: std::collections::HashMap<&std::path::Path, Vec<usize>> = std::collections::HashMap::new();
    for &i in &order {
        if let Some(g) = items[i].group.as_ref().filter(|g| g.is_companion()) {
            by_primary.entry(&g.primary).or_default().push(i);
        }
    }
    for v in by_primary.values_mut() {
        v.sort_by(|&a, &b| natural::compare(&items[a].path.to_string_lossy(), &items[b].path.to_string_lossy()));
    }
    let present: std::collections::HashSet<&std::path::Path> = order.iter().map(|&i| items[i].path.as_path()).collect();
    let mut out = Vec::with_capacity(order.len());
    for &i in &order {
        let it = &items[i];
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

/// Gives every companion its target from its primary's target, and marks
/// group membership on the candidates.
fn resolve_companions(items: &[Item], order: &[usize], cands: &mut [Candidate], rules: NameRules) {
    use crate::companions::{Role, companion_target};
    use crate::plan::Grouping;
    let pos: std::collections::HashMap<&std::path::Path, usize> =
        order.iter().enumerate().map(|(p, &i)| (items[i].path.as_path(), p)).collect();
    for (p, &i) in order.iter().enumerate() {
        let Some(g) = &items[i].group else { continue };
        let Some(&pp) = pos.get(&*g.primary) else { continue };
        cands[p].group = Some(Grouping { id: pp as u32, role: g.role });
        if g.role == Role::Primary {
            continue;
        }
        let primary = &cands[pp];
        cands[p].target = match &primary.target {
            Err(_) => Err(vec![Problem::GroupProblem]),
            Ok(t) if *t == primary.source => Ok(items[i].path.clone()),
            Ok(t) => {
                let target = companion_target(&primary.source, t, g.role, &items[i].path);
                let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let mut problems = check_name(&name, rules);
                problems.extend(check_path_len(&target, rules));
                if problems.is_empty() { Ok(target) } else { Err(problems) }
            }
        };
    }
}

/// An enabled step with its parsed condition.
pub struct CompiledStep<'a> {
    /// Index in the recipe's steps (disabled steps are left out of the list).
    pub index: usize,
    pub step: &'a StepConfig,
    pub when: Result<Option<Condition>, String>,
}

/// Enabled steps with their conditions parsed once for the whole batch.
pub fn compile_steps(steps: &[StepConfig]) -> Vec<CompiledStep<'_>> {
    steps
        .iter()
        .enumerate()
        .filter(|(_, s)| s.enabled())
        .map(|(index, step)| CompiledStep {
            index,
            step,
            when: match step.when().filter(|w| !w.trim().is_empty()) {
                None => Ok(None),
                Some(w) => Condition::parse(w).map(Some).map_err(|e| format!("condition: {}", e.message)),
            },
        })
        .collect()
}

fn step_problem(e: StepError, step: usize) -> Vec<Problem> {
    vec![match e {
        StepError::Missing(token) => Problem::MissingValue { token, step: Some(step) },
        StepError::Other(message) => Problem::Step { message, step: Some(step) },
    }]
}

/// The metadata values (tags, camera data, dates from the content) the
/// recipe's steps mention, in the order of the token table.
pub fn used_meta_tokens(recipe: &Recipe) -> Vec<&'static str> {
    let mut text = crate::recipe::save("", recipe).unwrap_or_default();
    for step in &recipe.steps {
        // "Add file info" names a field; the table says which values it reads.
        if let StepConfig::Info(info) = step
            && let Some((_, source)) = crate::steps::INFO_FIELDS.iter().find(|(k, _)| *k == info.field)
        {
            text.push('\n');
            text.push_str(source);
        }
    }
    let part_of_name = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '.';
    crate::tokens::TOKENS
        .iter()
        .filter(|t| t.family != crate::metadata::Family::File)
        .map(|t| t.name)
        .filter(|name| {
            text.match_indices(name).any(|(at, _)| {
                !text[..at].chars().next_back().is_some_and(part_of_name)
                    && !text[at + name.len()..].chars().next().is_some_and(part_of_name)
            })
        })
        .collect()
}

/// For each of `tokens`: how many of `items` have a value. Reads only what
/// the metadata source already holds or can provide.
pub fn coverage(items: &[Item], batch: &Batch, tokens: &[&str]) -> Vec<usize> {
    let mut have = vec![0; tokens.len()];
    for item in items {
        let t = batch.tokens(item);
        for (n, name) in tokens.iter().enumerate() {
            if !t.resolve(name, None, &batch.tz).is_missing() {
                have[n] += 1;
            }
        }
    }
    have
}

/// What happened to one step, for the trace.
enum Seen<'a> {
    Done(&'a NameParts),
    Skipped,
    Failed(&'a [Problem]),
}

/// Applies the steps in order, reporting each one to `seen`; stops at the
/// first problem.
fn run_steps(
    ctx: &EvalCtx<'_>,
    steps: &[CompiledStep<'_>],
    parts: &mut NameParts,
    seen: &mut dyn FnMut(usize, Seen<'_>),
) -> Result<(), Vec<Problem>> {
    for cs in steps {
        let sctx = EvalCtx { step: cs.index, ..*ctx };
        let fail = |p: Vec<Problem>, seen: &mut dyn FnMut(usize, Seen<'_>)| {
            seen(cs.index, Seen::Failed(&p));
            Err(p)
        };
        let Some(step) = cs.step.as_step() else {
            return fail(vec![Problem::Step { message: "unknown step type".into(), step: Some(cs.index) }], seen);
        };
        match &cs.when {
            Ok(None) => {}
            Ok(Some(c)) => match sctx.test(c, parts) {
                Ok(true) => {}
                Ok(false) => {
                    seen(cs.index, Seen::Skipped);
                    continue;
                }
                Err(e) => return fail(step_problem(e, cs.index), seen),
            },
            Err(message) => return fail(vec![Problem::Step { message: message.clone(), step: Some(cs.index) }], seen),
        }
        if let Err(e) = step.apply(&sctx, parts) {
            return fail(step_problem(e, cs.index), seen);
        }
        seen(cs.index, Seen::Done(parts));
    }
    Ok(())
}

/// What one step did to the traced file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TraceState {
    /// The name after the step.
    Done(String),
    /// The step's condition was false for this file.
    Skipped,
    Disabled,
    Failed(String),
    /// An earlier step failed.
    NotReached,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepTrace {
    /// Index in the recipe's steps.
    pub index: usize,
    pub state: TraceState,
}

/// The name of one file before and after every step (the editor's result line).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trace {
    /// The traced file.
    pub path: PathBuf,
    pub before: String,
    pub steps: Vec<StepTrace>,
    /// A companion is not evaluated: it takes its name from this primary.
    pub companion_of: Option<PathBuf>,
}

fn shown(parts: &NameParts) -> String {
    let mut comps = parts.dir.clone();
    comps.push(parts.file_name());
    comps.join("/")
}

/// Traces one item of an evaluated batch through the steps. `None` when the
/// item is not in the batch (filtered out).
pub fn trace_item(
    items: &[Item],
    eval: &Evaluation,
    recipe: &Recipe,
    batch: &Batch,
    focus: &std::path::Path,
) -> Option<Trace> {
    let pos = eval.order.iter().position(|&i| items[i].path == focus)?;
    let item = &items[eval.order[pos]];
    let original = NameParts::from_item(item).ok()?;
    let before = shown(&original);
    if let Some(g) = item.group.as_ref().filter(|g| g.is_companion()) {
        return Some(Trace {
            path: item.path.clone(),
            before,
            steps: Vec::new(),
            companion_of: Some(g.primary.to_path_buf()),
        });
    }
    let tokens = batch.tokens(item);
    let tables = recipe.tables();
    let ctx = EvalCtx { tokens: &tokens, index: pos, batch, counters: &eval.counters, tables: &tables, step: 0 };
    let compiled = compile_steps(&recipe.steps);
    let mut steps: Vec<StepTrace> = recipe
        .steps
        .iter()
        .enumerate()
        .map(|(index, s)| StepTrace {
            index,
            state: if s.enabled() { TraceState::NotReached } else { TraceState::Disabled },
        })
        .collect();
    let mut parts = original;
    let _ = run_steps(&ctx, &compiled, &mut parts, &mut |i, seen| {
        steps[i].state = match seen {
            Seen::Done(p) => TraceState::Done(shown(p)),
            Seen::Skipped => TraceState::Skipped,
            Seen::Failed(p) => TraceState::Failed(p.iter().map(ToString::to_string).collect::<Vec<_>>().join("; ")),
        };
    });
    Some(Trace { path: item.path.clone(), before, steps, companion_of: None })
}

/// Computes the target of one item.
pub fn evaluate_item(ctx: &EvalCtx<'_>, steps: &[CompiledStep<'_>], rules: NameRules) -> Result<PathBuf, Vec<Problem>> {
    evaluate_item_seen(ctx, steps, rules, &mut |_, _| {})
}

/// [`evaluate_item`], telling `seen` what happened at each step.
fn evaluate_item_seen(
    ctx: &EvalCtx<'_>,
    steps: &[CompiledStep<'_>],
    rules: NameRules,
    seen: &mut dyn FnMut(usize, Seen<'_>),
) -> Result<PathBuf, Vec<Problem>> {
    let item = ctx.item();
    let original = NameParts::from_item(item).map_err(|p| vec![p])?;
    let mut parts = original.clone();
    run_steps(ctx, steps, &mut parts, seen)?;
    let out = &ctx.batch.output;
    if parts == original && out.action == crate::plan::Action::Rename {
        return Ok(item.path.clone());
    }
    let mut problems = Vec::new();
    for d in &parts.dir {
        problems.extend(check_dir_component(d, rules));
    }
    problems.extend(check_name(&parts.file_name(), rules));
    if parts.stem.is_empty() && parts.ext.is_some() && !problems.contains(&Problem::EmptyName) {
        // Only an extension left (after a clear step, say): ".jpg" would be a
        // hidden file, not a name.
        problems.push(Problem::EmptyName);
    }
    if item.kind == ItemKind::Dir {
        if out.action == crate::plan::Action::Copy {
            problems.push(Problem::CopyFolder);
        } else if parts.dir != original.dir || out.dest.is_some() {
            problems.push(Problem::DirMove);
        }
    }
    let target = parts.target_path(out.dest.as_deref().unwrap_or(&item.root));
    if out.action == crate::plan::Action::Copy && target == item.path {
        problems.push(Problem::SameAsSource);
    }
    problems.extend(check_path_len(&target, rules));
    if problems.is_empty() {
        Ok(target)
    } else {
        problems.dedup();
        Err(problems)
    }
}

/// The batch after grouping and filtering, with metadata prefetched.
#[derive(Debug, Default)]
pub struct Prepared {
    pub items: Vec<Item>,
    /// Removed by the name, extension or kind filter.
    pub not_matching: usize,
    pub when: WhenOutcome,
    /// Companions found on disk next to the inputs.
    pub discovered: usize,
}

/// The items whose metadata matters: companions take their primary's name
/// and are never evaluated, so reading their tags or hashes is wasted work.
pub fn needs_metadata(items: &[Item]) -> std::borrow::Cow<'_, [Item]> {
    if items.iter().any(|i| i.group.as_ref().is_some_and(|g| g.is_companion())) {
        std::borrow::Cow::Owned(
            items.iter().filter(|i| !i.group.as_ref().is_some_and(|g| g.is_companion())).cloned().collect(),
        )
    } else {
        std::borrow::Cow::Borrowed(items)
    }
}

/// Everything between scanning and evaluation, in the one order the CLI
/// and the app share: drop removed rows, group companions, filter by name
/// (group-aware), prefetch what `[filter] when` needs, apply it, then
/// prefetch what evaluation needs. `Ok(None)`: cancelled.
pub fn prepare(
    mut items: Vec<Item>,
    recipe: &Recipe,
    batch: &Batch,
    removed: &std::collections::HashSet<PathBuf>,
    cancel: &AtomicBool,
    progress: &(dyn Fn(usize, usize) + Sync),
) -> Result<Option<Prepared>, String> {
    use crate::recipe::Phase;
    let mut out = Prepared::default();
    if !removed.is_empty() {
        items.retain(|i| !removed.contains(&i.path));
    }
    if let Some(c) = &recipe.companions {
        out.discovered = crate::companions::group(&mut items, c, &*batch.fs, removed);
    }
    out.not_matching = recipe.filter.retain(&mut items)?;
    if cancel.load(AtomicOrdering::Relaxed) {
        return Ok(None);
    }
    if let Some(meta) = &batch.meta {
        let fams = recipe.families(Phase::Filter);
        if !fams.is_empty() && !meta.prefetch(&needs_metadata(&items), &fams, cancel, progress) {
            return Ok(None);
        }
    }
    let Some(when) = filter_when(&mut items, recipe, batch, cancel) else { return Ok(None) };
    out.when = when;
    if let Some(meta) = &batch.meta {
        let fams = recipe.families(Phase::Evaluate);
        if !fams.is_empty() && !meta.prefetch(&needs_metadata(&items), &fams, cancel, progress) {
            return Ok(None);
        }
    }
    out.items = items;
    Ok(Some(out))
}

/// Outcome of the `[filter] when` condition.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WhenOutcome {
    /// Items for which the condition was false.
    pub not_matching: usize,
    /// Items dropped because a value the condition needs is missing.
    pub missing: usize,
}

/// Keeps the items that meet the recipe's `[filter] when` condition.
/// Returns `None` when cancelled. A missing value means "not matching"
/// here (there is no row yet to show a problem on).
pub fn filter_when(items: &mut Vec<Item>, recipe: &Recipe, batch: &Batch, cancel: &AtomicBool) -> Option<WhenOutcome> {
    let Some(src) = recipe.filter.when.as_deref().filter(|w| !w.trim().is_empty()) else {
        return Some(WhenOutcome::default());
    };
    let Ok(cond) = Condition::parse(src) else {
        // The recipe check blocks running; nothing to filter by.
        return Some(WhenOutcome::default());
    };
    let tables = recipe.tables();
    let empty = CounterTable::default();
    // Companions follow their primary's verdict.
    let verdicts: Vec<Option<Result<bool, StepError>>> = items
        .par_iter()
        .map(|item| {
            if cancel.load(AtomicOrdering::Relaxed) {
                return None;
            }
            if item.group.as_ref().is_some_and(|g| g.is_companion()) {
                return Some(Ok(true));
            }
            let tokens = batch.tokens(item);
            let Some(orig) = tokens.original().cloned() else { return Some(Ok(false)) };
            let ctx = EvalCtx { tokens: &tokens, index: 0, batch, counters: &empty, tables: &tables, step: 0 };
            Some(ctx.test(&cond, &orig))
        })
        .collect();
    let mut out = WhenOutcome::default();
    let mut keep = Vec::with_capacity(verdicts.len());
    let mut primary_ok: std::collections::HashMap<&std::path::Path, bool> = std::collections::HashMap::new();
    for (item, v) in items.iter().zip(&verdicts) {
        if item.group.as_ref().is_some_and(|g| !g.is_companion()) {
            primary_ok.insert(&item.path, matches!(v, Some(Ok(true))));
        }
    }
    for (item, v) in items.iter().zip(verdicts.iter().cloned()) {
        if let Some(g) = item.group.as_ref().filter(|g| g.is_companion()) {
            let _ = v?;
            let ok = primary_ok.get(&*g.primary).copied().unwrap_or(false);
            if !ok {
                out.not_matching += 1;
            }
            keep.push(ok);
            continue;
        }
        match v? {
            Ok(true) => keep.push(true),
            Ok(false) => {
                out.not_matching += 1;
                keep.push(false);
            }
            Err(_) => {
                out.missing += 1;
                keep.push(false);
            }
        }
    }
    let mut k = keep.into_iter();
    items.retain(|_| k.next().unwrap_or(false));
    Some(out)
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

fn counter_table(
    tokens: &[ItemTokens<'_>],
    order: &[usize],
    recipe: &Recipe,
    batch: &Batch,
    tables: &crate::lookup::Tables,
) -> CounterTable {
    // Companions take no number: count the others only, then spread back.
    let numbered: Vec<usize> = (0..order.len())
        .filter(|&p| !tokens[order[p]].item().group.as_ref().is_some_and(|g| g.is_companion()))
        .collect();
    let mut table = counter_table_for(tokens, order, &numbered, recipe, batch, tables);
    if numbered.len() != order.len() {
        for c in table.counters.iter_mut().chain(table.step_counters.values_mut()) {
            let mut values = vec![Value::Missing; order.len()];
            for (k, &p) in numbered.iter().enumerate() {
                values[p] = c.values[k].clone();
            }
            c.values = values;
        }
    }
    table
}

fn counter_table_for(
    tokens: &[ItemTokens<'_>],
    order: &[usize],
    numbered: &[usize],
    recipe: &Recipe,
    batch: &Batch,
    tables: &crate::lookup::Tables,
) -> CounterTable {
    let mut defs = recipe.counters.clone();
    if !defs.iter().any(|d| d.name.is_none()) {
        defs.push(CounterDef::default());
    }
    let empty = CounterTable::default();
    let mut table = CounterTable::default();
    for def in defs {
        table.counters.push(counter_column(&def, numbered, tokens, order, batch, tables, &empty));
    }
    // Number steps: their own sequence, over the files their condition
    // matches (on the original name), so there are no gaps.
    for (index, step) in recipe.steps.iter().enumerate() {
        let StepConfig::Number(n) = step else { continue };
        if !n.enabled {
            continue;
        }
        let cond = n.when.as_deref().filter(|w| !w.trim().is_empty()).and_then(|w| Condition::parse(w).ok());
        let eligible: Vec<usize> = (0..numbered.len())
            .filter(|&k| {
                let Some(c) = &cond else { return true };
                let (pos, i) = (numbered[k], order[numbered[k]]);
                let Some(orig) = tokens[i].original() else { return false };
                let ctx = EvalCtx { tokens: &tokens[i], index: pos, batch, counters: &empty, tables, step: index };
                ctx.test(c, orig).unwrap_or(false)
            })
            .collect();
        let positions: Vec<usize> = eligible.iter().map(|&k| numbered[k]).collect();
        let col = counter_column(&n.counter_def(), &positions, tokens, order, batch, tables, &empty);
        let mut values = vec![Value::Missing; numbered.len()];
        for (j, &k) in eligible.iter().enumerate() {
            values[k] = col.values[j].clone();
        }
        table.step_counters.insert(index, CounterColumn { values, ..col });
    }
    table
}

/// Numbers the items at `positions` (in batch order) with one counter.
fn counter_column(
    def: &CounterDef,
    positions: &[usize],
    tokens: &[ItemTokens<'_>],
    order: &[usize],
    batch: &Batch,
    tables: &crate::lookup::Tables,
    empty: &CounterTable,
) -> CounterColumn {
    let reset = def.reset().unwrap_or(Reset::Batch);
    let keys: Vec<String> = positions
        .iter()
        .map(|&pos| (pos, order[pos]))
        .map(|(pos, i)| match &reset {
            Reset::Batch => String::new(),
            Reset::Folder => {
                tokens[i].item().path.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
            }
            Reset::Template(t) => {
                let Some(orig) = tokens[i].original() else { return String::new() };
                let ctx = EvalCtx { tokens: &tokens[i], index: pos, batch, counters: empty, tables, step: 0 };
                ctx.render(t, orig).unwrap_or_default()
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
    CounterColumn {
        name: def.name.clone(),
        values: numbers.iter().map(|n| def.render(*n)).collect(),
        width,
        auto_width,
    }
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
                Ok(p) => p.strip_prefix("/r").unwrap().to_string_lossy().replace('\\', "/"),
                Err(e) => format!("ERR {e:?}"),
            })
            .collect()
    }

    #[test]
    fn clear_then_build_a_new_name() {
        let r = "schema = 1\nname = \"x\"\n[[step]]\ntype = \"clear\"\n[[step]]\ntype = \"insert\"\ntext = \"photo {n:2}\"\n";
        assert_eq!(targets(r, &["IMG_7.JPG", "x.tar.gz"]), ["photo 01.JPG", "photo 02.tar.gz"]);
        // Nothing added after clearing: only the extension would be left.
        let r = "schema = 1\nname = \"x\"\n[[step]]\ntype = \"clear\"\n";
        assert_eq!(targets(r, &["a.jpg"]), ["ERR [EmptyName]"]);
    }

    fn items_at(paths: &[&str]) -> Vec<Item> {
        paths.iter().map(|n| Item::new(format!("/r/{n}").into(), "/r".into(), ItemKind::File)).collect()
    }

    fn targets_at(recipe: &str, paths: &[&str]) -> Vec<String> {
        let l = parse(recipe).unwrap();
        assert!(l.runnable(), "{:?}", l.issues);
        let batch = Batch { tz: jiff::tz::TimeZone::UTC, ..Default::default() };
        evaluate(&items_at(paths), &l.recipe, &batch)
            .candidates
            .into_iter()
            .map(|c| match c.target {
                Ok(p) => p.strip_prefix("/r").unwrap().to_string_lossy().replace('\\', "/"),
                Err(e) => format!("ERR {e:?}"),
            })
            .collect()
    }

    const HEAD: &str = "schema = 1\nname = \"x\"\n";

    #[test]
    fn number_step_counts_pads_and_restarts() {
        let r = format!("{HEAD}[[step]]\ntype = \"number\"\n");
        let names: Vec<String> = (1..=10).map(|i| format!("f{i}.txt")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let t = targets_at(&r, &refs);
        assert_eq!(t[0], "01 f1.txt");
        assert_eq!(t[9], "10 f10.txt");

        let r = format!(
            "{HEAD}[[step]]\ntype = \"number\"\ndigits = 3\nposition = \"end\"\nseparator = \"_\"\nreset = \"folder\"\nstart = 5\nincrement = 5\n"
        );
        assert_eq!(targets_at(&r, &["a/x.txt", "a/y.txt", "b/z.txt"]), ["a/x_005.txt", "a/y_010.txt", "b/z_005.txt"]);

        let r =
            format!("{HEAD}[[step]]\ntype = \"number\"\nstyle = \"roman_upper\"\ndigits = 0\nposition = \"replace\"\n");
        assert_eq!(targets_at(&r, &["a.txt", "b.txt"]), ["I.txt", "II.txt"]);
    }

    #[test]
    fn evaluation_counts_what_each_condition_left_out() {
        let r = format!(
            "{HEAD}[[step]]\ntype = \"case\"\nmode = \"upper\"\nwhen = \"ext == 'jpg'\"\n[[step]]\ntype = \"number\"\n"
        );
        let l = parse(&r).unwrap();
        let batch = Batch { tz: jiff::tz::TimeZone::UTC, ..Default::default() };
        let e = evaluate(&items_at(&["a.jpg", "b.txt", "c.txt"]), &l.recipe, &batch);
        assert_eq!(e.skipped, [2, 0]);
    }

    #[test]
    fn number_step_with_a_condition_has_no_gaps() {
        let r = format!("{HEAD}[[step]]\ntype = \"number\"\nwhen = \"ext == 'jpg'\"\n");
        assert_eq!(targets_at(&r, &["a.jpg", "b.txt", "c.jpg"]), ["1 a.jpg", "b.txt", "2 c.jpg"]);
        // Two number steps keep separate sequences, also when one is disabled.
        let r = format!(
            "{HEAD}[[step]]\ntype = \"number\"\nenabled = false\n[[step]]\ntype = \"number\"\nstart = 7\n[[step]]\ntype = \"number\"\nposition = \"end\"\n"
        );
        assert_eq!(targets_at(&r, &["a.txt", "b.txt"]), ["7 a 1.txt", "8 b 2.txt"]);
    }

    /// A long-running show counts twice in one name: every episode ever
    /// made, and the episode within its season, each with its own start and
    /// number of digits.
    #[test]
    fn two_number_steps_give_overall_and_season_episode_numbers() {
        let r = format!(
            "{HEAD}[[step]]\ntype = \"set\"\ntext = \"One Piece (\"\n\
             [[step]]\ntype = \"number\"\nstart = 929\ndigits = 4\nposition = \"end\"\nseparator = \"\"\n\
             [[step]]\ntype = \"insert\"\ntext = \") - S21E\"\nposition = \"end\"\n\
             [[step]]\ntype = \"number\"\nstart = 38\ndigits = 3\nposition = \"end\"\nseparator = \"\"\n"
        );
        assert_eq!(
            targets_at(&r, &["a.mkv", "b.mkv", "c.mkv"]),
            ["One Piece (0929) - S21E038.mkv", "One Piece (0930) - S21E039.mkv", "One Piece (0931) - S21E040.mkv"]
        );
    }

    /// Pieces taken out of a name are values for the steps after it.
    #[test]
    fn extracted_parts_feed_later_steps() {
        let r = format!(
            "{HEAD}[[step]]\ntype = \"extract\"\nwhat = \"episode\"\n\
             [[step]]\ntype = \"set\"\ntext = \"Show - S{{part.season:02}}E{{part.episode:03}}\"\n"
        );
        assert_eq!(
            targets_at(&r, &["show.s1e2.720p.mkv", "Show 2x15 final.mkv"]),
            ["Show - S01E002.mkv", "Show - S02E015.mkv"]
        );
        // A name without the piece: the step that needs it says so.
        assert!(targets_at(&r, &["trailer.mkv"])[0].contains("MissingValue { token: \"part.season\""));
        // Unknown tokens are still caught; part names are free.
        let bad = format!("{HEAD}[[step]]\ntype = \"set\"\ntext = \"{{prat.x}}\"\n");
        assert!(!parse(&bad).unwrap().runnable());
    }

    #[test]
    fn used_tokens_and_their_coverage() {
        let r = format!(
            "{HEAD}[[step]]\ntype = \"info\"\nfield = \"albumartist\"\n\
             [[step]]\ntype = \"template\"\npattern = \"{{best.date:%Y}} {{stem}} {{audio.title ?? 'x'}}\"\n"
        );
        let recipe = parse(&r).unwrap().recipe;
        let used = used_meta_tokens(&recipe);
        assert_eq!(used, ["audio.title", "audio.artist", "audio.albumartist", "best.date"]);
        // No metadata source: no file has a tag.
        let batch = Batch { tz: jiff::tz::TimeZone::UTC, ..Default::default() };
        let have = coverage(&items_at(&["a.mp3", "b.mp3"]), &batch, &used);
        assert_eq!(have[..3], [0, 0, 0]);
    }

    #[test]
    fn info_step_handles_missing_values() {
        // No metadata source: every tag is missing.
        let r = format!("{HEAD}[[step]]\ntype = \"info\"\nfield = \"artist\"\n");
        assert_eq!(targets_at(&r, &["a.mp3"]), ["ERR [MissingValue { token: \"artist\", step: Some(0) }]"]);
        let r = format!("{HEAD}[[step]]\ntype = \"info\"\nif_missing = \"skip\"\n");
        assert_eq!(targets_at(&r, &["a.mp3"]), ["a.mp3"]);
        let r = format!("{HEAD}[[step]]\ntype = \"info\"\nif_missing = \"text\"\nmissing_text = \"Unknown {{x}}\"\n");
        assert_eq!(targets_at(&r, &["a.mp3"]), ["a - Unknown {x}.mp3"], "user text is not a template");
        let r = format!("{HEAD}[[step]]\ntype = \"info\"\nfield = \"parent\"\nposition = \"start\"\n");
        assert_eq!(targets_at(&r, &["Summer/a.jpg"]), ["Summer/Summer - a.jpg"]);
        for (field, _) in crate::steps::INFO_FIELDS {
            let l = parse(&format!("{HEAD}[[step]]\ntype = \"info\"\nfield = \"{field}\"\n")).unwrap();
            assert!(l.runnable(), "{field}: {:?}", l.issues);
        }
        let l = parse(&format!("{HEAD}[[step]]\ntype = \"info\"\nfield = \"nope\"\n")).unwrap();
        assert!(!l.runnable());
    }

    #[test]
    fn folders_step() {
        let r = format!("{HEAD}[[step]]\ntype = \"folders\"\nby = \"extension\"\n");
        assert_eq!(
            targets_at(&r, &["old/a.JPG", "b"]),
            ["jpg/a.JPG", "ERR [MissingValue { token: \"{ext|lower}\", step: Some(0) }]"]
        );
        let r = format!("{HEAD}[[step]]\ntype = \"folders\"\nby = \"first_letter\"\n");
        assert_eq!(targets_at(&r, &["holiday.jpg"]), ["H/holiday.jpg"]);
        let r = format!("{HEAD}[[step]]\ntype = \"folders\"\nby = \"artist_album\"\nmissing_folder = \"Unknown\"\n");
        assert_eq!(targets_at(&r, &["a.mp3"]), ["Unknown/Unknown/a.mp3"]);
        let r = format!("{HEAD}[[step]]\ntype = \"folders\"\nby = \"year_slash_day\"\nfallback = false\n");
        assert!(targets_at(&r, &["a.jpg"])[0].starts_with("ERR [MissingValue"));
        let l = parse(&format!("{HEAD}[[step]]\ntype = \"folders\"\nmissing_folder = \"a/b\"\n")).unwrap();
        assert!(!l.runnable());
    }

    #[test]
    fn text_steps_through_the_pipeline() {
        let r = format!(
            "{HEAD}[[step]]\ntype = \"swap\"\n[[step]]\ntype = \"pad_numbers\"\n[[step]]\ntype = \"shorten\"\nmax = 12\n"
        );
        assert_eq!(targets_at(&r, &["Artist - Track 1 of the album.mp3"]), ["Track 01 of.mp3"]);
        let r = format!(
            "{HEAD}[[step]]\ntype = \"set\"\ntext = \"photo\"\n[[step]]\ntype = \"number\"\nposition = \"end\"\n"
        );
        assert_eq!(targets_at(&r, &["x.jpg", "y.jpg"]), ["photo 1.jpg", "photo 2.jpg"]);
        let l = parse(&format!("{HEAD}[[step]]\ntype = \"swap\"\nseparator = \"\"\n")).unwrap();
        assert!(!l.runnable());
    }

    #[test]
    fn date_step_and_formats() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "x").unwrap();
        let item = Item::new(dir.path().join("a.txt"), dir.path().to_path_buf(), ItemKind::File);
        let run = |r: &str| {
            let l = parse(r).unwrap();
            assert!(l.runnable(), "{:?}", l.issues);
            let batch = Batch { tz: jiff::tz::TimeZone::UTC, ..Default::default() };
            let c = evaluate(std::slice::from_ref(&item), &l.recipe, &batch).candidates.remove(0);
            c.target.map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        };
        let year = jiff::Timestamp::now().in_tz("UTC").unwrap().year().to_string();
        // Taken date missing: falls back to the modified time.
        let t = run(&format!("{HEAD}[[step]]\ntype = \"date\"\nformat = \"%Y\"\n")).unwrap();
        assert_eq!(t, format!("{year} a.txt"));
        assert!(run(&format!("{HEAD}[[step]]\ntype = \"date\"\nfallback = false\n")).is_err());
        let t = run(&format!("{HEAD}[[step]]\ntype = \"date\"\nsource = \"modified\"\nformat = \"%d.%m.%Y %H.%M\"\nposition = \"end\"\nseparator = \" - \"\n")).unwrap();
        assert!(t.starts_with("a - ") && t.ends_with(".txt") && t.contains(&year), "{t}");
        for bad in ["%Y}", "plain", "%Y%"] {
            let l = parse(&format!("{HEAD}[[step]]\ntype = \"date\"\nformat = \"{bad}\"\n")).unwrap();
            assert!(!l.runnable(), "{bad}");
        }
    }

    #[test]
    fn guided_steps_declare_their_metadata() {
        use crate::metadata::Family;
        use crate::recipe::Phase;
        let l = parse(&format!("{HEAD}[[step]]\ntype = \"date\"\n[[step]]\ntype = \"info\"\nfield = \"camera_model\"\n[[step]]\ntype = \"folders\"\nby = \"artist_album\"\n")).unwrap();
        let f: Vec<Family> = l.recipe.families(Phase::Evaluate).into_iter().collect();
        assert!(f.contains(&Family::Media) && f.contains(&Family::Image) && f.contains(&Family::Audio), "{f:?}");
    }

    #[test]
    fn trace_shows_every_step() {
        let r = format!(
            "{HEAD}[[step]]\ntype = \"case\"\nmode = \"upper\"\n[[step]]\ntype = \"clear\"\nenabled = false\n[[step]]\ntype = \"set\"\ntext = \"z\"\nwhen = \"ext == 'png'\"\n[[step]]\ntype = \"info\"\n[[step]]\ntype = \"swap\"\n"
        );
        let l = parse(&r).unwrap();
        let items = items_at(&["b.txt", "a.txt"]);
        let batch = Batch { tz: jiff::tz::TimeZone::UTC, ..Default::default() };
        let eval = evaluate(&items, &l.recipe, &batch);
        let t = trace_item(&items, &eval, &l.recipe, &batch, std::path::Path::new("/r/a.txt")).unwrap();
        assert_eq!(t.before, "a.txt");
        let states: Vec<TraceState> = t.steps.into_iter().map(|s| s.state).collect();
        assert_eq!(states[0], TraceState::Done("A.txt".into()));
        assert_eq!(states[1], TraceState::Disabled);
        assert_eq!(states[2], TraceState::Skipped);
        assert!(matches!(&states[3], TraceState::Failed(m) if m.contains("artist")), "{:?}", states[3]);
        assert_eq!(states[4], TraceState::NotReached);
        assert!(trace_item(&items, &eval, &l.recipe, &batch, std::path::Path::new("/r/none")).is_none());
    }

    #[test]
    fn unknown_tokens_get_a_suggestion() {
        let l = parse(&format!("{HEAD}[[step]]\ntype = \"template\"\npattern = \"{{stme}}\"\n")).unwrap();
        assert!(l.issues[0].message.contains("did you mean \"stem\""), "{:?}", l.issues);
    }

    #[test]
    fn recipe_format_doc_lists_every_choice() {
        let doc = include_str!("../../../docs/recipe-format.md");
        for (field, _) in crate::steps::INFO_FIELDS {
            assert!(doc.contains(&format!("`{field}`")), "info field {field} missing from docs/recipe-format.md");
        }
        for by in [
            crate::steps::FolderBy::Year,
            crate::steps::FolderBy::YearMonth,
            crate::steps::FolderBy::YearSlashMonth,
            crate::steps::FolderBy::Day,
            crate::steps::FolderBy::YearSlashDay,
            crate::steps::FolderBy::ArtistAlbum,
            crate::steps::FolderBy::AlbumartistAlbum,
            crate::steps::FolderBy::Extension,
            crate::steps::FolderBy::Camera,
            crate::steps::FolderBy::FirstLetter,
        ] {
            let name = toml::Value::try_from(by).unwrap().as_str().unwrap().to_owned();
            assert!(doc.contains(&format!("`{name}`")), "folders.by {name} missing from docs/recipe-format.md");
        }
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
    fn step_conditions_and_lookup() {
        let r = r#"schema = 1
name = "x"
[[lookup]]
name = "fix"
entries = { "ac dc" = "AC-DC" }
[[step]]
type = "case"
mode = "upper"
when = "ext in ['jpg', 'png']"
[[step]]
type = "template"
pattern = "{stem|lookup('fix') ?? stem|ascii}"
[[step]]
type = "insert"
text = "-x"
when = "n >= 3"
"#;
        assert_eq!(
            targets(r, &["a.jpg", "b.txt", "ac dc.mp3", "Ärger.PNG"]),
            vec!["A.jpg", "b.txt", "AC-DC-x.mp3", "ARGER-x.PNG"]
        );
        let r = "schema = 1\nname = \"x\"\n[[step]]\ntype = \"case\"\nmode = \"upper\"\nwhen = \"size > 1\"\n";
        assert!(targets(r, &["nope.txt"])[0].contains("MissingValue"));
    }

    struct FakeMeta;
    impl crate::metadata::MetaSource for FakeMeta {
        fn read(
            &self,
            path: &std::path::Path,
            family: crate::metadata::Family,
        ) -> Option<std::sync::Arc<crate::metadata::MetaRecord>> {
            use crate::metadata::MetaValue as M;
            if family != crate::metadata::Family::Audio {
                return None;
            }
            let n = path.file_stem()?.to_str()?;
            let mut r = crate::metadata::MetaRecord::new();
            r.insert("audio.artist", M::Value(Value::Str("AC/DC".into())));
            r.insert("audio.album", M::Value(Value::Str("Back in Black".into())));
            r.insert("audio.title", M::Value(Value::Str(format!("Song {n}"))));
            r.insert("audio.track", M::Value(Value::Int(n.parse().unwrap_or(0))));
            if n == "2" {
                r.insert("audio.disc", M::Value(Value::Int(2)));
                r.insert("audio.disctotal", M::Value(Value::Int(2)));
            }
            Some(std::sync::Arc::new(r))
        }
    }

    #[test]
    fn music_starter_uses_tags() {
        let s = crate::library::starters().into_iter().find(|e| e.id == "starter:music").unwrap();
        let r = s.loaded.unwrap().recipe;
        let batch =
            Batch { tz: jiff::tz::TimeZone::UTC, meta: Some(std::sync::Arc::new(FakeMeta)), ..Default::default() };
        let t: Vec<String> = evaluate(&items(&["1.mp3", "2.mp3"]), &r, &batch)
            .candidates
            .into_iter()
            .map(|c| c.target.unwrap().strip_prefix("/r").unwrap().to_string_lossy().replace('\\', "/"))
            .collect();
        assert_eq!(t, vec!["AC_DC/Back in Black/01 Song 1.mp3", "AC_DC/Back in Black/2-02 Song 2.mp3"]);
    }

    #[test]
    fn filter_condition() {
        let l = parse("schema = 1\nname = \"x\"\n[filter]\nwhen = \"stem ~ '^a' or size > 0\"\n").unwrap();
        assert!(l.runnable(), "{:?}", l.issues);
        let batch = Batch { tz: jiff::tz::TimeZone::UTC, ..Default::default() };
        let mut it = items(&["a1", "b1", "a2"]);
        let out = filter_when(&mut it, &l.recipe, &batch, &AtomicBool::new(false)).unwrap();
        // "b1" doesn't start with a; its size is missing (no such file): dropped as missing.
        assert_eq!(it.len(), 2);
        assert_eq!(out, WhenOutcome { not_matching: 0, missing: 1 });
    }

    #[test]
    fn path_template_moves_into_folders() {
        let r = "schema = 1\nname = \"x\"\n[[step]]\ntype = \"template\"\nscope = \"path\"\npattern = \"{ext|upper}/{stem}\"\n";
        assert_eq!(targets(r, &["a.jpg", "b.png"]), vec!["JPG/a.jpg", "PNG/b.png"]);
        let r = "schema = 1\nname = \"x\"\n[[step]]\ntype = \"template\"\nscope = \"path\"\npattern = \"../{stem}\"\n";
        assert!(targets(r, &["a.jpg"])[0].contains("EscapesRoot"));
    }
}
