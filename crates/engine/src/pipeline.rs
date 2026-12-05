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
            let ctx = EvalCtx { tokens: &tokens[i], index: pos, batch, counters: &counters, tables: &tables };
            Some(Candidate::new(item.path.clone(), item.kind, evaluate_item(&ctx, &steps, batch.rules)))
        })
        .collect::<Option<Vec<_>>>()?;
    for c in &mut candidates {
        c.action = batch.output.action;
        c.verify = batch.output.verify;
    }
    resolve_companions(items, &order, &mut candidates, batch.rules);
    Some(Evaluation { order, candidates })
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
    pub step: &'a StepConfig,
    pub when: Result<Option<Condition>, String>,
}

/// Enabled steps with their conditions parsed once for the whole batch.
pub fn compile_steps(steps: &[StepConfig]) -> Vec<CompiledStep<'_>> {
    steps
        .iter()
        .filter(|s| s.enabled())
        .map(|step| CompiledStep {
            step,
            when: match step.when().filter(|w| !w.trim().is_empty()) {
                None => Ok(None),
                Some(w) => Condition::parse(w).map(Some).map_err(|e| format!("condition: {}", e.message)),
            },
        })
        .collect()
}

fn step_problem(e: StepError) -> Vec<Problem> {
    vec![match e {
        StepError::Missing(token) => Problem::MissingValue { token },
        StepError::Other(message) => Problem::Step { message },
    }]
}

/// Computes the target of one item.
pub fn evaluate_item(ctx: &EvalCtx<'_>, steps: &[CompiledStep<'_>], rules: NameRules) -> Result<PathBuf, Vec<Problem>> {
    let item = ctx.item();
    let original = NameParts::from_item(item).map_err(|p| vec![p])?;
    let mut parts = original.clone();
    for cs in steps {
        let Some(step) = cs.step.as_step() else {
            return Err(vec![Problem::Step { message: "unknown step type".into() }]);
        };
        match &cs.when {
            Ok(None) => {}
            Ok(Some(c)) => {
                if !ctx.test(c, &parts).map_err(step_problem)? {
                    continue;
                }
            }
            Err(message) => return Err(vec![Problem::Step { message: message.clone() }]),
        }
        step.apply(ctx, &mut parts).map_err(step_problem)?;
    }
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
            let ctx = EvalCtx { tokens: &tokens, index: 0, batch, counters: &empty, tables: &tables };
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
        for c in &mut table.counters {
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
        let reset = def.reset().unwrap_or(Reset::Batch);
        let keys: Vec<String> = numbered
            .iter()
            .map(|&pos| (pos, order[pos]))
            .map(|(pos, i)| match &reset {
                Reset::Batch => String::new(),
                Reset::Folder => {
                    tokens[i].item().path.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
                }
                Reset::Template(t) => {
                    let Some(orig) = tokens[i].original() else { return String::new() };
                    let ctx = EvalCtx { tokens: &tokens[i], index: pos, batch, counters: &empty, tables };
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
    fn clear_then_build_a_new_name() {
        let r = "schema = 1\nname = \"x\"\n[[step]]\ntype = \"clear\"\n[[step]]\ntype = \"insert\"\ntext = \"photo {n:2}\"\n";
        assert_eq!(targets(r, &["IMG_7.JPG", "x.tar.gz"]), ["photo 01.JPG", "photo 02.tar.gz"]);
        // Nothing added after clearing: only the extension would be left.
        let r = "schema = 1\nname = \"x\"\n[[step]]\ntype = \"clear\"\n";
        assert_eq!(targets(r, &["a.jpg"]), ["ERR [EmptyName]"]);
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
            .map(|c| c.target.unwrap().strip_prefix("/r").unwrap().to_string_lossy().into_owned())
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
