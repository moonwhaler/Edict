//! Command-line front end. Dry run by default: nothing is touched without `--apply`.

mod output;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand, ValueEnum};
use edict_engine::exec::{self, Executor, Stop};
use edict_engine::fs::RealFs;
use edict_engine::journal::{EndStatus, Journal, RunKind};
use edict_engine::names::NameRules;
use edict_engine::plan::{ConflictPolicy, build_with_policy};
use edict_engine::scan::{KindFilter, ScanOptions, scan};
use edict_engine::steps::Batch;
use edict_engine::store::Store;
use edict_engine::tokens::TOKENS;
use edict_engine::value::Value;
use edict_engine::{Item, ItemKind};
use edict_engine::{branding, docs, evaluate, recipe, recover};

/// Exit codes. Documented in `--help`.
mod code {
    pub const ERROR: u8 = 1;
    pub const PLAN_PROBLEMS: u8 = 3;
    pub const ROLLED_BACK: u8 = 4;
    pub const PARTIAL: u8 = 5;
    pub const INCOMPLETE_RUN: u8 = 6;
    pub const RECIPE_NOT_RUNNABLE: u8 = 7;
}

#[derive(Parser)]
#[command(
    name = "edict",
    version,
    about = "Batch rename files and folders with recipes. Dry run unless --apply is given.",
    after_help = "Exit codes: 0 ok, 1 error, 2 usage, 3 plan has problems, 4 run failed and was rolled back, \
                  5 run partially applied, 6 an interrupted run needs recovery, 7 recipe cannot run"
)]
struct Cli {
    /// Where journals are kept [default: platform data directory]
    #[arg(long, global = true, env = branding::DATA_DIR_ENV)]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Preview (default) or apply a recipe to files and folders
    Run(RunArgs),
    /// List past runs
    History {
        #[arg(long, value_enum, default_value_t = Format::Table)]
        format: Format,
    },
    /// Revert a finished run
    Undo {
        /// Run id from `history`, or "last" (the latest run that is not undone).
        /// Giving the id of an undo run redoes the original run.
        run: String,
    },
    /// Check a recipe file without running it
    Recipe {
        #[command(subcommand)]
        cmd: RecipeCmd,
    },
    /// Show every token and its value for one file
    Tokens { file: PathBuf },
    /// Print the template reference (tokens, filters)
    Docs {
        /// Markdown output (the only format so far)
        #[arg(long, default_value_t = true)]
        markdown: bool,
    },
    /// Finish or revert a run that was interrupted (crash, power loss)
    Recover {
        #[arg(long, conflicts_with = "rollback", required_unless_present = "rollback")]
        resume: bool,
        #[arg(long)]
        rollback: bool,
    },
}

#[derive(Subcommand)]
enum RecipeCmd {
    /// Report every problem in a recipe file (exit 7 if it cannot run)
    Validate { file: PathBuf },
}

#[derive(Args)]
struct RunArgs {
    /// Recipe file (.toml)
    recipe: PathBuf,
    /// Files and folders. A folder's entries are renamed, not the folder itself (see --as-item)
    #[arg(required = true)]
    paths: Vec<PathBuf>,
    /// Value for a recipe parameter, e.g. --param year=1997 (repeatable)
    #[arg(long = "param", value_name = "ID=VALUE", value_parser = parse_param)]
    params: Vec<(String, String)>,
    /// Include entries of subfolders
    #[arg(short, long)]
    recursive: bool,
    /// Depth limit for --recursive (1 = direct children)
    #[arg(long, requires = "recursive")]
    max_depth: Option<usize>,
    /// Include hidden entries
    #[arg(long)]
    hidden: bool,
    /// Which entries of folders to rename [default: the recipe's filter, else files]
    #[arg(long, value_enum)]
    kind: Option<Kind>,
    /// Treat folder arguments as items to rename instead of containers
    #[arg(long)]
    as_item: bool,
    /// Enforce names valid on Windows, macOS and Linux
    #[arg(long)]
    portable: bool,
    /// Actually rename (without it nothing is touched)
    #[arg(long)]
    apply: bool,
    /// What to do with conflicting rows
    #[arg(long, value_enum, default_value_t = OnConflict::Fail)]
    on_conflict: OnConflict,
    /// What to do when an operation fails during --apply
    #[arg(long, value_enum, default_value_t = OnError::Rollback)]
    on_error: OnError,
    #[arg(long, value_enum, default_value_t = Format::Table)]
    format: Format,
    /// Also list unchanged rows
    #[arg(long)]
    all: bool,
    /// Copy into this folder instead of renaming (overrides the recipe's [output])
    #[arg(long, value_name = "DIR", conflicts_with = "move_to")]
    copy_to: Option<PathBuf>,
    /// Move into this folder (overrides the recipe's [output])
    #[arg(long, value_name = "DIR")]
    move_to: Option<PathBuf>,
    /// Compare the content of every copy before finishing it
    #[arg(long)]
    verify: bool,
}

#[derive(Clone, Copy, ValueEnum)]
enum Kind {
    Files,
    Dirs,
    Both,
}

#[derive(Clone, Copy, ValueEnum)]
enum OnConflict {
    /// Refuse to run while any row has a problem
    Fail,
    /// Leave conflicting rows untouched
    Skip,
    /// Append " (2)", " (3)", ... to conflicting names
    Suffix,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum OnError {
    /// Revert everything done so far
    Rollback,
    /// Stop and keep what was done
    Stop,
    /// Skip the failing rename (and renames linked to it) and continue
    Skip,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Format {
    Table,
    Json,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match real_main(cli) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::from(code::ERROR)
        }
    }
}

fn real_main(cli: Cli) -> Result<u8> {
    let dir = match cli.data_dir {
        Some(d) => d,
        None => Store::default_location().context("cannot determine a data directory; pass --data-dir")?,
    };
    let store = Store::open(&dir).with_context(|| format!("cannot open data directory {}", dir.display()))?;
    match cli.cmd {
        Cmd::Run(args) => run(&store, args),
        Cmd::History { format } => history(&store, format),
        Cmd::Undo { run } => undo(&store, &run),
        Cmd::Recover { resume, .. } => recover_cmd(&store, resume),
        Cmd::Recipe { cmd: RecipeCmd::Validate { file } } => validate(&file),
        Cmd::Tokens { file } => tokens_cmd(&file),
        Cmd::Docs { .. } => {
            print!("{}", docs::reference_markdown());
            Ok(0)
        }
    }
}

fn parse_param(s: &str) -> Result<(String, String), String> {
    s.split_once('=').map(|(k, v)| (k.trim().to_owned(), v.to_owned())).ok_or_else(|| "expected ID=VALUE".to_owned())
}

fn load_recipe(path: &std::path::Path) -> Result<recipe::Loaded> {
    let text = std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    let loaded = recipe::parse_with_base(&text, path.parent()).with_context(|| format!("in {}", path.display()))?;
    for issue in &loaded.issues {
        let level = if issue.blocks_run { "error" } else { "warning" };
        eprintln!("{level}: {}: {}: {}", path.display(), issue.path, issue.message);
    }
    Ok(loaded)
}

fn validate(path: &std::path::Path) -> Result<u8> {
    let loaded = load_recipe(path)?;
    if loaded.runnable() {
        eprintln!("{}: ok ({} steps)", path.display(), loaded.recipe.steps.len());
        Ok(0)
    } else {
        Ok(code::RECIPE_NOT_RUNNABLE)
    }
}

fn tokens_cmd(path: &std::path::Path) -> Result<u8> {
    let abs = std::path::absolute(path)?;
    let meta = std::fs::symlink_metadata(&abs).with_context(|| format!("cannot read {}", path.display()))?;
    let kind = if meta.is_dir() { ItemKind::Dir } else { ItemKind::File };
    let root = abs.parent().map(std::path::Path::to_path_buf).unwrap_or_else(|| abs.clone());
    let item = Item::new(abs, root, kind);
    let fs: Arc<RealFs> = Arc::new(RealFs);
    let batch = Batch { meta: Some(Arc::new(edict_meta::MetaCache::new(fs.clone()))), fs, ..Default::default() };
    let tokens = batch.tokens(&item);
    let tz = jiff::tz::TimeZone::system();
    let width = TOKENS.iter().map(|t| t.name.len()).max().unwrap_or(0);
    let mut family = None;
    for t in TOKENS {
        if family != Some(t.family.title()) {
            family = Some(t.family.title());
            println!("{}{}", if t.name == TOKENS[0].name { "" } else { "\n" }, t.family.title());
        }
        let v = tokens.resolve(t.name, None, &tz);
        let shown = match &v {
            Value::Missing => "(missing)".to_owned(),
            Value::DateTime(z) => z.strftime("%Y-%m-%d %H:%M:%S %Z").to_string(),
            other => other.to_string(),
        };
        println!("{:<width$}  {shown}", t.name);
    }
    Ok(0)
}

fn cancel_flag() -> Arc<AtomicBool> {
    let flag = Arc::new(AtomicBool::new(false));
    let f = Arc::clone(&flag);
    // If a handler is already installed (tests), Ctrl-C keeps its default behaviour.
    let _ = ctrlc::set_handler(move || {
        if f.swap(true, Ordering::SeqCst) {
            eprintln!("\nstill stopping, please wait…");
        } else {
            eprintln!("\nstopping after the current rename…");
        }
    });
    flag
}

fn refuse_if_incomplete(store: &Store) -> Result<Option<u8>> {
    let incomplete = store.incomplete()?;
    if incomplete.is_empty() {
        return Ok(None);
    }
    for j in &incomplete {
        eprintln!("run {} was interrupted and needs recovery", j.header.run_id);
    }
    eprintln!("use `edict recover --resume` or `edict recover --rollback` first");
    Ok(Some(code::INCOMPLETE_RUN))
}

fn run(store: &Store, args: RunArgs) -> Result<u8> {
    let loaded = load_recipe(&args.recipe)?;
    if !loaded.runnable() {
        return Ok(code::RECIPE_NOT_RUNNABLE);
    }
    let r = &loaded.recipe;
    let given: std::collections::HashMap<String, String> = args.params.iter().cloned().collect();
    let params = r.param_values(&given)?;

    let filter = &r.filter;
    let opts = ScanOptions {
        recursive: args.recursive || filter.recursive.unwrap_or(false),
        max_depth: args.max_depth.or(filter.max_depth),
        include_hidden: args.hidden || filter.hidden.unwrap_or(false),
        kind: match args.kind {
            Some(Kind::Files) => KindFilter::Files,
            Some(Kind::Dirs) => KindFilter::Dirs,
            Some(Kind::Both) => KindFilter::Both,
            None => filter.kind.unwrap_or_default(),
        },
        dirs_as_items: args.as_item,
    };
    let scanned = scan(&args.paths, &opts);
    for (p, e) in &scanned.errors {
        eprintln!("warning: {}: {e}", p.display());
    }
    if scanned.hidden_skipped > 0 {
        eprintln!("note: {} hidden entries skipped (use --hidden to include them)", scanned.hidden_skipped);
    }
    let rules = if args.portable { NameRules::Portable } else { NameRules::CurrentOs };
    let override_ = match (&args.copy_to, &args.move_to) {
        (Some(d), _) => Some((recipe::OutputMode::Copy, d.clone())),
        (_, Some(d)) => Some((recipe::OutputMode::Move, d.clone())),
        _ => None,
    };
    let mut output = r.output_target(&params, override_).map_err(anyhow::Error::msg)?;
    output.verify |= args.verify;
    let fs: Arc<RealFs> = Arc::new(RealFs);
    let batch = Batch {
        params,
        rules,
        output,
        meta: Some(Arc::new(edict_meta::MetaCache::new(fs.clone()))),
        fs,
        ..Default::default()
    };
    let cancel = cancel_flag();
    let tty = std::io::IsTerminal::is_terminal(&std::io::stderr());
    let progress = |done: usize, total: usize| {
        if tty && total > 0 {
            eprint!("\rreading metadata {done}/{total}…");
            if done == total {
                eprint!("\r\x1b[2K");
            }
        }
    };
    let prepared =
        edict_engine::pipeline::prepare(scanned.items, r, &batch, &Default::default(), &cancel, &progress)
            .map_err(anyhow::Error::msg)?;
    let Some(prepared) = prepared else {
        eprintln!("cancelled");
        return Ok(code::ERROR);
    };
    if prepared.not_matching > 0 {
        eprintln!("note: {} entries do not match the recipe's filter", prepared.not_matching);
    }
    if prepared.when.not_matching > 0 {
        eprintln!("note: {} entries do not meet the filter condition", prepared.when.not_matching);
    }
    if prepared.when.missing > 0 {
        eprintln!("note: {} entries lack a value the filter condition needs", prepared.when.missing);
    }
    if prepared.discovered > 0 {
        eprintln!("note: {} companion files (sidecars, other formats) were added", prepared.discovered);
    }
    let cands = evaluate(&prepared.items, r, &batch).candidates;
    let policy = match args.on_conflict {
        OnConflict::Fail => ConflictPolicy::Fail,
        OnConflict::Skip => ConflictPolicy::Skip,
        OnConflict::Suffix => ConflictPolicy::Suffix,
    };
    let (plan, adjusted) = build_with_policy(&RealFs, &cands, policy);

    match args.format {
        Format::Table => output::plan_table(&plan, &adjusted, args.all),
        Format::Json => output::plan_json(&plan, &adjusted)?,
    }
    if !plan.is_clean() {
        if args.apply {
            eprintln!("nothing was renamed: fix the problems above or use --on-conflict skip|suffix");
        }
        return Ok(code::PLAN_PROBLEMS);
    }
    if !args.apply {
        if plan.change_count() > 0 && args.format == Format::Table {
            eprintln!("dry run: nothing was renamed (add --apply to rename)");
        }
        return Ok(0);
    }
    if plan.ops.is_empty() {
        eprintln!("nothing to rename");
        return Ok(0);
    }

    let _lock = store.lock()?;
    if let Some(code) = refuse_if_incomplete(store)? {
        return Ok(code);
    }
    let recipe_json = serde_json::to_value(r).ok();
    let header = exec::header(store, RunKind::Run, None, recipe_json, &plan.ops);
    let mut ex = Executor::begin(&RealFs, store, header, plan.ops.clone()).context("cannot write the run journal")?;
    execute(&mut ex, &cancel, args.on_error, RunKind::Run)
}

/// Drives the executor according to the error policy and prints the outcome.
fn execute(ex: &mut Executor<'_>, cancel: &AtomicBool, on_error: OnError, kind: RunKind) -> Result<u8> {
    let mut progress = output::Progress::new(ex.ops().len());
    let status = loop {
        match ex.run(cancel, &mut |done, total| progress.tick(done, total)) {
            Stop::Finished => break ex.natural_status(),
            Stop::Failed { index, error } => {
                eprintln!("failed: {}: {error}", output::describe(&ex.ops()[index]));
                match on_error {
                    OnError::Skip => {
                        for issue in ex.skip(&error.to_string()) {
                            eprintln!("warning: could not revert {}: {}", output::describe(&issue.op), issue.error);
                        }
                    }
                    OnError::Stop => break EndStatus::Partial,
                    OnError::Rollback => break rollback(ex),
                }
            }
            Stop::Cancelled => match on_error {
                OnError::Rollback => break rollback(ex),
                _ => break EndStatus::Partial,
            },
        }
    };
    progress.finish();
    let run_id = ex.run_id().to_owned();
    let summary = finish(ex, status)?;
    output::summary(&run_id, &summary, kind);
    Ok(match summary.status {
        EndStatus::Complete => 0,
        EndStatus::RolledBack => code::ROLLED_BACK,
        EndStatus::Partial | EndStatus::Abandoned => code::PARTIAL,
    })
}

fn finish(ex: &mut Executor<'_>, status: EndStatus) -> Result<exec::Summary> {
    ex.finish(status).context("cannot finish the run journal")
}

fn rollback(ex: &mut Executor<'_>) -> EndStatus {
    eprintln!("rolling back…");
    let issues = ex.rollback();
    for issue in &issues {
        eprintln!("warning: could not revert {}: {}", output::describe(&issue.op), issue.error);
    }
    if issues.is_empty() { EndStatus::RolledBack } else { EndStatus::Partial }
}

fn history(store: &Store, format: Format) -> Result<u8> {
    let undone = store.undone()?;
    let mut journals = Vec::new();
    for j in store.journals()? {
        match j {
            Ok(j) => journals.push(j),
            Err((p, e)) => eprintln!("warning: unreadable journal {}: {e}", p.display()),
        }
    }
    match format {
        Format::Table => output::history_table(&journals, &undone),
        Format::Json => output::history_json(&journals, &undone)?,
    }
    Ok(0)
}

fn pick_run(store: &Store, which: &str) -> Result<Journal> {
    if which != "last" {
        return store.find(which).with_context(|| format!("no run with id {which}"));
    }
    let undone = store.undone()?;
    let mut journals: Vec<Journal> = store.journals()?.into_iter().filter_map(Result::ok).collect();
    journals.reverse();
    journals
        .into_iter()
        .find(|j| {
            j.header.kind == RunKind::Run
                && j.end.is_some()
                && !j.applied().is_empty()
                && !undone.contains(&j.header.run_id)
        })
        .context("there is no run to undo")
}

fn undo(store: &Store, which: &str) -> Result<u8> {
    let _lock = store.lock()?;
    if let Some(code) = refuse_if_incomplete(store)? {
        return Ok(code);
    }
    let journal = pick_run(store, which)?;
    let id = journal.header.run_id.clone();
    if store.undone()?.contains(&id) {
        bail!("run {id} is already undone (undo the undo run to redo it)");
    }
    let ops = recover::undo_ops(&journal)?;
    eprintln!("undoing run {id} ({} operations)", ops.len());
    let header = exec::header(store, RunKind::Undo, Some(id), None, &ops);
    let mut ex = Executor::begin(&RealFs, store, header, ops).context("cannot write the undo journal")?;
    // Files changed since the run are skipped and reported, never forced.
    execute(&mut ex, &cancel_flag(), OnError::Skip, RunKind::Undo)
}

fn recover_cmd(store: &Store, resume: bool) -> Result<u8> {
    let _lock = store.lock()?;
    let incomplete = store.incomplete()?;
    if incomplete.is_empty() {
        eprintln!("no interrupted runs");
        return Ok(0);
    }
    let mut worst = 0;
    for journal in incomplete {
        let id = journal.header.run_id.clone();
        if !journal.ready {
            // The op list never became durable, so no rename ran.
            edict_engine::journal::Writer::append(&journal.path)?.end(EndStatus::Abandoned)?;
            eprintln!("run {id}: never started, closed");
            continue;
        }
        let status = recover::analyse(&RealFs, &journal)?;
        let done = status.iter().filter(|s| **s == exec::OpStatus::Done).count();
        eprintln!("run {id}: {done} of {} operations had been applied", status.len());
        let mut ex = Executor::resume(&RealFs, &journal, status)?;
        let code = if resume {
            execute(&mut ex, &cancel_flag(), OnError::Stop, journal.header.kind)?
        } else {
            let st = rollback(&mut ex);
            let summary = finish(&mut ex, st)?;
            output::summary(&id, &summary, journal.header.kind);
            if summary.status == EndStatus::RolledBack { 0 } else { code::PARTIAL }
        };
        worst = worst.max(code);
    }
    Ok(worst)
}
