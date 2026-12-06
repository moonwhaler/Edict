//! Background preview: scan the inputs, evaluate the recipe, plan. One
//! long-lived thread; a newer job cancels the running one. Planning reads
//! the disk through a shared cache, so recomputing on every keystroke costs
//! no I/O after the first pass.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

use edict_engine::Item;
use edict_engine::companions::Role;
use edict_engine::fs::{CachedFs, Fs, RealFs};
use edict_engine::metadata::MetaSource;
use edict_engine::names::NameRules;
use edict_engine::pipeline::{Trace, trace_item};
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
    pub paths: Vec<PathBuf>,
    #[serde(default)]
    pub recursive: bool,
    #[serde(default)]
    pub hidden: bool,
}

#[derive(Clone)]
pub struct Job {
    pub generation: u64,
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
    /// Scan again even if inputs and filter did not change (e.g. after a run).
    pub rescan: bool,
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
    Job(Box<Job>),
    /// Trace one file of the last preview again (the selection changed).
    Trace {
        generation: u64,
        path: PathBuf,
    },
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
    /// `[output] to` could not be resolved (e.g. a parameter has no value).
    pub output_error: Option<String>,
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

pub struct Worker {
    tx: Sender<Msg>,
    cancel: Arc<AtomicBool>,
    pub fs: Arc<CachedFs>,
    pub meta: Arc<MetaCache>,
}

impl Worker {
    #[cfg(test)]
    pub fn spawn(on_result: impl Fn(Preview) + Send + 'static) -> Self {
        Self::spawn_with_progress(on_result, |_| {}, |_| {})
    }

    pub fn spawn_with_progress(
        on_result: impl Fn(Preview) + Send + 'static,
        on_progress: impl Fn(Progress) + Send + Sync + 'static,
        on_trace: impl Fn(TraceResult) + Send + 'static,
    ) -> Self {
        let (tx, rx) = channel::<Msg>();
        let cancel = Arc::new(AtomicBool::new(false));
        let fs = Arc::new(CachedFs::new(Arc::new(RealFs)));
        let meta = Arc::new(MetaCache::new(fs.clone()));
        let (c, f, m) = (cancel.clone(), fs.clone(), meta.clone());
        std::thread::Builder::new()
            .name("preview".into())
            .spawn(move || run(rx, c, f, m, on_result, on_progress, on_trace))
            .expect("spawn preview thread");
        Self { tx, cancel, fs, meta }
    }

    /// Queues a job; the job in progress stops at its next check.
    pub fn submit(&self, job: Job) {
        self.cancel.store(true, Ordering::SeqCst);
        let _ = self.tx.send(Msg::Job(Box::new(job)));
    }

    /// Traces `path` through the steps of the last preview (cheap: one file).
    pub fn trace(&self, generation: u64, path: PathBuf) {
        let _ = self.tx.send(Msg::Trace { generation, path });
    }

    /// Stops the job in progress (e.g. a long metadata read) without a new one.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
}

type ScanKey = (Inputs, String);

/// The prepared batch (grouped, filtered) for one scan, filter and removal set.
struct PrepCache {
    key: Option<(u64, String, Arc<HashSet<PathBuf>>)>,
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
    cancel: Arc<AtomicBool>,
    fs: Arc<CachedFs>,
    meta: Arc<MetaCache>,
    on_result: impl Fn(Preview),
    on_progress: impl Fn(Progress) + Sync,
    on_trace: impl Fn(TraceResult),
) {
    let mut last_eval: Option<Last> = None;
    let mut cache = ScanCache { key: None, generation: 0, items: Arc::new(Vec::new()), hidden_skipped: 0, errors: 0 };
    let mut prep =
        PrepCache { key: None, items: Arc::new(Vec::new()), not_matching: 0, when_dropped: 0, discovered: 0 };
    let timing = std::env::var_os("EDICT_DEBUG_TIMING").is_some();
    while let Ok(msg) = rx.recv() {
        let mut job = match msg {
            Msg::Job(job) => *job,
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
                Msg::Job(newer) => job = *newer,
                Msg::Trace { path, .. } => job.focus = Some(path),
            }
        }
        cancel.store(false, Ordering::SeqCst);
        if let Some(k) = job.stop_after {
            let mut r = (*job.recipe).clone();
            for i in (k + 1)..r.steps.len() {
                crate::recipe_edit::set_enabled(&mut r, i, false);
            }
            job.recipe = Arc::new(r);
        }

        let opts = scan_options(&job.inputs, &job.recipe);
        let key = ((*job.inputs).clone(), format!("{opts:?}"));
        if job.rescan || cache.key.as_ref() != Some(&key) {
            if job.rescan {
                fs.invalidate_all();
            }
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
        let (output, output_error) = match job.recipe.output_target(&params, None) {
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
        let last = std::sync::Mutex::new(std::time::Instant::now());
        let progress = |done: usize, total: usize| {
            // At most ten updates a second reach the UI.
            let mut l = last.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if done == total || l.elapsed() >= std::time::Duration::from_millis(100) {
                *l = std::time::Instant::now();
                on_progress(Progress { generation, done, total });
            }
        };
        let prep_key = (
            cache.generation,
            format!(
                "{}\n{}",
                toml::to_string(&job.recipe.filter).unwrap_or_default(),
                toml::to_string(&job.recipe.companions).unwrap_or_default()
            ),
            job.removed.clone(),
        );
        let hit = prep.key.as_ref().is_some_and(|k| k.0 == prep_key.0 && k.1 == prep_key.1 && *k.2 == *prep_key.2);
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
            let Ok(Some(p)) = prepared else {
                if prepared.is_err() {
                    // An invalid filter blocks running (recipe check); show nothing filtered.
                    prep.key = None;
                }
                continue;
            };
            prep = PrepCache {
                key: Some(prep_key),
                items: Arc::new(p.items),
                not_matching: p.not_matching,
                when_dropped: p.when.not_matching + p.when.missing,
                discovered: p.discovered,
            };
        }
        let items = prep.items.clone();
        let Some(eval) = edict_engine::pipeline::evaluate_cancellable(&items, &job.recipe, &batch, &cancel) else {
            continue;
        };
        let mut eval = eval;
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
        let Some((plan, adjusted)) = build_with_policy_cancellable(&*fs, &cands, job.policy, &cancel) else {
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
            output_error,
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
            inputs: Arc::new(Inputs { paths: vec![dir.to_path_buf()], ..Default::default() }),
            recipe: Arc::new(recipe::parse(recipe).unwrap().recipe),
            params: HashMap::new(),
            policy: ConflictPolicy::Fail,
            rules: NameRules::CurrentOs,
            excluded: Arc::new(HashSet::new()),
            manual: Arc::new(HashMap::new()),
            removed: Arc::new(HashSet::new()),
            rescan: false,
            focus: None,
            stop_after: None,
        }
    }

    #[test]
    fn stop_after_previews_a_partial_recipe() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "x").unwrap();
        let (tx, rx) = channel();
        let w = Worker::spawn(move |p| {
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
        let w = Worker::spawn(move |p| {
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

    /// Run with: cargo test --release -p edict-app -- --ignored warm_preview
    #[test]
    #[ignore = "performance check, needs a release build"]
    fn warm_preview_100k() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..100_000 {
            std::fs::write(dir.path().join(format!("{i:06}_track_name.flac")), "").unwrap();
        }
        let (tx, rx) = channel();
        let w = Worker::spawn(move |p| {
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
