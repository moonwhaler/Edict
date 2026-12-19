//! Background preview: scan the inputs, evaluate the recipe, plan. One
//! long-lived thread; a newer job cancels the running one. Planning reads
//! the disk through a shared cache, so recomputing on every keystroke costs
//! no I/O after the first pass.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};

use edict_engine::Item;
use edict_engine::companions::Role;
use edict_engine::fs::{CachedFs, Fs, RealFs};
use edict_engine::lookup::LookupDef;
use edict_engine::metadata::MetaSource;
use edict_engine::names::NameRules;
use edict_engine::pipeline::{Prepared, Trace, trace_item};
use edict_engine::plan::{Action, ConflictPolicy, Plan, build_with_policy_cancellable};
use edict_engine::recipe::{ParamKind, Phase, Recipe};
use edict_engine::scan::{KindFilter, ScanOptions, scan_cancellable};
use edict_engine::steps::Batch;
use edict_engine::value::Value;
use edict_meta::MetaCache;
use serde::{Deserialize, Serialize};

/// What the user added: files and folders as given, plus scan options.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Inputs {
    #[serde(with = "crate::persist::paths")]
    pub paths: Vec<PathBuf>,
    #[serde(default)]
    pub recursive: bool,
    #[serde(default)]
    pub hidden: bool,
}

#[derive(Clone)]
pub struct Job {
    pub generation: u64,
    /// A higher number than before: what was read from the disk is outdated.
    pub scan_epoch: u64,
    pub inputs: Arc<Inputs>,
    pub recipe: Arc<Recipe>,
    pub params: HashMap<String, String>,
    pub policy: ConflictPolicy,
    pub rules: NameRules,
    pub excluded: Arc<HashSet<PathBuf>>,
    /// Items taken out of the batch (they get no counter number).
    pub removed: Arc<HashSet<PathBuf>>,
    /// New names typed by hand, by source path. They replace the recipe's
    /// file name and are checked like any other name.
    pub manual: Arc<HashMap<PathBuf, String>>,
    /// The file the step editor's result line follows (the first row if none).
    pub focus: Option<PathBuf>,
    /// Workbench "stop here": steps after this index are not applied.
    pub stop_after: Option<usize>,
}

/// One file traced through the steps, for the step editor's result line.
#[derive(Debug, Clone)]
pub struct TraceResult {
    pub generation: u64,
    pub trace: Option<Trace>,
}

enum Msg {
    /// With the flag that stops it.
    Job(Box<Job>, Arc<AtomicBool>),
    /// Trace one file of the last preview again (the selection changed).
    Trace { generation: u64, path: PathBuf },
}

/// What a trace request needs from the last preview.
struct Last {
    generation: u64,
    items: Arc<Vec<Item>>,
    recipe: Arc<Recipe>,
    batch: Batch,
    eval: edict_engine::pipeline::Evaluation,
}

/// A finished preview. `rows` follow batch order.
pub struct Preview {
    pub generation: u64,
    /// The recipe the names were made with.
    pub recipe: Arc<Recipe>,
    pub plan: Plan,
    pub excluded: Vec<bool>,
    /// Per row: the new name was typed by hand.
    pub manual: Vec<bool>,
    /// Values the recipe uses that some files lack: (token, files that
    /// have it, files in all).
    pub coverage: Vec<(String, usize, usize)>,
    /// Per recipe step: files its condition left out; and how many files
    /// the steps ran for in all.
    pub skipped: Vec<usize>,
    pub evaluated: usize,
    /// Rows changed by the conflict policy (sorted).
    pub adjusted: Vec<usize>,
    pub not_matching: usize,
    pub hidden_skipped: usize,
    pub scan_errors: usize,
    /// Dropped by `[filter] when` (false, or a needed value missing).
    pub when_dropped: usize,
    /// Companions found on disk next to the inputs.
    pub discovered: usize,
    /// Per row: 0 alone, 1 primary of a group, 2 companion.
    pub roles: Vec<u8>,
    pub action: Action,
    /// The destination folder of a move or copy.
    pub dest: Option<PathBuf>,
    /// Why `[output] to` or the filter can't be applied (e.g. a parameter has
    /// no value). A filter that can't lists no files.
    pub error: Option<String>,
    /// The focused file through every step.
    pub trace: Option<Trace>,
    /// Built with "stop here" set: only a partial recipe, never renamed.
    pub stop_after: Option<usize>,
}

/// Progress of a long preview stage (reading metadata).
#[derive(Debug, Clone, Copy)]
pub struct Progress {
    pub generation: u64,
    pub done: usize,
    pub total: usize,
}

/// What was read from the disk, shared by all workers.
pub struct Caches {
    pub fs: Arc<CachedFs>,
    pub meta: Arc<MetaCache>,
    /// The scan epoch the content belongs to.
    epoch: Mutex<u64>,
}

impl Caches {
    pub fn new() -> Arc<Self> {
        let fs = Arc::new(CachedFs::new(Arc::new(RealFs)));
        let meta = Arc::new(MetaCache::new(fs.clone()));
        Arc::new(Self { fs, meta, epoch: Mutex::new(0) })
    }

    /// Forgets what was read before `epoch`.
    fn advance(&self, epoch: u64) {
        let mut current = self.epoch.lock().unwrap_or_else(PoisonError::into_inner);
        if epoch > *current {
            self.fs.invalidate_all();
            *current = epoch;
        }
    }
}

pub struct Worker {
    tx: Sender<Msg>,
    /// Stops the newest job.
    cancel: RefCell<Arc<AtomicBool>>,
    pub meta: Arc<MetaCache>,
}

impl Worker {
    #[cfg(test)]
    pub fn spawn(caches: Arc<Caches>, on_result: impl Fn(Preview) + Send + 'static) -> Self {
        Self::spawn_with_progress(caches, on_result, |_| {}, |_| {})
    }

    pub fn spawn_with_progress(
        caches: Arc<Caches>,
        on_result: impl Fn(Preview) + Send + 'static,
        on_progress: impl Fn(Progress) + Send + Sync + 'static,
        on_trace: impl Fn(TraceResult) + Send + 'static,
    ) -> Self {
        let (tx, rx) = channel::<Msg>();
        let meta = caches.meta.clone();
        std::thread::Builder::new()
            .name("preview".into())
            .spawn(move || run(rx, &caches, on_result, on_progress, on_trace))
            .expect("spawn preview thread");
        Self { tx, cancel: RefCell::default(), meta }
    }

    /// Queues a job; the job in progress stops at its next check.
    pub fn submit(&self, job: Job) {
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel.replace(cancel.clone()).store(true, Ordering::Relaxed);
        let _ = self.tx.send(Msg::Job(Box::new(job), cancel));
    }

    /// Traces `path` through the steps of the last preview (cheap: one file).
    pub fn trace(&self, generation: u64, path: PathBuf) {
        let _ = self.tx.send(Msg::Trace { generation, path });
    }

    /// Stops the job in progress (e.g. a long metadata read) without a new one.
    pub fn cancel(&self) {
        self.cancel.borrow().store(true, Ordering::Relaxed);
    }
}

type ScanKey = (u64, Arc<Inputs>, String);

/// Everything the prepared batch depends on.
#[derive(PartialEq)]
struct PrepKey {
    /// The scan its files come from.
    scan: u64,
    /// The filter and the companions, as recipe text.
    recipe: String,
    /// What the filter's condition can refer to, when there is one.
    when: Option<(HashMap<String, Value>, Vec<LookupDef>)>,
    removed: Arc<HashSet<PathBuf>>,
}

/// The prepared batch (grouped, filtered) for one scan, filter and removal set.
struct PrepCache {
    key: Option<PrepKey>,
    items: Arc<Vec<Item>>,
    not_matching: usize,
    when_dropped: usize,
    discovered: usize,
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
pub fn param_values(recipe: &Recipe, given: &HashMap<String, String>) -> HashMap<String, Value> {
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

struct ScanCache {
    key: Option<ScanKey>,
    generation: u64,
    items: Arc<Vec<Item>>,
    hidden_skipped: usize,
    errors: usize,
}

fn run(
    rx: Receiver<Msg>,
    caches: &Caches,
    on_result: impl Fn(Preview),
    on_progress: impl Fn(Progress) + Sync,
    on_trace: impl Fn(TraceResult),
) {
    let Caches { fs, meta, .. } = caches;
    let mut last_eval: Option<Last> = None;
    let mut cache = ScanCache { key: None, generation: 0, items: Arc::new(Vec::new()), hidden_skipped: 0, errors: 0 };
    let mut prep =
        PrepCache { key: None, items: Arc::new(Vec::new()), not_matching: 0, when_dropped: 0, discovered: 0 };
    let timing = std::env::var_os("EDICT_DEBUG_TIMING").is_some();
    while let Ok(msg) = rx.recv() {
        let (mut job, mut cancel) = match msg {
            Msg::Job(job, cancel) => (*job, cancel),
            Msg::Trace { generation, path } => {
                if let Some(l) = last_eval.as_ref().filter(|l| l.generation == generation) {
                    let trace = trace_item(&l.items, &l.eval, &l.recipe, &l.batch, &path);
                    on_trace(TraceResult { generation, trace });
                }
                continue;
            }
        };
        let started = std::time::Instant::now();
        while let Ok(newer) = rx.try_recv() {
            match newer {
                Msg::Job(newer, flag) => (job, cancel) = (*newer, flag),
                Msg::Trace { path, .. } => job.focus = Some(path),
            }
        }
        if let Some(k) = job.stop_after {
            let mut r = (*job.recipe).clone();
            for i in (k + 1)..r.steps.len() {
                crate::recipe_edit::set_enabled(&mut r, i, false);
            }
            job.recipe = Arc::new(r);
        }

        let opts = scan_options(&job.inputs, &job.recipe);
        let key = (job.scan_epoch, job.inputs.clone(), format!("{opts:?}"));
        caches.advance(job.scan_epoch);
        if cache.key.as_ref() != Some(&key) {
            let Some(scanned) = scan_cancellable(&job.inputs.paths, &opts, &cancel) else { continue };
            cache = ScanCache {
                key: Some(key),
                generation: cache.generation + 1,
                items: Arc::new(scanned.items),
                hidden_skipped: scanned.hidden_skipped,
                errors: scanned.errors.len(),
            };
        }

        let params = param_values(&job.recipe, &job.params);
        let (output, mut error) = match job.recipe.output_target(&params, None) {
            Ok(o) => (o, None),
            Err(e) => (Default::default(), Some(e)),
        };
        let batch = Batch {
            params,
            rules: job.rules,
            fs: fs.clone() as Arc<dyn Fs>,
            meta: Some(meta.clone() as Arc<dyn MetaSource>),
            output,
            ..Default::default()
        };
        let generation = job.generation;
        let last = Mutex::new(std::time::Instant::now());
        let progress = |done: usize, total: usize| {
            // At most ten updates a second reach the UI.
            let mut l = last.lock().unwrap_or_else(PoisonError::into_inner);
            if done == total || l.elapsed() >= std::time::Duration::from_millis(100) {
                *l = std::time::Instant::now();
                on_progress(Progress { generation, done, total });
            }
        };
        let prep_key = PrepKey {
            scan: cache.generation,
            recipe: format!(
                "{}\n{}",
                toml::to_string(&job.recipe.filter).unwrap_or_default(),
                toml::to_string(&job.recipe.companions).unwrap_or_default()
            ),
            when: job.recipe.filter.when.is_some().then(|| (batch.params.clone(), job.recipe.lookups.clone())),
            removed: job.removed.clone(),
        };
        let hit = prep.key.as_ref() == Some(&prep_key);
        if hit {
            let fams = job.recipe.families(Phase::Evaluate);
            let readers = edict_engine::pipeline::needs_metadata(&prep.items);
            if !fams.is_empty() && !meta.prefetch(&readers, &fams, &cancel, &progress) {
                continue;
            }
        } else {
            let prepared = edict_engine::pipeline::prepare(
                (*cache.items).clone(),
                &job.recipe,
                &batch,
                &job.removed,
                &cancel,
                &progress,
            );
            let (key, p) = match prepared {
                Ok(Some(p)) => (Some(prep_key), p),
                Ok(None) => continue,
                // Which files the recipe is for is not known.
                Err(e) => {
                    error = Some(e);
                    (None, Prepared::default())
                }
            };
            prep = PrepCache {
                key,
                items: Arc::new(p.items),
                not_matching: p.not_matching,
                when_dropped: p.when.not_matching + p.when.missing,
                discovered: p.discovered,
            };
        }
        let items = prep.items.clone();
        let Some(mut eval) = edict_engine::pipeline::evaluate_cancellable(&items, &job.recipe, &batch, &cancel) else {
            continue;
        };
        let used = edict_engine::pipeline::used_meta_tokens(&job.recipe);
        let coverage: Vec<(String, usize, usize)> = edict_engine::pipeline::coverage(&items, &batch, &used)
            .into_iter()
            .zip(&used)
            .filter(|(have, _)| *have < items.len())
            .map(|(have, name)| ((*name).to_owned(), have, items.len()))
            .collect();
        let skipped = eval.skipped.clone();
        let evaluated = items.iter().filter(|i| !i.group.as_ref().is_some_and(|g| g.is_companion())).count();
        let focus = job.focus.clone().or_else(|| eval.order.first().map(|&i| items[i].path.clone()));
        let trace = focus.and_then(|f| trace_item(&items, &eval, &job.recipe, &batch, &f));
        let mut cands = std::mem::take(&mut eval.candidates);
        // An excluded primary takes its companions along.
        let mut excluded: Vec<bool> = eval.order.iter().map(|&i| job.excluded.contains(&items[i].path)).collect();
        for i in 0..cands.len() {
            if let Some(g) = cands[i].group
                && excluded.get(g.id as usize).copied().unwrap_or(false)
            {
                excluded[i] = true;
            }
        }
        let roles: Vec<u8> = cands
            .iter()
            .map(|c| match c.group {
                None => 0,
                Some(g) if g.role == Role::Primary => 1,
                Some(_) => 2,
            })
            .collect();
        for (c, &x) in cands.iter_mut().zip(&excluded) {
            if x {
                c.target = Ok(c.source.clone());
                // Excluded rows stay where they are, whatever the mode.
                c.action = Action::Rename;
            }
        }
        // Names typed by hand: in the folder the recipe chose (the file's own
        // when the recipe failed for it), checked like any other name.
        let mut manual = vec![false; cands.len()];
        for (i, c) in cands.iter_mut().enumerate() {
            let Some(name) = job.manual.get(&c.source).filter(|_| !excluded[i]) else { continue };
            manual[i] = true;
            let dir =
                c.target.as_ref().ok().and_then(|t| t.parent()).or(c.source.parent()).map(std::path::Path::to_path_buf);
            let problems = edict_engine::names::check_name(name, job.rules);
            c.target = if problems.is_empty() { Ok(dir.unwrap_or_default().join(name)) } else { Err(problems) };
        }
        let Some((plan, adjusted)) = build_with_policy_cancellable(&**fs, &cands, job.policy, &cancel) else {
            continue;
        };
        if timing {
            eprintln!(
                "preview #{}: {} items, {:.1} ms",
                job.generation,
                items.len(),
                started.elapsed().as_secs_f64() * 1e3
            );
        }
        let action = batch.output.action;
        let dest = batch.output.dest.clone();
        last_eval =
            Some(Last { generation: job.generation, items: items.clone(), recipe: job.recipe.clone(), batch, eval });
        on_result(Preview {
            trace,
            stop_after: job.stop_after,
            generation: job.generation,
            recipe: job.recipe,
            plan,
            excluded,
            manual,
            coverage,
            skipped,
            evaluated,
            adjusted,
            not_matching: prep.not_matching,
            hidden_skipped: cache.hidden_skipped,
            scan_errors: cache.errors,
            when_dropped: prep.when_dropped,
            discovered: prep.discovered,
            roles,
            action,
            dest,
            error,
        });
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use edict_engine::plan::RowStatus;
    use edict_engine::recipe;

    use super::*;

    fn job(dir: &std::path::Path, recipe: &str, generation: u64) -> Job {
        Job {
            generation,
            scan_epoch: 0,
            inputs: Arc::new(Inputs { paths: vec![dir.to_path_buf()], ..Default::default() }),
            recipe: Arc::new(recipe::parse(recipe).unwrap().recipe),
            params: HashMap::new(),
            policy: ConflictPolicy::Fail,
            rules: NameRules::CurrentOs,
            excluded: Arc::new(HashSet::new()),
            manual: Arc::new(HashMap::new()),
            removed: Arc::new(HashSet::new()),
            focus: None,
            stop_after: None,
        }
    }

    #[test]
    fn stop_after_previews_a_partial_recipe() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "x").unwrap();
        let (tx, rx) = channel();
        let w = Worker::spawn(Caches::new(), move |p| {
            let _ = tx.send(p);
        });
        let r = "schema = 1\nname = \"x\"\n[[step]]\ntype = \"case\"\nmode = \"upper\"\n[[step]]\ntype = \"number\"\n";
        let mut j = job(dir.path(), r, 1);
        j.stop_after = Some(0);
        let recipe = j.recipe.clone();
        w.submit(j);
        let p = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(p.stop_after, Some(0));
        let target = p.plan.rows[0].target.as_ref().unwrap();
        assert_eq!(target.file_name().unwrap(), "A.txt", "the number step is not applied");
        assert!(recipe.steps[1].enabled(), "the recipe itself is unchanged");
        let t = p.trace.unwrap();
        assert_eq!(t.steps[1].state, edict_engine::pipeline::TraceState::Disabled);
    }

    #[test]
    fn traces_the_focused_file_and_follows_the_selection() {
        let dir = tempfile::tempdir().unwrap();
        for n in ["a.txt", "b.txt"] {
            std::fs::write(dir.path().join(n), "x").unwrap();
        }
        let (tx, rx) = channel();
        let (ttx, trx) = channel();
        let w = Worker::spawn_with_progress(
            Caches::new(),
            move |p| {
                let _ = tx.send(p);
            },
            |_| {},
            move |t| {
                let _ = ttx.send(t);
            },
        );
        let r = "schema = 1\nname = \"x\"\n[[step]]\ntype = \"case\"\nmode = \"upper\"\n[[step]]\ntype = \"number\"\n";
        w.submit(job(dir.path(), r, 1));
        let p = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let t = p.trace.unwrap();
        assert_eq!(t.before, "a.txt", "no selection: the first row");
        let after: Vec<_> = t.steps.iter().map(|s| s.state.clone()).collect();
        use edict_engine::pipeline::TraceState;
        assert_eq!(after, [TraceState::Done("A.txt".into()), TraceState::Done("1 A.txt".into())]);

        w.trace(1, dir.path().join("b.txt"));
        let t = trx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(t.generation, 1);
        let t = t.trace.unwrap();
        assert_eq!(t.steps[1].state, TraceState::Done("2 B.txt".into()));
        // An outdated request is ignored.
        w.trace(0, dir.path().join("b.txt"));
        assert!(trx.recv_timeout(Duration::from_millis(300)).is_err());
    }

    #[test]
    fn previews_newest_job_with_exclusions() {
        let dir = tempfile::tempdir().unwrap();
        for n in ["a_1.txt", "b_2.txt"] {
            std::fs::write(dir.path().join(n), "x").unwrap();
        }
        let (tx, rx) = channel();
        let w = Worker::spawn(Caches::new(), move |p| {
            let _ = tx.send(p);
        });
        let r = "schema = 1\nname = \"x\"\n[[step]]\ntype = \"replace\"\nfind = \"_\"\nreplace = \" \"\n";
        w.submit(job(dir.path(), r, 1));
        let p = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(p.generation, 1);
        assert_eq!(p.plan.change_count(), 2);

        let mut j = job(dir.path(), r, 2);
        let a = edict_engine::scan::canonicalize(dir.path()).unwrap().join("a_1.txt");
        j.excluded = Arc::new(HashSet::from([a]));
        w.submit(j);
        let p = loop {
            let p = rx.recv_timeout(Duration::from_secs(10)).unwrap();
            if p.generation == 2 {
                break p;
            }
        };
        assert_eq!(p.plan.change_count(), 1);
        assert_eq!(p.excluded, vec![true, false]);
        assert_eq!(p.plan.rows[0].status, RowStatus::Unchanged);
    }

    fn names(p: &Preview) -> Vec<String> {
        p.plan.rows.iter().map(|r| r.source.file_name().unwrap().to_string_lossy().into_owned()).collect()
    }

    /// The result for `generation`; earlier ones may come first or never.
    fn result(rx: &Receiver<Preview>, generation: u64) -> Preview {
        loop {
            let p = rx.recv_timeout(Duration::from_secs(10)).unwrap();
            if p.generation == generation {
                return p;
            }
        }
    }

    #[test]
    fn the_filter_follows_the_parameters_and_lookup_tables_it_reads() {
        let dir = tempfile::tempdir().unwrap();
        for n in ["a.txt", "b.txt"] {
            std::fs::write(dir.path().join(n), "x").unwrap();
        }
        let (tx, rx) = channel();
        let w = Worker::spawn(Caches::new(), move |p| {
            let _ = tx.send(p);
        });
        let by_param =
            "schema = 1\nname = \"x\"\n[[param]]\nid = \"who\"\ndefault = \"a\"\n[filter]\nwhen = \"stem == $who\"\n";
        w.submit(job(dir.path(), by_param, 1));
        assert_eq!(names(&result(&rx, 1)), ["a.txt"]);
        w.submit(Job { params: HashMap::from([("who".into(), "b".into())]), ..job(dir.path(), by_param, 2) });
        assert_eq!(names(&result(&rx, 2)), ["b.txt"]);
        for (generation, name) in [(3, "a"), (4, "b")] {
            let by_table = format!(
                "schema = 1\nname = \"x\"\n[[lookup]]\nname = \"t\"\nentries = {{ {name} = \"yes\" }}\n[filter]\nwhen = \"stem|lookup('t') == 'yes'\"\n"
            );
            w.submit(job(dir.path(), &by_table, generation));
            assert_eq!(names(&result(&rx, generation)), [format!("{name}.txt")]);
        }
    }

    #[test]
    fn a_filter_that_can_not_be_applied_says_why() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "x").unwrap();
        let (tx, rx) = channel();
        let w = Worker::spawn(Caches::new(), move |p| {
            let _ = tx.send(p);
        });
        for (generation, when) in [(1, "modified >= '2024-7-1'"), (2, "modified >= $since")] {
            let recipe = format!(
                "schema = 1\nname = \"x\"\n[[param]]\nid = \"since\"\ndefault = \"2024-7-1\"\n[filter]\nwhen = \"{when}\"\n"
            );
            w.submit(job(dir.path(), &recipe, generation));
            let p = result(&rx, generation);
            assert!(p.error.unwrap().contains("unreadable date \"2024-7-1\""), "{when}");
            assert!(p.plan.rows.is_empty());
        }
    }

    const PLAIN: &str = "schema = 1\nname = \"x\"\n[[step]]\ntype = \"number\"\n";

    #[test]
    fn a_rescan_is_not_lost_when_a_newer_job_replaces_it() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..3000 {
            std::fs::write(dir.path().join(format!("{i}.txt")), "").unwrap();
        }
        let (tx, rx) = channel();
        let w = Worker::spawn(Caches::new(), move |p| {
            let _ = tx.send(p);
        });
        w.submit(job(dir.path(), PLAIN, 1));
        assert!(names(&result(&rx, 1)).contains(&"0.txt".to_owned()));
        // Replaced before it starts, while it scans, and by many jobs.
        let mut generation = 1;
        for (round, (pause, edits)) in [(0, 1), (1, 1), (3, 1), (0, 40)].into_iter().enumerate() {
            let epoch = round as u64 + 1;
            let name = |r: usize| dir.path().join(if r == 0 { "0.txt".into() } else { format!("renamed {r}") });
            std::fs::rename(name(round), name(round + 1)).unwrap();
            for edit in 0..=edits {
                generation += 1;
                w.submit(Job { scan_epoch: epoch, ..job(dir.path(), PLAIN, generation) });
                if edit == 0 {
                    std::thread::sleep(Duration::from_millis(pause));
                }
            }
            let listed = names(&result(&rx, generation));
            assert!(listed.contains(&format!("renamed {}", round + 1)), "round {round}");
            assert_eq!(listed.len(), 3000);
        }
    }

    #[test]
    fn a_cancelled_job_stays_cancelled_and_the_next_one_runs() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a"), "").unwrap();
        let (tx, rx) = channel();
        let w = Worker::spawn(Caches::new(), move |p| {
            let _ = tx.send(p.generation);
        });
        for generation in 0..200 {
            w.submit(job(dir.path(), PLAIN, generation));
            if generation % 2 == 0 {
                w.cancel();
            } else {
                // The newest job is never mistaken for the cancelled one.
                while rx.recv_timeout(Duration::from_secs(10)).unwrap() != generation {}
            }
        }
    }

    #[test]
    fn workers_share_what_they_read_and_when_it_is_outdated() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a"), "x").unwrap();
        let caches = Caches::new();
        let spawn = || {
            let (tx, rx) = channel();
            let w = Worker::spawn(caches.clone(), move |p| {
                let _ = tx.send(p);
            });
            (w, rx)
        };
        let ((main, main_rx), (trials, trials_rx)) = (spawn(), spawn());
        let at = |scan_epoch, generation| Job { scan_epoch, ..job(dir.path(), PLAIN, generation) };
        for (w, rx) in [(&main, &main_rx), (&trials, &trials_rx)] {
            w.submit(at(0, 1));
            assert_eq!(names(&result(rx, 1)), ["a"]);
        }
        std::fs::rename(dir.path().join("a"), dir.path().join("b")).unwrap();
        main.submit(at(1, 2));
        assert_eq!(names(&result(&main_rx, 2)), ["b"]);
        trials.submit(at(1, 2));
        let p = result(&trials_rx, 2);
        assert_eq!(names(&p), ["b"]);
        assert!(p.plan.is_clean(), "{:?}", p.plan.rows);
    }

    /// Run with: cargo test --release -p edict-app -- --ignored warm_preview
    #[test]
    #[ignore = "performance check, needs a release build"]
    fn warm_preview_100k() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..100_000 {
            std::fs::write(dir.path().join(format!("{i:06}_track_name.flac")), "").unwrap();
        }
        let (tx, rx) = channel();
        let w = Worker::spawn(Caches::new(), move |p| {
            let _ = tx.send((p.generation, std::time::Instant::now()));
        });
        let r = "schema = 1\nname = \"x\"\n[[step]]\ntype = \"template\"\npattern = \"{n:auto} - {stem|replace('_', ' ')|title} ({modified:%Y})\"\n";
        let mut times = Vec::new();
        for g in 1..=4 {
            let t = std::time::Instant::now();
            w.submit(job(dir.path(), r, g));
            let (got, at) = rx.recv_timeout(Duration::from_secs(60)).unwrap();
            assert_eq!(got, g);
            times.push(at.duration_since(t));
        }
        eprintln!("cold {:?}, warm {:?}", times[0], &times[1..]);
        assert!(times[1..].iter().all(|d| d.as_millis() < 400), "{times:?}");
    }

    #[test]
    fn companions_copy_mode_and_progress() {
        let dir = tempfile::tempdir().unwrap();
        for n in ["IMG_1.jpg", "IMG_1.xmp", "IMG_2.jpg"] {
            std::fs::write(dir.path().join(n), "x").unwrap();
        }
        let out = dir.path().join("out");
        let (tx, rx) = channel();
        let (ptx, prx) = channel();
        let w = Worker::spawn_with_progress(
            Caches::new(),
            move |p| {
                let _ = tx.send(p);
            },
            move |p| {
                let _ = ptx.send(p);
            },
            |_| {},
        );
        let r = format!(
            "schema = 1\nname = \"x\"\n[companions]\n[filter]\nextensions = [\"jpg\"]\n[output]\nmode = \"copy\"\nto = {:?}\n[[step]]\ntype = \"template\"\npattern = \"Trip {{n}} {{hash.crc32}}\"\n",
            out.display().to_string()
        );
        w.submit(job(dir.path(), &r, 1));
        let p = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(p.action, Action::Copy);
        assert_eq!(p.roles, vec![1, 2, 0]);
        let names: Vec<String> = p
            .plan
            .rows
            .iter()
            .map(|r| r.target.as_ref().unwrap().file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["Trip 1 8cdc1683.jpg", "Trip 1 8cdc1683.xmp", "Trip 2 8cdc1683.jpg"]);
        assert!(p.plan.is_clean(), "{:?}", p.plan.rows);
        // Hashing reported progress up to the end.
        let last = prx.try_iter().last().unwrap();
        assert_eq!((last.done, last.total), (2, 2));
    }

    #[test]
    fn params_fall_back_to_defaults() {
        let r = recipe::parse("schema = 1\nname = \"x\"\n[[param]]\nid = \"a\"\ndefault = \"d\"\n[[param]]\nid = \"n\"\ntype = \"number\"\n").unwrap().recipe;
        let mut given = HashMap::new();
        given.insert("n".to_owned(), "x".to_owned());
        let v = param_values(&r, &given);
        assert_eq!(v.get("a"), Some(&Value::Str("d".into())));
        assert!(!v.contains_key("n"));
    }
}
