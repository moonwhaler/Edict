//! What every step did to one file, for the editor.

use std::path::{Path, PathBuf};

use super::{Evaluation, Seen, compile_steps, run_steps};
use crate::model::{Item, NameParts};
use crate::problem::Problem;
use crate::recipe::Recipe;
use crate::steps::{Batch, EvalCtx};

/// What one step did to the traced file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TraceState {
    /// The name after the step.
    Done(String),
    /// The step's condition was false for this file.
    Skipped,
    Disabled,
    Failed(Vec<Problem>),
    /// An earlier step failed.
    NotReached,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepTrace {
    /// Index in the recipe's steps.
    pub index: usize,
    /// The name as the step gets it.
    pub before: NameParts,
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

/// Traces one item of an evaluated batch through the steps. `None` when the
/// item is not in the batch (filtered out).
pub fn trace_item(items: &[Item], eval: &Evaluation, recipe: &Recipe, batch: &Batch, focus: &Path) -> Option<Trace> {
    let pos = eval.order.iter().position(|&i| items[i].path == focus)?;
    let item = &items[eval.order[pos]];
    let original = NameParts::from_item(item).ok()?;
    let before = original.relative();
    if let Some(g) = item.group.as_ref().filter(|g| g.is_companion()) {
        return Some(Trace {
            path: item.path.clone(),
            before,
            steps: Vec::new(),
            companion_of: Some(g.primary.to_path_buf()),
        });
    }
    let tokens = batch.tokens(item);
    let ctx = EvalCtx { tokens: &tokens, index: pos, batch, counters: &eval.counters, tables: &eval.tables, step: 0 };
    let compiled = compile_steps(&recipe.steps);
    let mut steps: Vec<StepTrace> = recipe
        .steps
        .iter()
        .enumerate()
        .map(|(index, s)| StepTrace {
            index,
            before: original.clone(),
            state: if s.enabled() { TraceState::NotReached } else { TraceState::Disabled },
        })
        .collect();
    let mut parts = original;
    let _ = run_steps(&ctx, &compiled, &mut parts, &mut |i, seen| {
        steps[i].state = match seen {
            Seen::Done(p) => {
                steps[i + 1..].iter_mut().for_each(|s| s.before = p.clone());
                TraceState::Done(p.relative())
            }
            Seen::Skipped => TraceState::Skipped,
            Seen::Failed(p) => TraceState::Failed(p.to_vec()),
        };
    });
    Some(Trace { path: item.path.clone(), before, steps, companion_of: None })
}
