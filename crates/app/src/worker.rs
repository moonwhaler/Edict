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
use edict_engine::fs::{CachedFs, Fs, RealFs};
use edict_engine::names::NameRules;
use edict_engine::plan::{ConflictPolicy, Plan, build_with_policy_cancellable};
use edict_engine::recipe::{ParamKind, Recipe};
use edict_engine::scan::{KindFilter, ScanOptions, scan_cancellable};
use edict_engine::steps::Batch;
use edict_engine::value::Value;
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
    /// Scan again even if inputs and filter did not change (e.g. after a run).
    pub rescan: bool,
}

/// A finished preview. `rows` follow batch order.
pub struct Preview {
    pub generation: u64,
    pub plan: Plan,
    pub excluded: Vec<bool>,
    /// Rows changed by the conflict policy (sorted).
    pub adjusted: Vec<usize>,
    pub not_matching: usize,
    pub hidden_skipped: usize,
    pub scan_errors: usize,
}

pub struct Worker {
    tx: Sender<Job>,
    cancel: Arc<AtomicBool>,
    pub fs: Arc<CachedFs>,
}

impl Worker {
    pub fn spawn(on_result: impl Fn(Preview) + Send + 'static) -> Self {
        let (tx, rx) = channel::<Job>();
        let cancel = Arc::new(AtomicBool::new(false));
        let fs = Arc::new(CachedFs::new(Arc::new(RealFs)));
        let (c, f) = (cancel.clone(), fs.clone());
        std::thread::Builder::new()
            .name("preview".into())
            .spawn(move || run(rx, c, f, on_result))
            .expect("spawn preview thread");
        Self { tx, cancel, fs }
    }

    /// Queues a job; the job in progress stops at its next check.
    pub fn submit(&self, job: Job) {
        self.cancel.store(true, Ordering::SeqCst);
        let _ = self.tx.send(job);
    }
}

type ScanKey = (Inputs, String);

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
    items: Arc<Vec<Item>>,
    not_matching: usize,
    hidden_skipped: usize,
    errors: usize,
}

fn run(rx: Receiver<Job>, cancel: Arc<AtomicBool>, fs: Arc<CachedFs>, on_result: impl Fn(Preview)) {
    let mut cache = ScanCache { key: None, items: Arc::new(Vec::new()), not_matching: 0, hidden_skipped: 0, errors: 0 };
    let timing = std::env::var_os("EDICT_DEBUG_TIMING").is_some();
    while let Ok(mut job) = rx.recv() {
        let started = std::time::Instant::now();
        while let Ok(newer) = rx.try_recv() {
            job = newer;
        }
        cancel.store(false, Ordering::SeqCst);

        let filter_key = toml::to_string(&job.recipe.filter).unwrap_or_default();
        let key = ((*job.inputs).clone(), filter_key);
        if job.rescan || cache.key.as_ref() != Some(&key) {
            if job.rescan {
                fs.invalidate_all();
            }
            let opts = scan_options(&job.inputs, &job.recipe);
            let Some(mut scanned) = scan_cancellable(&job.inputs.paths, &opts, &cancel) else { continue };
            let not_matching = job.recipe.filter.retain(&mut scanned.items).unwrap_or(0);
            cache = ScanCache {
                key: Some(key),
                items: Arc::new(scanned.items),
                not_matching,
                hidden_skipped: scanned.hidden_skipped,
                errors: scanned.errors.len(),
            };
        }

        let batch = Batch {
            params: param_values(&job.recipe, &job.params),
            rules: job.rules,
            fs: fs.clone() as Arc<dyn Fs>,
            ..Default::default()
        };
        let items = if job.removed.is_empty() {
            cache.items.clone()
        } else {
            Arc::new(cache.items.iter().filter(|i| !job.removed.contains(&i.path)).cloned().collect())
        };
        let Some(eval) = edict_engine::pipeline::evaluate_cancellable(&items, &job.recipe, &batch, &cancel) else {
            continue;
        };
        let mut cands = eval.candidates;
        let excluded: Vec<bool> = eval.order.iter().map(|&i| job.excluded.contains(&items[i].path)).collect();
        for (c, &x) in cands.iter_mut().zip(&excluded) {
            if x {
                c.target = Ok(c.source.clone());
            }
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
        on_result(Preview {
            generation: job.generation,
            plan,
            excluded,
            adjusted,
            not_matching: cache.not_matching,
            hidden_skipped: cache.hidden_skipped,
            scan_errors: cache.errors,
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
            removed: Arc::new(HashSet::new()),
            rescan: false,
        }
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
        let a = std::fs::canonicalize(dir.path()).unwrap().join("a_1.txt");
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
    fn params_fall_back_to_defaults() {
        let r = recipe::parse("schema = 1\nname = \"x\"\n[[param]]\nid = \"a\"\ndefault = \"d\"\n[[param]]\nid = \"n\"\ntype = \"number\"\n").unwrap().recipe;
        let mut given = HashMap::new();
        given.insert("n".to_owned(), "x".to_owned());
        let v = param_values(&r, &given);
        assert_eq!(v.get("a"), Some(&Value::Str("d".into())));
        assert!(!v.contains_key("n"));
    }
}
