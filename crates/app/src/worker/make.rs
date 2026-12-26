//! Makes a preview, stage by stage: scan, prepare the batch, evaluate the
//! recipe, plan. What the first two found is kept until something they depend
//! on changes.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use edict_engine::Item;
use edict_engine::companions::Role;
use edict_engine::fs::Fs;
use edict_engine::lookup::LookupDef;
use edict_engine::metadata::MetaSource;
use edict_engine::names::{NameRules, check_name};
use edict_engine::pipeline::{self, Evaluation, Prepared, trace_item};
use edict_engine::plan::{Candidate, Proposal, propose};
use edict_engine::recipe::{Issue, ParamKind, Phase, Recipe};
use edict_engine::scan::{KindFilter, ScanOptions, scan_cancellable};
use edict_engine::steps::Batch;
use edict_engine::value::Value;

use super::{Caches, Inputs, Job, Preview, Progress, TraceResult};

/// Everything the scan depends on.
#[derive(PartialEq)]
struct ScanKey {
    epoch: u64,
    inputs: Arc<Inputs>,
    options: String,
}

#[derive(Default)]
struct Scan {
    key: Option<ScanKey>,
    /// Counts the scans made.
    number: u64,
    items: Arc<Vec<Item>>,
    hidden_skipped: usize,
    errors: usize,
}

/// Everything the prepared batch depends on.
#[derive(PartialEq)]
struct BatchKey {
    /// The scan its files come from.
    scan: u64,
    /// The filter and the companions, as recipe text.
    recipe: String,
    /// What the filter's condition can refer to, when there is one.
    when: Option<(HashMap<String, Value>, Vec<LookupDef>)>,
    removed: Arc<HashSet<PathBuf>>,
}

/// The files the recipe is for, grouped and filtered.
#[derive(Default)]
struct Files {
    key: Option<BatchKey>,
    items: Arc<Vec<Item>>,
    not_matching: usize,
    when_dropped: usize,
    discovered: usize,
}

/// What a trace request needs from the last preview.
struct Last {
    generation: u64,
    items: Arc<Vec<Item>>,
    recipe: Arc<Recipe>,
    batch: Batch,
    eval: Evaluation,
}

pub(super) struct Maker<'a> {
    caches: &'a Caches,
    scan: Scan,
    files: Files,
    last: Option<Last>,
    /// Prints how long each preview took.
    timing: bool,
}

impl<'a> Maker<'a> {
    pub(super) fn new(caches: &'a Caches) -> Self {
        let timing = std::env::var_os("EDICT_DEBUG_TIMING").is_some();
        Self { caches, scan: Scan::default(), files: Files::default(), last: None, timing }
    }

    /// One file of the last preview through every step.
    pub(super) fn trace(&self, generation: u64, path: &Path) -> Option<TraceResult> {
        let last = self.last.as_ref().filter(|l| l.generation == generation)?;
        let trace = trace_item(&last.items, &last.eval, &last.recipe, &last.batch, path);
        Some(TraceResult { generation, trace })
    }

    /// `None` once `cancel` is set.
    pub(super) fn preview(
        &mut self,
        mut job: Job,
        cancel: &AtomicBool,
        on_progress: &(impl Fn(Progress) + Sync),
    ) -> Option<Preview> {
        let started = Instant::now();
        if let Some(last_step) = job.stop_after {
            job.recipe = Arc::new(partial(&job.recipe, last_step));
        }
        self.scan(&job, cancel)?;

        let params = param_values(&job.recipe, &job.params);
        let (output, unusable_output) = match job.recipe.output_target(&params, None) {
            Ok(output) => (output, None),
            Err(issue) => (Default::default(), Some(issue)),
        };
        let batch = Batch {
            params,
            rules: job.rules,
            fs: self.caches.fs.clone() as Arc<dyn Fs>,
            meta: Some(self.caches.meta.clone() as Arc<dyn MetaSource>),
            output,
            ..Default::default()
        };
        let unusable_filter = self.prepare(&job, &batch, cancel, &throttled(job.generation, on_progress))?;
        let error = unusable_filter.or(unusable_output);

        let items = self.files.items.clone();
        let mut eval = pipeline::evaluate_cancellable(&items, &job.recipe, &batch, cancel)?;
        let coverage = coverage(&items, &job.recipe, &batch);
        let traced = |path: &Path| trace_item(&items, &eval, &job.recipe, &batch, path);
        // The focused file may have left the list with this very edit.
        let trace = job.focus.as_deref().and_then(traced).or_else(|| traced(&items[*eval.order.first()?].path));

        let mut candidates = std::mem::take(&mut eval.candidates);
        let roles = candidates.iter().map(role).collect();
        let excluded = exclude(&mut candidates, &job.excluded);
        let manual = name_by_hand(&mut candidates, &excluded, &job.manual, job.rules);
        let fs = &*self.caches.fs;
        let Proposal { plan, adjusted, runnable } = propose(fs, candidates, job.policy, cancel)?;
        let took = started.elapsed();
        if self.timing {
            eprintln!("preview #{}: {} items, {:.1} ms", job.generation, items.len(), took.as_secs_f64() * 1e3);
        }
        let preview = Preview {
            generation: job.generation,
            recipe: job.recipe.clone(),
            // "Stop here" shows a partial recipe, and an error one that is not
            // applied in full (its destination, say).
            runnable: runnable.filter(|_| job.stop_after.is_none() && error.is_none()),
            broken_links: edict_engine::links::broken_links(fs, &plan),
            plan,
            excluded,
            manual,
            coverage,
            skipped: eval.skipped.clone(),
            evaluated: items.iter().filter(|i| !i.group.as_ref().is_some_and(|g| g.is_companion())).count(),
            adjusted,
            not_matching: self.files.not_matching,
            hidden_skipped: self.scan.hidden_skipped,
            scan_errors: self.scan.errors,
            when_dropped: self.files.when_dropped,
            discovered: self.files.discovered,
            roles,
            action: batch.output.action,
            dest: batch.output.dest.clone(),
            error,
            trace,
            took,
        };
        self.last = Some(Last { generation: job.generation, items, recipe: job.recipe, batch, eval });
        Some(preview)
    }

    /// Lists the files of the inputs, unless that is done.
    fn scan(&mut self, job: &Job, cancel: &AtomicBool) -> Option<()> {
        let options = scan_options(&job.inputs, &job.recipe);
        let key = ScanKey { epoch: job.scan_epoch, inputs: job.inputs.clone(), options: format!("{options:?}") };
        self.caches.advance(job.scan_epoch);
        if self.scan.key.as_ref() == Some(&key) {
            return Some(());
        }
        let scanned = scan_cancellable(&job.inputs.paths, &options, cancel)?;
        self.scan = Scan {
            key: Some(key),
            number: self.scan.number + 1,
            items: Arc::new(scanned.items),
            hidden_skipped: scanned.hidden_skipped,
            errors: scanned.errors.len(),
        };
        let listed: HashSet<&Path> = self.scan.items.iter().map(|i| i.path.as_path()).collect();
        self.caches.meta.retain(|p| listed.contains(p));
        Some(())
    }

    /// Picks the files the recipe is for, unless that is done, and reads the
    /// values the recipe needs. Gives the reason when the filter can't be
    /// applied: which files the recipe is for is not known then, so there are
    /// none.
    fn prepare(
        &mut self,
        job: &Job,
        batch: &Batch,
        cancel: &AtomicBool,
        progress: &(dyn Fn(usize, usize) + Sync),
    ) -> Option<Option<Issue>> {
        let recipe = &job.recipe;
        let key = BatchKey {
            scan: self.scan.number,
            recipe: format!(
                "{}\n{}",
                toml::to_string(&recipe.filter).unwrap_or_default(),
                toml::to_string(&recipe.companions).unwrap_or_default()
            ),
            when: recipe.filter.when.is_some().then(|| (batch.params.clone(), recipe.lookups.clone())),
            removed: job.removed.clone(),
        };
        if self.files.key.as_ref() == Some(&key) {
            let families = recipe.families(Phase::Evaluate);
            let readers = pipeline::needs_metadata(&self.files.items);
            let read = families.is_empty() || self.caches.meta.prefetch(&readers, &families, cancel, progress);
            return read.then_some(None);
        }
        let items = (*self.scan.items).clone();
        let (key, prepared, issue) = match pipeline::prepare(items, recipe, batch, &job.removed, cancel, progress) {
            Ok(prepared) => (Some(key), prepared?, None),
            Err(issue) => (None, Prepared::default(), Some(issue)),
        };
        self.files = Files {
            key,
            items: Arc::new(prepared.items),
            not_matching: prepared.not_matching,
            when_dropped: prepared.when.not_matching + prepared.when.missing,
            discovered: prepared.discovered,
        };
        Some(issue)
    }
}

/// Reports at most ten updates a second, and the last one.
fn throttled(generation: u64, on_progress: &(impl Fn(Progress) + Sync)) -> impl Fn(usize, usize) + Sync {
    let last = Mutex::new(Instant::now());
    move |done, total| {
        let mut last = last.lock().unwrap_or_else(PoisonError::into_inner);
        if done == total || last.elapsed() >= Duration::from_millis(100) {
            *last = Instant::now();
            on_progress(Progress { generation, done, total });
        }
    }
}

/// The recipe with the steps after `last_step` switched off.
fn partial(recipe: &Recipe, last_step: usize) -> Recipe {
    let mut recipe = recipe.clone();
    for i in last_step + 1..recipe.steps.len() {
        crate::recipe_edit::set_enabled(&mut recipe, i, false);
    }
    recipe
}

fn scan_options(inputs: &Inputs, recipe: &Recipe) -> ScanOptions {
    let f = &recipe.filter;
    ScanOptions {
        recursive: inputs.recursive || f.recursive.unwrap_or(false),
        max_depth: f.max_depth,
        include_hidden: inputs.hidden || f.hidden.unwrap_or(false),
        kind: f.kind.unwrap_or(KindFilter::Files),
        dirs_as_items: false,
    }
}

/// Parameter values for the batch: given values, else defaults. Missing or
/// invalid ones are left out, so the rows that use them show a problem.
fn param_values(recipe: &Recipe, given: &HashMap<String, String>) -> HashMap<String, Value> {
    let mut out = HashMap::new();
    for p in &recipe.params {
        let raw = given.get(&p.id).filter(|v| !v.is_empty()).or(p.default.as_ref());
        let Some(raw) = raw else { continue };
        let v = match p.kind {
            ParamKind::Text => Some(Value::Str(raw.clone())),
            ParamKind::Number => raw.trim().parse().ok().map(Value::Int),
        };
        if let Some(v) = v {
            out.insert(p.id.clone(), v);
        }
    }
    out
}

/// The values the recipe uses that some files lack: how many have each, of how
/// many.
fn coverage(items: &[Item], recipe: &Recipe, batch: &Batch) -> Vec<(String, usize, usize)> {
    let used = pipeline::used_meta_tokens(recipe);
    pipeline::coverage(items, batch, &used)
        .into_iter()
        .zip(&used)
        .filter(|(have, _)| *have < items.len())
        .map(|(have, name)| ((*name).to_owned(), have, items.len()))
        .collect()
}

/// 0 alone, 1 primary of a group, 2 companion.
fn role(candidate: &Candidate) -> u8 {
    match candidate.group {
        None => 0,
        Some(group) if group.role == Role::Primary => 1,
        Some(_) => 2,
    }
}

/// Leaves out the files in `paths`. A primary takes its companions along.
/// Returns which candidates are out.
fn exclude(candidates: &mut [Candidate], paths: &HashSet<PathBuf>) -> Vec<bool> {
    let mut excluded: Vec<bool> = candidates.iter().map(|c| paths.contains(&c.source)).collect();
    for (i, c) in candidates.iter().enumerate() {
        if c.group.is_some_and(|group| excluded.get(group.id as usize) == Some(&true)) {
            excluded[i] = true;
        }
    }
    for (c, _) in candidates.iter_mut().zip(&excluded).filter(|(_, out)| **out) {
        c.leave_out();
    }
    excluded
}

/// Gives candidates that are not left out the names typed for them: in the
/// folder the recipe chose (the file's own when the recipe failed for it),
/// checked like any other name. Returns which candidates got one.
fn name_by_hand(
    candidates: &mut [Candidate],
    excluded: &[bool],
    names: &HashMap<PathBuf, String>,
    rules: NameRules,
) -> Vec<bool> {
    let mut named = vec![false; candidates.len()];
    for (i, c) in candidates.iter_mut().enumerate() {
        let Some(name) = names.get(&c.source).filter(|_| !excluded[i]) else { continue };
        named[i] = true;
        let dir = c.target.as_ref().ok().and_then(|t| t.parent()).or(c.source.parent()).unwrap_or(Path::new(""));
        let problems = check_name(name, rules);
        c.target = if problems.is_empty() { Ok(dir.join(name)) } else { Err(problems) };
    }
    named
}

#[cfg(test)]
mod tests {
    use edict_engine::plan::Grouping;
    use edict_engine::recipe::parse;
    use edict_engine::{ItemKind, Problem};

    use super::*;

    /// A file in /in that goes to /out under the same name.
    fn candidate(name: &str) -> Candidate {
        Candidate::new(Path::new("/in").join(name), ItemKind::File, Ok(Path::new("/out").join(name)))
    }

    /// A raw photo with its sidecar, and a file on its own.
    fn group() -> Vec<Candidate> {
        let member = |name, role| Candidate { group: Some(Grouping { id: 0, role }), ..candidate(name) };
        vec![member("a.cr3", Role::Primary), member("a.xmp", Role::Sidecar), candidate("b.txt")]
    }

    #[test]
    fn a_partial_recipe_ends_after_its_last_step() {
        let steps = "[[step]]\ntype = \"number\"\n".repeat(3);
        let recipe = parse(&format!("schema = 1\nname = \"x\"\n{steps}")).unwrap().recipe;
        let on = |last| partial(&recipe, last).steps.iter().map(|s| s.enabled()).collect::<Vec<_>>();
        assert_eq!(on(0), [true, false, false]);
        assert_eq!(on(2), [true, true, true]);
    }

    #[test]
    fn a_primary_takes_its_companions_out_but_not_the_other_way() {
        let out = |names: &[&str]| {
            let mut candidates = group();
            let paths = names.iter().map(|n| Path::new("/in").join(n)).collect();
            let excluded = exclude(&mut candidates, &paths);
            for (c, out) in candidates.iter().zip(&excluded) {
                assert_eq!(c.target.as_ref() == Ok(&c.source), *out);
            }
            excluded
        };
        assert_eq!(out(&["a.cr3"]), [true, true, false]);
        assert_eq!(out(&["a.xmp"]), [false, true, false]);
        assert_eq!(out(&[]), [false, false, false]);
        assert_eq!(group().iter().map(role).collect::<Vec<_>>(), [1, 2, 0]);
    }

    #[test]
    fn typed_names_go_where_the_recipe_puts_the_file() {
        let mut candidates = group();
        candidates[2].target = Err(vec![Problem::EmptyName]);
        let names = |list: &[(&str, &str)]| {
            list.iter().map(|(file, name)| (Path::new("/in").join(file), (*name).to_owned())).collect()
        };
        let typed = names(&[("a.cr3", "x.cr3"), ("a.xmp", "x.xmp"), ("b.txt", "y.txt")]);
        let named = name_by_hand(&mut candidates, &[false, true, false], &typed, NameRules::Portable);
        assert_eq!(named, [true, false, true]);
        let targets: Vec<_> = candidates.iter().map(|c| c.target.clone().unwrap()).collect();
        assert_eq!(targets, ["/out/x.cr3", "/out/a.xmp", "/in/y.txt"].map(PathBuf::from));

        name_by_hand(&mut candidates, &[false; 3], &names(&[("b.txt", "a:b")]), NameRules::Portable);
        assert_eq!(candidates[2].target, Err(vec![Problem::InvalidChar { ch: ':' }]));
    }

    #[test]
    fn progress_is_reported_now_and_then_and_at_the_end() {
        let seen = Mutex::new(Vec::new());
        let on_progress = |p: Progress| seen.lock().unwrap().push(p.done);
        let progress = throttled(1, &on_progress);
        for done in 1..=50 {
            progress(done, 50);
        }
        drop(progress);
        assert_eq!(seen.into_inner().unwrap().last(), Some(&50));
    }

    #[test]
    fn params_fall_back_to_defaults() {
        let r = parse("schema = 1\nname = \"x\"\n[[param]]\nid = \"a\"\ndefault = \"d\"\n[[param]]\nid = \"n\"\ntype = \"number\"\n").unwrap().recipe;
        let mut given = HashMap::new();
        given.insert("n".to_owned(), "x".to_owned());
        let v = param_values(&r, &given);
        assert_eq!(v.get("a"), Some(&Value::Str("d".into())));
        assert!(!v.contains_key("n"));
    }
}
