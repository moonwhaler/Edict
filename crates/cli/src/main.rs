//! Command-line front end. Dry run by default: nothing is touched without `--apply`.

#![deny(clippy::print_stdout, clippy::print_stderr)]

/// `println!` that drops what can't be written. When the reader is gone
/// (`| head`), a run still has to finish or roll back.
macro_rules! out {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stdout(), $($arg)*);
    }};
}

/// [`out`] for standard error.
macro_rules! err {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($arg)*);
    }};
}

mod output;
mod tokens;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, bail};
use clap::error::ErrorKind;
use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};
use edict_engine::exec::{self, Executor, Stop};
use edict_engine::fs::RealFs;
use edict_engine::journal::{EndStatus, RunKind};
use edict_engine::names::NameRules;
use edict_engine::pipeline::evaluate_cancellable;
use edict_engine::plan::{ConflictPolicy, Plan, build_with_policy};
use edict_engine::recipe::Recipe;
use edict_engine::scan::{KindFilter, ScanOptions, canonicalize, scan};
use edict_engine::steps::Batch;
use edict_engine::store::Store;
use edict_engine::{branding, docs, recipe, recover};
use output::{plain, show};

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
    after_help = "Exit codes: 0 ok, 1 error or a given path that cannot be read, 2 usage, 3 plan has problems, \
                  4 run failed and was rolled back, 5 run or undo applied in part or not at all, \
                  6 an interrupted run needs recovery, 7 recipe cannot run"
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
        /// Also give the old name back to files that were replaced since the
        /// rename, as many editors do when they save
        #[arg(long)]
        replaced: bool,
    },
    /// Check a recipe file without running it
    Recipe {
        #[command(subcommand)]
        cmd: RecipeCmd,
    },
    /// Show the values a template can use for one file
    Tokens(tokens::TokensArgs),
    /// Print the template reference (tokens, filters)
    Docs {
        /// Markdown output (the only format)
        #[arg(long, default_value_t = true)]
        markdown: bool,
    },
    /// Finish or revert a run that was interrupted (crash, power loss)
    #[command(group(clap::ArgGroup::new("how").required(true)))]
    Recover {
        /// Finish the run: rename the files that are still left
        #[arg(long, group = "how")]
        resume: bool,
        /// Give every file its old name back
        #[arg(long, group = "how")]
        rollback: bool,
        /// Go on without the files that can't be found. Without this option,
        /// nothing happens while it is unclear whether they were renamed
        #[arg(long)]
        without_missing: bool,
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
    /// Leave out entries of subfolders, even if the recipe includes them
    #[arg(long, conflicts_with_all = ["recursive", "max_depth"])]
    no_recursive: bool,
    /// How deep to go into subfolders (1 = direct children)
    #[arg(long)]
    max_depth: Option<usize>,
    /// Include hidden entries
    #[arg(long)]
    hidden: bool,
    /// Leave out hidden entries, even if the recipe includes them
    #[arg(long, conflicts_with = "hidden")]
    no_hidden: bool,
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
    /// What to do with files that have a problem, such as a name that is taken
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
    /// Rename nothing while any file has a problem
    Fail,
    /// Leave those files as they are and rename the others
    Skip,
    /// Append " (2)", " (3)", ... to names that are taken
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
            // An excerpt of a recipe takes several lines.
            let lines: Vec<_> = format!("{e:#}").lines().map(|l| plain(l).into_owned()).collect();
            err!("error: {}", lines.join("\n"));
            ExitCode::from(code::ERROR)
        }
    }
}

fn real_main(cli: Cli) -> Result<u8> {
    let data_dir = cli.data_dir;
    match cli.cmd {
        Cmd::Run(args) => run(data_dir, &args),
        Cmd::History { format } => history(&open_store(data_dir)?, format),
        Cmd::Undo { run, replaced } => undo(&open_store(data_dir)?, &run, replaced),
        Cmd::Recover { resume, without_missing, .. } => recover_cmd(&open_store(data_dir)?, resume, without_missing),
        Cmd::Recipe { cmd: RecipeCmd::Validate { file } } => validate(&file),
        Cmd::Tokens(args) => tokens::run(&args),
        Cmd::Docs { .. } => {
            let _ = write!(std::io::stdout(), "{}", docs::reference_markdown());
            Ok(0)
        }
    }
}

/// Creates the data directory when there is none.
fn open_store(data_dir: Option<PathBuf>) -> Result<Store> {
    let dir = match data_dir {
        Some(d) => d,
        None => Store::default_location().context("cannot determine a data directory; pass --data-dir")?,
    };
    Store::open(&dir).with_context(|| format!("cannot open data directory {}", dir.display()))
}

fn parse_param(s: &str) -> Result<(String, String), String> {
    s.split_once('=').map(|(k, v)| (k.trim().to_owned(), v.to_owned())).ok_or_else(|| "expected ID=VALUE".to_owned())
}

fn load_recipe(path: &Path) -> Result<recipe::Loaded> {
    let text = std::fs::read_to_string(path).with_context(|| format!("cannot read {}", show(path)))?;
    // The error's own text includes its cause.
    let loaded =
        recipe::parse_with_base(&text, path.parent()).map_err(|e| anyhow::anyhow!("in {}: {e}", show(path)))?;
    for issue in &loaded.issues {
        let level = if issue.blocks_run { "error" } else { "warning" };
        err!("{level}: {}: {}", show(path), plain(&issue.to_string()));
    }
    Ok(loaded)
}

fn validate(path: &Path) -> Result<u8> {
    let loaded = load_recipe(path)?;
    if loaded.runnable() {
        err!("{}: ok ({} steps)", show(path), loaded.recipe.steps.len());
        Ok(0)
    } else {
        Ok(code::RECIPE_NOT_RUNNABLE)
    }
}

/// Set by Ctrl-C: the work stops at the next safe point.
static CANCEL: AtomicBool = AtomicBool::new(false);
/// Files are being renamed, so the process must not end before they are
/// settled and journaled.
static RENAMING: AtomicBool = AtomicBool::new(false);

fn catch_ctrl_c() -> Result<()> {
    ctrlc::set_handler(|| match (RENAMING.load(Ordering::SeqCst), CANCEL.swap(true, Ordering::SeqCst)) {
        (true, false) => err!("\nstopping after the current rename…"),
        (true, true) => err!("\nstill stopping, please wait…"),
        (false, false) => err!("\nstopping… (Ctrl-C again quits at once)"),
        (false, true) => std::process::exit(code::ERROR.into()),
    })
    .context("cannot handle Ctrl-C")
}

fn refuse_if_incomplete(store: &Store) -> Result<Option<u8>> {
    let incomplete = store.incomplete()?;
    if incomplete.is_empty() {
        return Ok(None);
    }
    for j in &incomplete {
        err!("run {} was interrupted and needs recovery", j.header.run_id);
    }
    err!("finish it with `edict recover --resume` or take it back with `edict recover --rollback` first");
    Ok(Some(code::INCOMPLETE_RUN))
}

fn run(data_dir: Option<PathBuf>, args: &RunArgs) -> Result<u8> {
    let loaded = load_recipe(&args.recipe)?;
    if !loaded.runnable() {
        return Ok(code::RECIPE_NOT_RUNNABLE);
    }
    let r = &loaded.recipe;
    let given: std::collections::HashMap<String, String> = args.params.iter().cloned().collect();
    let params = r.param_values(&given)?;

    let filter = &r.filter;
    let recursive = !args.no_recursive && (args.recursive || filter.recursive.unwrap_or(false));
    if args.max_depth.is_some() && !recursive {
        let why = "--max-depth is for subfolders: add --recursive";
        Cli::command().error(ErrorKind::MissingRequiredArgument, why).exit();
    }
    let opts = ScanOptions {
        recursive,
        max_depth: args.max_depth.or(filter.max_depth),
        include_hidden: !args.no_hidden && (args.hidden || filter.hidden.unwrap_or(false)),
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
        err!("warning: {}: {}", show(p), plain(e));
    }
    if scanned.hidden_skipped > 0 {
        err!("note: {} hidden entries skipped (use --hidden to include them)", scanned.hidden_skipped);
    }
    let rules = if args.portable { NameRules::Portable } else { NameRules::CurrentOs };
    let override_ = match (&args.copy_to, &args.move_to) {
        (Some(d), _) => Some((recipe::OutputMode::Copy, d.clone())),
        (_, Some(d)) => Some((recipe::OutputMode::Move, d.clone())),
        _ => None,
    };
    let mut output = r.output_target(&params, override_).map_err(anyhow::Error::msg)?;
    output.verify |= args.verify;
    let action = output.action;
    let (what, done) = output::verb(action);
    let fs: Arc<RealFs> = Arc::new(RealFs);
    let batch = Batch {
        params,
        rules,
        output,
        meta: Some(Arc::new(edict_meta::MetaCache::new(fs.clone()))),
        fs,
        ..Default::default()
    };
    catch_ctrl_c()?;
    let tty = std::io::IsTerminal::is_terminal(&std::io::stderr());
    let progress = |done: usize, total: usize| {
        if tty && total > 0 {
            let _ = write!(std::io::stderr(), "\rreading metadata {done}/{total}…");
            if done == total {
                let _ = write!(std::io::stderr(), "\r\x1b[2K");
            }
        }
    };
    let prepared = edict_engine::pipeline::prepare(scanned.items, r, &batch, &Default::default(), &CANCEL, &progress)
        .map_err(anyhow::Error::msg)?;
    let Some(prepared) = prepared else {
        err!("cancelled");
        return Ok(code::ERROR);
    };
    if prepared.not_matching > 0 {
        err!("note: {} entries do not match the recipe's filter", prepared.not_matching);
    }
    if prepared.when.not_matching > 0 {
        err!("note: {} entries do not meet the filter condition", prepared.when.not_matching);
    }
    if prepared.when.missing > 0 {
        err!("note: {} entries lack a value the filter condition needs", prepared.when.missing);
    }
    if prepared.discovered > 0 {
        err!("note: {} companion files (sidecars, other formats) were added", prepared.discovered);
    }
    let Some(evaluation) = evaluate_cancellable(&prepared.items, r, &batch, &CANCEL) else {
        err!("cancelled");
        return Ok(code::ERROR);
    };
    let policy = match args.on_conflict {
        OnConflict::Fail => ConflictPolicy::Fail,
        OnConflict::Skip => ConflictPolicy::Skip,
        OnConflict::Suffix => ConflictPolicy::Suffix,
    };
    let (plan, adjusted) = build_with_policy(&RealFs, &evaluation.candidates, policy);

    if args.format == Format::Table {
        output::plan_table(&plan, &adjusted, args.all, action);
    }
    for i in edict_engine::links::broken_links(&RealFs, &plan) {
        err!("warning: the link {} will not find its target from the new folder", plan.rows[i].source.display());
    }
    let unreadable = &scanned.errors;
    let blocked = if unreadable.iter().any(|(p, _)| is_given(p, &args.paths)) {
        Some((code::ERROR, "a given path can't be read"))
    } else if !plan.is_clean() {
        Some((
            code::PLAN_PROBLEMS,
            "fix the problems above, or add --on-conflict skip to leave those files as they are",
        ))
    } else {
        None
    };
    let (code, outcome) = match blocked {
        Some((code, why)) => {
            if args.apply {
                err!("nothing was {done}: {why}");
            } else {
                err!("this can't run: {why}");
            }
            (code, None)
        }
        None if args.apply => apply(data_dir, r, &plan, args.on_error)?,
        None => {
            if plan.change_count() > 0 && args.format == Format::Table {
                err!("dry run: nothing was {done} (add --apply to {what})");
            }
            (0, None)
        }
    };
    if args.format == Format::Json {
        output::run_json(&plan, &adjusted, unreadable, outcome.as_ref())?;
    }
    Ok(code)
}

/// Whether a path the scan could not read is one the user named, not an
/// entry below it.
fn is_given(path: &Path, given: &[PathBuf]) -> bool {
    given.iter().any(|g| g == path || canonicalize(g).is_ok_and(|g| g == path))
}

/// Renames. Gives the exit code, and the outcome unless nothing was started.
fn apply(data_dir: Option<PathBuf>, recipe: &Recipe, plan: &Plan, on_error: OnError) -> Result<(u8, Option<Outcome>)> {
    if plan.ops.is_empty() {
        err!("nothing to do");
        return Ok((0, None));
    }
    let store = open_store(data_dir)?;
    let _lock = store.lock()?;
    if let Some(code) = refuse_if_incomplete(&store)? {
        return Ok((code, None));
    }
    RENAMING.store(true, Ordering::SeqCst);
    if CANCEL.load(Ordering::SeqCst) {
        err!("cancelled");
        return Ok((code::ERROR, None));
    }
    let header = exec::header(&store, RunKind::Run, None, serde_json::to_value(recipe).ok(), &plan.ops);
    let mut ex = Executor::begin(&RealFs, &store, header, plan.ops.clone()).context("cannot write the run journal")?;
    let outcome = execute(&mut ex, on_error, RunKind::Run)?;
    Ok((outcome.code(), Some(outcome)))
}

/// How a run ended, with every error met on the way.
struct Outcome {
    summary: exec::Summary,
    errors: Vec<String>,
    /// An undo left files alone because they were replaced since the rename.
    replaced: bool,
}

impl Outcome {
    /// Writes the end of the run and prints its summary.
    fn finish(ex: &mut Executor<'_>, errors: Vec<String>, kind: RunKind) -> Result<Self> {
        let summary = ex.finish().context("cannot finish the run journal")?;
        output::summary(&summary, kind);
        Ok(Self { summary, errors, replaced: false })
    }

    fn code(&self) -> u8 {
        match self.summary.status {
            EndStatus::Complete => 0,
            EndStatus::RolledBack => code::ROLLED_BACK,
            EndStatus::Partial | EndStatus::Abandoned => code::PARTIAL,
        }
    }
}

/// Drives the executor according to the error policy and prints the outcome.
fn execute(ex: &mut Executor<'_>, on_error: OnError, kind: RunKind) -> Result<Outcome> {
    let mut progress = output::Progress::new(ex.ops().len());
    let mut errors = Vec::new();
    let mut replaced = false;
    loop {
        match ex.run(&CANCEL, &mut |done, total| progress.tick(done, total)) {
            Stop::Finished => break,
            Stop::Failed { index, error } => {
                let failed = format!("{}: {error}", output::describe(&ex.ops()[index]));
                err!("failed: {}", plain(&failed));
                errors.push(failed);
                replaced |= exec::is_replaced(&error);
                if on_error == OnError::Skip {
                    let issues = ex.skip(&error.to_string());
                    warn_issues(&issues, &mut errors);
                    continue;
                }
            }
            Stop::Cancelled => {}
        }
        if on_error == OnError::Rollback {
            rollback(ex, &mut errors);
        } else {
            warn_issues(&ex.settle(), &mut errors);
        }
        break;
    }
    progress.finish();
    let outcome = Outcome::finish(ex, errors, kind)?;
    Ok(Outcome { replaced, ..outcome })
}

fn rollback(ex: &mut Executor<'_>, errors: &mut Vec<String>) {
    err!("rolling back…");
    warn_issues(&ex.rollback(), errors);
}

fn warn_issues(issues: &[exec::Issue], errors: &mut Vec<String>) {
    for issue in issues {
        let message = format!("could not revert {}: {}", output::describe(&issue.op), issue.error);
        err!("warning: {}", plain(&message));
        errors.push(message);
    }
}

fn history(store: &Store, format: Format) -> Result<u8> {
    let undone = store.undone()?;
    let mut runs = Vec::new();
    for r in store.runs()? {
        match r {
            Ok(r) => runs.push(r),
            Err((p, e)) => err!("warning: unreadable journal {}: {e}", p.display()),
        }
    }
    match format {
        Format::Table => output::history_table(&runs, &undone),
        Format::Json => output::history_json(&runs, &undone)?,
    }
    Ok(0)
}

fn pick_run(store: &Store, which: &str) -> Result<String> {
    if which != "last" {
        return match store.find(which) {
            Ok(_) => Ok(which.to_owned()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => bail!("no run with id {which} (see edict history)"),
            Err(e) => Err(e).with_context(|| format!("cannot read run {which}")),
        };
    }
    store.last_undoable()?.context("there is no run to undo")
}

fn undo(store: &Store, which: &str, replaced: bool) -> Result<u8> {
    let _lock = store.lock()?;
    if let Some(code) = refuse_if_incomplete(store)? {
        return Ok(code);
    }
    catch_ctrl_c()?;
    RENAMING.store(true, Ordering::SeqCst);
    let id = pick_run(store, which)?;
    let mut ops = store.undo_ops(&id)?;
    if replaced {
        recover::accept_replaced(&RealFs, &mut ops)?;
    }
    err!("undoing run {id} ({})", output::operations(ops.len()));
    let header = exec::header(store, RunKind::Undo, Some(id.clone()), None, &ops);
    let mut ex = Executor::begin(&RealFs, store, header, ops).context("cannot write the undo journal")?;
    // Files changed since the run are skipped and reported, never forced.
    let outcome = execute(&mut ex, OnError::Skip, RunKind::Undo)?;
    if outcome.summary.status != EndStatus::Complete {
        err!("try the rest again with: edict undo {which}");
        if outcome.replaced {
            err!("to give replaced files their old names too: edict undo {which} --replaced");
        }
        err!("to undo an earlier run instead: edict undo RUN (see edict history)");
    }
    Ok(outcome.code())
}

fn recover_cmd(store: &Store, resume: bool, without_missing: bool) -> Result<u8> {
    let _lock = store.lock()?;
    let incomplete = store.incomplete()?;
    if incomplete.is_empty() {
        err!("no interrupted runs");
        return Ok(0);
    }
    catch_ctrl_c()?;
    RENAMING.store(true, Ordering::SeqCst);
    let mut worst = 0;
    for journal in incomplete {
        let id = &journal.header.run_id;
        if CANCEL.load(Ordering::SeqCst) {
            err!("run {id} still needs recovery");
            worst = worst.max(code::INCOMPLETE_RUN);
            continue;
        }
        let mut found = recover::analyse(&RealFs, &journal)?;
        if let Some(obstacle) = &found.obstacle {
            err!("run {id}: {obstacle}");
            if !without_missing {
                err!("nothing was changed; connect the drive or bring the files back and try again,");
                err!(
                    "or go on without them: edict recover --{} --without-missing",
                    if resume { "resume" } else { "rollback" }
                );
                worst = worst.max(code::INCOMPLETE_RUN);
                continue;
            }
        }
        if without_missing {
            found = found.leave_out();
        }
        let left_out = found.status.iter().filter(|s| **s == exec::OpStatus::Skipped).count() > journal.skipped.len();
        err!("run {id}: {} of {} operations had been applied", found.done(), found.status.len());
        for (files, what) in [(&found.missing, "not found"), (&found.moved_back, "moved back by hand")] {
            for file in files {
                err!("{what}: {}", output::describe(&journal.ops[file[0]]));
            }
        }
        let mut ex = Executor::resume(&RealFs, &journal, found)?;
        // A rollback that was interrupted can only be finished.
        let code = if resume && !journal.rolled_back {
            execute(&mut ex, OnError::Skip, journal.header.kind)?.code()
        } else {
            let mut errors = Vec::new();
            rollback(&mut ex, &mut errors);
            let outcome = Outcome::finish(&mut ex, errors, journal.header.kind)?;
            if outcome.summary.status == EndStatus::RolledBack && !left_out { 0 } else { code::PARTIAL }
        };
        worst = worst.max(code);
    }
    Ok(worst)
}
