//! Background preview: scan the inputs, evaluate the recipe, plan. One
//! long-lived thread; a newer job cancels the running one. Planning reads
//! the disk through a shared cache, so recomputing on every keystroke costs
//! no I/O after the first pass, even when every name changes.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use edict_engine::fs::{CachedFs, Fs, RealFs};
use edict_engine::names::NameRules;
use edict_engine::pipeline::Trace;
use edict_engine::plan::{Action, ConflictPolicy, Plan};
use edict_engine::recipe::{Issue, Recipe};
use edict_meta::MetaCache;
use serde::{Deserialize, Serialize};

mod make;

use make::Maker;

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

/// A finished preview. `rows` follow batch order.
pub struct Preview {
    pub generation: u64,
    /// The recipe the names were made with.
    pub recipe: Arc<Recipe>,
    /// Every row, with its problems.
    pub plan: Arc<Plan>,
    /// What "Rename" carries out: `plan`, or one that leaves the rows with a
    /// problem out. None when there is nothing to do, or when the preview does
    /// not show what the whole recipe does.
    pub runnable: Option<Arc<Plan>>,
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
    /// Rows of links that would no longer find their target (sorted).
    pub broken_links: Vec<usize>,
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
    pub error: Option<Issue>,
    /// The focused file through every step.
    pub trace: Option<Trace>,
    /// How long it took to make.
    pub took: Duration,
}

impl Preview {
    /// How many files "Rename" changes, and how many it leaves out because of
    /// a problem (none while it can't be pressed).
    pub fn run_counts(&self) -> (usize, usize) {
        let changes = self.plan.change_count();
        let Some(runs) = self.runnable.as_ref().map(|p| p.change_count()) else { return (changes, 0) };
        (runs, changes + self.plan.problem_count() - runs)
    }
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
        Self::over(Arc::new(RealFs))
    }

    fn over(fs: Arc<dyn Fs>) -> Arc<Self> {
        let fs = Arc::new(CachedFs::new(fs));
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

/// Answers one message after the other until the app goes away.
fn run(
    rx: Receiver<Msg>,
    caches: &Caches,
    on_result: impl Fn(Preview),
    on_progress: impl Fn(Progress) + Sync,
    on_trace: impl Fn(TraceResult),
) {
    let mut maker = Maker::new(caches);
    while let Ok(msg) = rx.recv() {
        match msg {
            Msg::Job(job, cancel) => {
                let (job, cancel) = newest(*job, cancel, rx.try_iter());
                if let Some(preview) = maker.preview(job, &cancel, &on_progress) {
                    on_result(preview);
                }
            }
            Msg::Trace { generation, path } => {
                if let Some(trace) = maker.trace(generation, &path) {
                    on_trace(trace);
                }
            }
        }
    }
}

/// The job to do when `waiting` came after `job`: the newest one, for the file
/// selected last.
fn newest(mut job: Job, mut cancel: Arc<AtomicBool>, waiting: impl Iterator<Item = Msg>) -> (Job, Arc<AtomicBool>) {
    for msg in waiting {
        match msg {
            Msg::Job(newer, flag) => (job, cancel) = (*newer, flag),
            Msg::Trace { path, .. } => job.focus = Some(path),
        }
    }
    (job, cancel)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::io;
    use std::path::Path;
    use std::sync::atomic::AtomicUsize;
    use std::time::Instant;

    use edict_engine::fault::Fault;
    use edict_engine::fs::{FileTimes, Identity};
    use edict_engine::plan::RowStatus;
    use edict_engine::recipe;

    use super::*;

    fn job(dir: &Path, recipe: &str, generation: u64) -> Job {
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
        assert!(p.runnable.is_none(), "a partial recipe is never carried out");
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
            assert_eq!(p.error.unwrap().message.fault, Fault::UnreadableDate("2024-7-1".into()), "{when}");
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

    /// The real file system, counting what is asked of it.
    #[derive(Default)]
    struct Counted(AtomicUsize);

    impl Counted {
        fn ask(&self) -> RealFs {
            self.0.fetch_add(1, Ordering::Relaxed);
            RealFs
        }
    }

    impl Fs for Counted {
        fn stat(&self, path: &Path) -> io::Result<Identity> {
            self.ask().stat(path)
        }
        fn read_dir(&self, path: &Path) -> io::Result<Vec<OsString>> {
            self.ask().read_dir(path)
        }
        fn times(&self, path: &Path) -> io::Result<FileTimes> {
            self.ask().times(path)
        }
        fn rename_noreplace(&self, _: &Path, _: &Path) -> io::Result<()> {
            unreachable!("a preview changes nothing")
        }
        fn create_dir(&self, _: &Path) -> io::Result<()> {
            unreachable!("a preview changes nothing")
        }
        fn remove_dir(&self, _: &Path) -> io::Result<()> {
            unreachable!("a preview changes nothing")
        }
        fn copy_file(&self, _: &Path, _: &Path, _: &AtomicBool) -> io::Result<()> {
            unreachable!("a preview changes nothing")
        }
        fn remove_file(&self, _: &Path) -> io::Result<()> {
            unreachable!("a preview changes nothing")
        }
    }

    #[test]
    fn typing_new_names_asks_nothing_of_the_disk() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..50 {
            std::fs::write(dir.path().join(format!("{i}.txt")), "").unwrap();
        }
        let disk = Arc::new(Counted::default());
        let (tx, rx) = channel();
        let w = Worker::spawn(Caches::over(disk.clone()), move |p| {
            let _ = tx.send(p);
        });
        let preview = |generation: u64, typed: &str| {
            let recipe = format!(
                "schema = 1\nname = \"x\"\n[[step]]\ntype = \"template\"\nscope = \"path\"\npattern = \"{typed}/{{stem}} {typed} {{modified:%Y}}\"\n"
            );
            w.submit(job(dir.path(), &recipe, generation));
            assert_eq!(result(&rx, generation).plan.change_count(), 50);
            disk.0.load(Ordering::Relaxed)
        };
        let first = preview(1, "t");
        assert!(first > 50);
        for (generation, typed) in [(2, "tr"), (3, "tri"), (4, "trip")] {
            assert_eq!(preview(generation, typed), first, "{typed}");
        }
    }

    #[test]
    fn a_copy_without_its_folder_does_not_run() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "").unwrap();
        let (tx, rx) = channel();
        let w = Worker::spawn(Caches::new(), move |p| {
            let _ = tx.send(p);
        });
        w.submit(job(dir.path(), PLAIN, 1));
        assert_eq!(result(&rx, 1).run_counts(), (1, 0));
        // Without its folder the copy would become a rename in place.
        let copy = "schema = 1\nname = \"x\"\n[[param]]\nid = \"to\"\n[output]\nmode = \"copy\"\nto = \"{$to}\"\n[[step]]\ntype = \"number\"\n";
        w.submit(job(dir.path(), copy, 2));
        let p = result(&rx, 2);
        assert!(p.error.is_some());
        assert!(p.runnable.is_none());
    }

    /// Resident memory in MB (0 where the system does not say).
    fn memory() -> u64 {
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        let line = status.lines().find_map(|l| l.strip_prefix("VmRSS:"));
        line.and_then(|l| l.split_whitespace().next()?.parse::<u64>().ok()).map_or(0, |kb| kb / 1024)
    }

    /// Previews while someone types in a step that changes every name. Judged
    /// by the fastest round, which a busy machine hardly slows down. Run with:
    /// cargo test --release -p edict-app -- --ignored --nocapture preview_speed
    #[test]
    #[ignore = "performance check, needs a release build"]
    fn preview_speed_while_names_change() {
        for (files, budget_ms, growth_mb) in [(500, 10, 20), (5_000, 40, 50), (100_000, 500, 250)] {
            let dir = tempfile::tempdir().unwrap();
            for i in 0..files {
                std::fs::write(dir.path().join(format!("{i:06}_track_name.flac")), "").unwrap();
            }
            let (tx, rx) = channel();
            let w = Worker::spawn(Caches::new(), move |p| {
                let _ = tx.send((p.generation, Instant::now()));
            });
            let round = |g: u64, typed: &str| {
                let r = format!(
                    "schema = 1\nname = \"x\"\n[[step]]\ntype = \"template\"\npattern = \"{{n:auto}} - {{stem|replace('_', ' ')|title}} {typed} ({{modified:%Y}})\"\n"
                );
                let started = Instant::now();
                w.submit(job(dir.path(), &r, g));
                let (got, at) = rx.recv_timeout(Duration::from_secs(60)).unwrap();
                assert_eq!(got, g);
                at.duration_since(started)
            };
            let cold = round(1, "a");
            round(2, "a");
            let before = memory();
            let mut times: Vec<Duration> = (3..23).map(|g| round(g, &format!("a{g}"))).collect();
            times.sort();
            let growth = memory().saturating_sub(before);
            eprintln!(
                "{files} files: cold {cold:.0?}, new names {:.1?} (fastest {:.1?}), {before} MB, +{growth} MB",
                times[times.len() / 2],
                times[0]
            );
            assert!(times[0] < Duration::from_millis(budget_ms), "{files} files: {times:?}");
            assert!(growth < growth_mb, "{files} files: {growth} MB more after {} changes", times.len());
        }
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
    fn the_newest_job_is_done_for_the_file_selected_last() {
        let job = |generation| job(Path::new("/in"), PLAIN, generation);
        let flag = |on| Arc::new(AtomicBool::new(on));
        let trace = |name: &str| Msg::Trace { generation: 1, path: name.into() };
        let waiting = vec![
            Msg::Job(Box::new(job(2)), flag(true)),
            trace("/in/a"),
            Msg::Job(Box::new(job(3)), flag(false)),
            trace("/in/b"),
        ];
        let (newest_job, cancel) = newest(job(1), flag(true), waiting.into_iter());
        assert_eq!((newest_job.generation, newest_job.focus), (3, Some("/in/b".into())));
        assert!(!cancel.load(Ordering::Relaxed));
        assert_eq!(newest(job(1), flag(false), std::iter::empty()).0.generation, 1);
    }
}
