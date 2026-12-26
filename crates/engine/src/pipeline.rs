//! Evaluates a recipe for a batch: order, counters, then every item's steps
//! (in parallel), then validation of the resulting names.

mod numbering;
mod prepare;
mod trace;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

use rayon::prelude::*;

use crate::fault::Fault;
use crate::lookup::Tables;
use crate::model::{Item, ItemKind, NameParts};
use crate::names::{NameRules, check_dir_component, check_name, check_path_len};
use crate::plan::Candidate;
use crate::problem::Problem;
use crate::recipe::Recipe;
use crate::steps::{Batch, CounterTable, EvalCtx, StepConfig};
use crate::template::Condition;
use crate::tokens::ItemTokens;

pub use prepare::{Prepared, WhenOutcome, coverage, needs_metadata, prepare, used_meta_tokens};
pub use trace::{StepTrace, Trace, TraceState, trace_item};

/// Result of evaluating a batch: candidates in batch order, and for each one
/// the index of its item in the input.
#[derive(Debug)]
pub struct Evaluation {
    pub order: Vec<usize>,
    pub candidates: Vec<Candidate>,
    /// Counter values and lookup tables, kept so one item can be traced again
    /// later.
    pub counters: CounterTable,
    pub tables: Tables,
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
    let tokens: Vec<ItemTokens<'_>> = items.par_iter().map(|i| batch.tokens(i)).collect();
    let tables = recipe.tables();
    let order = numbering::order(&tokens, &recipe.order.by, batch);
    if cancelled() {
        return None;
    }
    let counters = numbering::counter_table(&tokens, &order, recipe, batch, &tables);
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
            let result = evaluate_item(&ctx, &steps, batch.rules, &mut |step, seen| {
                if matches!(seen, Seen::Skipped) {
                    skipped[step].fetch_add(1, AtomicOrdering::Relaxed);
                }
            });
            let (target, stem) = result.map_or_else(|e| (Err(e), None), |(path, stem)| (Ok(path), Some(stem)));
            Some(Candidate { stem, ..Candidate::new(item.path.clone(), item.kind, target) })
        })
        .collect::<Option<Vec<_>>>()?;
    for c in &mut candidates {
        c.action = batch.output.action;
        c.verify = batch.output.verify;
    }
    resolve_companions(items, &order, &mut candidates, batch.rules);
    let skipped = skipped.into_iter().map(std::sync::atomic::AtomicUsize::into_inner).collect();
    Some(Evaluation { order, candidates, counters, tables, skipped })
}

/// Gives every companion its target from its primary's target, and marks
/// group membership on the candidates.
fn resolve_companions(items: &[Item], order: &[usize], cands: &mut [Candidate], rules: NameRules) {
    use crate::companions::{Role, companion_target};
    use crate::plan::Grouping;
    if items.iter().all(|i| i.group.is_none()) {
        return;
    }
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
                let stem = primary.target_stem().unwrap_or_default();
                let target = companion_target(&primary.source, t, &stem, g.role, &items[i].path);
                let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let mut problems = check_name(&name, rules);
                problems.extend(check_path_len(&target, rules));
                if problems.is_empty() { Ok(target) } else { Err(problems) }
            }
        };
    }
}

/// An enabled step with its parsed condition.
struct CompiledStep<'a> {
    /// Index in the recipe's steps (disabled steps are left out of the list).
    index: usize,
    step: &'a StepConfig,
    when: Result<Option<Condition>, Fault>,
}

/// Enabled steps with their conditions parsed once for the whole batch.
fn compile_steps(steps: &[StepConfig]) -> Vec<CompiledStep<'_>> {
    steps
        .iter()
        .enumerate()
        .filter(|(_, s)| s.enabled())
        .map(|(index, step)| CompiledStep {
            index,
            step,
            when: match step.when().filter(|w| !w.trim().is_empty()) {
                None => Ok(None),
                Some(w) => Condition::parse(w).map(Some).map_err(|e| Fault::Condition(Box::new(e.fault))),
            },
        })
        .collect()
}

fn step_problem(e: Fault, step: usize) -> Vec<Problem> {
    vec![match e {
        Fault::Missing(token) => Problem::MissingValue { token, step: Some(step) },
        message => Problem::Step { message, step: Some(step) },
    }]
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
        let fail = |e: Fault, seen: &mut dyn FnMut(usize, Seen<'_>)| {
            let p = step_problem(e, cs.index);
            seen(cs.index, Seen::Failed(&p));
            Err(p)
        };
        let Some(step) = cs.step.as_step() else {
            return fail(Fault::UnknownStep(cs.step.unknown_type().unwrap_or_default().to_owned()), seen);
        };
        let applies = match (cs.step, &cs.when) {
            (_, Err(fault)) => Err(fault.clone()),
            // Decided when the numbers were given.
            (StepConfig::Number(_), Ok(_)) => ctx.counters.numbers(cs.index, ctx.index),
            (_, Ok(None)) => Ok(true),
            (_, Ok(Some(c))) => sctx.test(c, parts),
        };
        match applies {
            Ok(true) => {}
            Ok(false) => {
                seen(cs.index, Seen::Skipped);
                continue;
            }
            Err(e) => return fail(e, seen),
        }
        if let Err(e) = step.apply(&sctx, parts) {
            return fail(e, seen);
        }
        seen(cs.index, Seen::Done(parts));
    }
    Ok(())
}

/// The new path and stem of one item. Tells `seen` what happened at each step.
fn evaluate_item(
    ctx: &EvalCtx<'_>,
    steps: &[CompiledStep<'_>],
    rules: NameRules,
    seen: &mut dyn FnMut(usize, Seen<'_>),
) -> Result<(PathBuf, String), Vec<Problem>> {
    let item = ctx.item();
    let original = NameParts::from_item(item).map_err(|p| vec![p])?;
    let mut parts = original.clone();
    let stepped = run_steps(ctx, steps, &mut parts, seen);
    if let Some(p) = item.unreadable.clone().or_else(|| ctx.tokens.read_problem()) {
        return Err(vec![p]);
    }
    stepped?;
    let out = &ctx.batch.output;
    if parts == original && out.action == crate::plan::Action::Rename {
        return Ok((item.path.clone(), parts.stem));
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
        Ok((target, parts.stem))
    } else {
        problems.dedup();
        Err(problems)
    }
}

#[cfg(test)]
mod tests;
