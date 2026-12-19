//! From scanned items to the ones a recipe is evaluated for: grouping,
//! filters and reading metadata.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use rayon::prelude::*;

use crate::companions;
use crate::lookup::Tables;
use crate::metadata::Family;
use crate::model::Item;
use crate::recipe::{Phase, Recipe};
use crate::steps::{Batch, CounterTable, EvalCtx, StepError};
use crate::template::Condition;
use crate::tokens::TOKENS;

/// The metadata values (tags, camera data, dates from the content) that the
/// recipe reads, in the order of the token table.
pub fn used_meta_tokens(recipe: &Recipe) -> Vec<&'static str> {
    let used: Vec<String> =
        [Phase::Filter, Phase::Evaluate].into_iter().flat_map(|phase| recipe.references(phase)).collect();
    let meta = TOKENS.iter().filter(|t| t.family != Family::File);
    meta.map(|t| t.name).filter(|name| used.iter().any(|u| u == name)).collect()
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
pub fn needs_metadata(items: &[Item]) -> Cow<'_, [Item]> {
    if items.iter().any(|i| i.group.as_ref().is_some_and(|g| g.is_companion())) {
        Cow::Owned(items.iter().filter(|i| !i.group.as_ref().is_some_and(|g| g.is_companion())).cloned().collect())
    } else {
        Cow::Borrowed(items)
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
    removed: &HashSet<PathBuf>,
    cancel: &AtomicBool,
    progress: &(dyn Fn(usize, usize) + Sync),
) -> Result<Option<Prepared>, String> {
    let mut out = Prepared::default();
    if !removed.is_empty() {
        items.retain(|i| !removed.contains(&i.path));
    }
    if let Some(c) = &recipe.companions {
        out.discovered = companions::group(&mut items, c, &*batch.fs, removed);
    }
    out.not_matching = recipe.filter.retain(&mut items)?;
    if cancel.load(Ordering::Relaxed) {
        return Ok(None);
    }
    if let Some(meta) = &batch.meta {
        let fams = recipe.families(Phase::Filter);
        if !fams.is_empty() && !meta.prefetch(&needs_metadata(&items), &fams, cancel, progress) {
            return Ok(None);
        }
    }
    let when = recipe.filter.when.as_deref().filter(|w| !w.trim().is_empty());
    // The recipe check reports a condition that can't be parsed.
    if let Some(cond) = when.and_then(|w| Condition::parse(w).ok()) {
        if let Some(e) = cond.unreadable_dates(&batch.params).first() {
            return Err(format!("filter.when: {e}"));
        }
        let Some(outcome) = filter_when(&mut items, &cond, &recipe.tables(), batch, cancel) else { return Ok(None) };
        out.when = outcome;
    }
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

/// Keeps the items that meet the `[filter] when` condition.
/// Returns `None` when cancelled. A missing value means "not matching"
/// here (there is no row yet to show a problem on). A file that can't be
/// read is kept, marked as [`Item::unreadable`].
fn filter_when(
    items: &mut Vec<Item>,
    cond: &Condition,
    tables: &Tables,
    batch: &Batch,
    cancel: &AtomicBool,
) -> Option<WhenOutcome> {
    let empty = CounterTable::default();
    // Companions follow their primary's verdict.
    let verdicts: Vec<Option<Result<bool, StepError>>> = items
        .par_iter_mut()
        .map(|item| {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            if item.group.as_ref().is_some_and(|g| g.is_companion()) {
                return Some(Ok(true));
            }
            let tokens = batch.tokens(item);
            let Some(orig) = tokens.original().cloned() else { return Some(Ok(false)) };
            let ctx = EvalCtx { tokens: &tokens, index: 0, batch, counters: &empty, tables, step: 0 };
            let verdict = ctx.test(cond, &orig);
            let unreadable = tokens.read_problem();
            if unreadable.is_none() {
                return Some(verdict);
            }
            item.unreadable = unreadable;
            Some(Ok(true))
        })
        .collect();
    let mut out = WhenOutcome::default();
    let mut keep = Vec::with_capacity(verdicts.len());
    let mut primary_ok: HashMap<&Path, bool> = HashMap::new();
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
