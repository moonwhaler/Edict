//! Wires the UI to state, the preview worker and the rename thread.

mod by_example;
mod counts;
mod groups;
mod palette;
mod selection;
mod trials;
mod undo;
mod view;
mod wire_files;
mod wire_inspect;
mod wire_problems;
mod wire_recipe;
mod wire_run;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use edict_engine::journal::{EndStatus, RunKind};
use edict_engine::library::{self, Entry, Preset};
use edict_engine::names::NameRules;
use edict_engine::plan::ConflictPolicy;
use edict_engine::recipe::{self, Recipe};
use edict_engine::store::Store;
use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};

use crate::persist::{self, Dirs, Settings, Workspace};
use crate::preview::PreviewModel;
use crate::recipe_edit::FieldView;
use crate::recipe_edit::{self, Edit};
use crate::runner::{self, Choice, Event, Work};
use crate::worker::{Inputs, Job, Worker};
use crate::{
    AppWindow, CompanionRow, DiffPart, Field, FixOffer, FlowRow, GoalCard, Goals, HistoryRow, LibraryItem, Names,
    ParamField, PinRow, ProblemGroup, Problems, SentencePart, Span, StepCard, StepForm, Strings, Theme, TokenChip,
    Util,
};
use view::*;

/// Every word of `query` appears in `text`, ignoring case.
fn matches_words(text: &str, query: &str) -> bool {
    let text = text.to_lowercase();
    query.split_whitespace().all(|w| text.contains(&w.to_lowercase()))
}

enum Prompt {
    SaveAs,
    Preset(usize),
    /// Name for a new group that starts with this step.
    NewGroup(usize),
    /// New name for the group this step is in.
    RenameGroup(usize),
}

/// What to do once the user agrees to discard unsaved recipe edits.
enum Pending {
    Load(usize),
    New,
    /// A built-in starter picked from the goals gallery, by name.
    Starter(String),
}

struct State {
    dirs: Option<Dirs>,
    settings: Settings,
    inputs: Inputs,
    excluded: HashSet<PathBuf>,
    removed: HashSet<PathBuf>,
    /// New names typed by hand, by file. Kept with the session, not the recipe.
    manual: HashMap<PathBuf, String>,
    /// The "starters that fit these files" strip was closed.
    goals_dismissed: bool,
    recipe: Recipe,
    /// File path or `starter:<name>`.
    source: Option<String>,
    /// Text of the source when loaded, to keep comments on save.
    original: Option<String>,
    dirty: bool,
    params: HashMap<String, String>,
    selected_step: i32,
    library: Vec<Entry>,
    presets: Vec<Preset>,
    generation: u64,
    rescan: bool,
    anchor: Option<usize>,
    /// The conditions offered for the selected files ("files like these").
    likes: Vec<crate::cond_edit::Row>,
    prompt: Option<Prompt>,
    pending: Option<Pending>,
    options_open: bool,
    run: Option<runner::Handle>,
    last_run: Option<String>,
    close_after_run: bool,
    /// The focused file through every step (the step editor's result line).
    trace: Option<edict_engine::pipeline::Trace>,
    /// 0 Simple, 1 Workbench.
    mode: i32,
    wb: crate::workbench::Workbench,
    /// Recipe text typed in the Workbench, applied after a short pause.
    pending_text: Option<String>,
    /// A recipe change comes from the text view: don't rewrite its text.
    from_text: bool,
    /// Undo and redo for edits.
    history: undo::History,
    trials: trials::Trials,
    /// Value counts for the details panel: the running count's stop flag
    /// and number, and the last finished count (per value, of how many).
    count_cancel: Arc<std::sync::atomic::AtomicBool>,
    count_serial: u64,
    counts: Option<(HashMap<&'static str, usize>, usize)>,
    /// Groups of steps that are folded (by name; kept for the session).
    collapsed: HashSet<String>,
    /// The checked proposals the "rename by example" panel shows.
    example: Vec<by_example::Checked>,
    /// The name last typed there, to ask again when the second example changes.
    example_wanted: String,
    /// The groups the Problems panel shows: their files and their fixes.
    problem_groups: Vec<(Vec<PathBuf>, Vec<crate::fixes::Fix>)>,
}

impl State {
    fn readonly(&self) -> bool {
        self.source.as_deref().is_some_and(|s| s.starts_with("starter:"))
    }

    fn workspace(&self) -> Workspace {
        Workspace {
            inputs: self.inputs.clone(),
            excluded: self.excluded.iter().cloned().collect(),
            manual: self.manual.iter().map(|(p, n)| (p.clone(), n.clone())).collect(),
            recipe_text: recipe::save("", &self.recipe).unwrap_or_default(),
            recipe_source: self.source.clone(),
            recipe_original: self.original.clone(),
            dirty: self.dirty,
            params: self.params.clone(),
        }
    }
}

fn empty_recipe(name: &str) -> Recipe {
    Recipe::new(name)
}

fn policy(i: i32) -> ConflictPolicy {
    match i {
        1 => ConflictPolicy::Skip,
        2 => ConflictPolicy::Suffix,
        _ => ConflictPolicy::Fail,
    }
}

/// Moves a path along renames that took effect (files and parent folders).
fn follow(path: &Path, moves: &[(PathBuf, PathBuf)]) -> PathBuf {
    let mut p = path.to_path_buf();
    for (from, to) in moves {
        if p == *from {
            p = to.clone();
        } else if let Ok(rest) = p.strip_prefix(from) {
            p = to.join(rest);
        }
    }
    p
}

fn drop_supported() -> bool {
    if cfg!(any(windows, target_os = "macos")) {
        return true;
    }
    // winit 0.30's Wayland backend emits no drop events; X11 does.
    let backend = std::env::var("SLINT_BACKEND").unwrap_or_default();
    std::env::var_os("WAYLAND_DISPLAY").is_none() || backend.contains("x11")
}

pub struct App {
    _timers: Vec<Timer>,
    #[cfg(test)]
    ctx: Ctx,
}

type Shared = Rc<RefCell<State>>;

struct Ctx {
    ui: slint::Weak<AppWindow>,
    st: Shared,
    model: Rc<PreviewModel>,
    worker: Rc<Worker>,
    /// A second worker that only tries fixes ("solves N").
    trials: Rc<Worker>,
    debounce: Rc<Timer>,
    save_timer: Rc<Timer>,
    toast_timer: Rc<Timer>,
    text_timer: Rc<Timer>,
}

impl Clone for Ctx {
    fn clone(&self) -> Self {
        Self {
            ui: self.ui.clone(),
            st: self.st.clone(),
            model: self.model.clone(),
            worker: self.worker.clone(),
            trials: self.trials.clone(),
            debounce: self.debounce.clone(),
            save_timer: self.save_timer.clone(),
            toast_timer: self.toast_timer.clone(),
            text_timer: self.text_timer.clone(),
        }
    }
}

impl Ctx {
    fn ui(&self) -> Option<AppWindow> {
        self.ui.upgrade()
    }

    /// Schedules a preview (debounced) and a workspace save.
    fn changed(&self, rescan: bool) {
        {
            let mut st = self.st.borrow_mut();
            st.generation += 1;
            st.rescan |= rescan;
        }
        if let Some(ui) = self.ui() {
            ui.set_busy(true);
        }
        let c = self.clone();
        self.debounce.start(TimerMode::SingleShot, Duration::from_millis(40), move || c.submit());
        let c = self.clone();
        self.save_timer.start(TimerMode::SingleShot, Duration::from_secs(1), move || c.save_workspace());
    }

    /// The preview job for the current state.
    fn job(&self) -> Job {
        // Before borrowing the state: focus_path reads it too.
        let focus = self.focus_path();
        let mut st = self.st.borrow_mut();
        let job = Job {
            generation: st.generation,
            inputs: Arc::new(st.inputs.clone()),
            recipe: Arc::new(st.recipe.clone()),
            params: st.params.clone(),
            policy: policy(st.settings.policy),
            rules: if st.settings.portable { NameRules::Portable } else { NameRules::CurrentOs },
            excluded: Arc::new(st.excluded.clone()),
            manual: Arc::new(st.manual.clone()),
            removed: Arc::new(st.removed.clone()),
            rescan: st.rescan,
            focus,
            stop_after: if st.mode == 1 { st.wb.stop_at } else { None },
        };
        st.rescan = false;
        job
    }

    fn submit(&self) {
        let job = self.job();
        if job.inputs.paths.is_empty() {
            self.model.clear();
            self.show_counts();
            if let Some(ui) = self.ui() {
                ui.set_busy(false);
            }
            return;
        }
        self.worker.submit(job);
    }

    fn save_workspace(&self) {
        let st = self.st.borrow();
        if let Some(d) = &st.dirs {
            let _ = persist::save_workspace(d, &st.workspace());
        }
    }

    /// Keeps the window's size (logical pixels) for the next start; a
    /// maximized window keeps its last normal size.
    fn remember_window(&self) {
        let Some(ui) = self.ui() else { return };
        let w = ui.window();
        {
            let mut st = self.st.borrow_mut();
            let l = &mut st.settings.layout;
            l.maximized = w.is_maximized();
            if !l.maximized {
                let s = w.size().to_logical(w.scale_factor());
                l.window = Some((s.width.round() as u32, s.height.round() as u32));
            }
        }
        self.save_settings();
    }

    fn save_settings(&self) {
        let st = self.st.borrow();
        if let Some(d) = &st.dirs {
            let _ = persist::save_settings(d, &st.settings);
        }
    }

    fn show_counts(&self) {
        let Some(ui) = self.ui() else { return };
        self.refresh_goals();
        self.refresh_problems();
        self.refresh_cond_notes();
        self.refresh_selection();
        let c = self.model.counts();
        ui.set_count_all(c.all as i32);
        ui.set_count_changes(c.changes as i32);
        ui.set_count_problems(c.problems as i32);
        ui.set_count_unchanged(c.unchanged as i32);
        let st = self.st.borrow();
        ui.set_has_items(!st.inputs.paths.is_empty());
        let runnable = recipe_runnable(&st.recipe, st.source.as_deref());
        // A preview built with "stop here" shows a partial recipe: never renamed.
        let clean =
            self.model.latest().is_some_and(|p| p.plan.is_clean() && !p.plan.ops.is_empty() && p.stop_after.is_none());
        ui.set_can_rename(runnable && clean && st.run.is_none());
    }

    fn show_recent(&self) {
        let Some(ui) = self.ui() else { return };
        let recent: Vec<SharedString> =
            self.st.borrow().settings.recent.iter().map(|p| SharedString::from(p.display().to_string())).collect();
        ui.set_recent(ModelRc::new(VecModel::from(recent)));
    }

    fn toast(&self, text: SharedString, undo: bool) {
        let Some(ui) = self.ui() else { return };
        ui.set_toast(text);
        ui.set_toast_undo(undo);
        ui.set_toast_edit(false);
        let w = self.ui.clone();
        self.toast_timer.start(TimerMode::SingleShot, Duration::from_secs(8), move || {
            if let Some(ui) = w.upgrade() {
                ui.set_toast(SharedString::new());
            }
        });
    }

    /// A toast after an edit, offering to take it back.
    fn toast_edit(&self, text: SharedString) {
        self.toast(text, false);
        if let Some(ui) = self.ui() {
            ui.set_toast_edit(true);
        }
    }

    fn discard_guard(&self, action: Pending) {
        let dirty = self.st.borrow().dirty;
        if dirty {
            self.st.borrow_mut().pending = Some(action);
            if let Some(ui) = self.ui() {
                ui.set_confirm_text(ui.global::<Strings>().invoke_discard_text());
            }
        } else {
            self.perform(action);
        }
    }

    fn perform(&self, action: Pending) {
        match action {
            Pending::Load(i) => self.load_entry(i),
            Pending::Starter(name) => {
                // An editable, unsaved copy: the steps can be changed at once.
                let id = format!("starter:{name}");
                let Some(Ok(loaded)) = library::starters().into_iter().find(|e| e.id == id).map(|e| e.loaded) else {
                    return;
                };
                {
                    let mut st = self.st.borrow_mut();
                    st.recipe = loaded.recipe;
                    st.wb.stop_at = None;
                    st.source = None;
                    st.original = None;
                    st.dirty = true;
                    st.selected_step = if st.recipe.steps.is_empty() { -1 } else { 0 };
                    st.params.clear();
                }
                self.checkpoint();
                self.refresh_recipe();
                self.changed(true);
            }
            Pending::New => {
                let name = self.ui().map(|u| u.global::<Strings>().invoke_untitled().to_string()).unwrap_or_default();
                {
                    let mut st = self.st.borrow_mut();
                    st.recipe = empty_recipe(&name);
                    st.wb.stop_at = None;
                    st.source = None;
                    st.original = None;
                    st.dirty = false;
                    st.selected_step = -1;
                    st.params.clear();
                }
                self.checkpoint();
                self.refresh_recipe();
                self.changed(true);
            }
        }
    }

    fn reload_library(&self) {
        let mut st = self.st.borrow_mut();
        let mut lib = library::starters();
        if let Some(d) = &st.dirs {
            lib.extend(library::list(&d.recipes()).unwrap_or_default());
            st.presets = library::presets(&d.presets()).unwrap_or_default();
        }
        st.library = lib;
    }

    /// Recipe edits: refresh the panel, mark dirty, re-preview.
    fn recipe_changed(&self) {
        self.st.borrow_mut().dirty = true;
        self.checkpoint();
        self.refresh_recipe();
        self.changed(false);
    }

    fn add_paths(&self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        {
            let mut st = self.st.borrow_mut();
            for p in paths {
                if p.is_dir() {
                    st.settings.remember(&p);
                }
                if !st.inputs.paths.contains(&p) {
                    st.inputs.paths.push(p);
                }
            }
        }
        self.save_settings();
        self.show_recent();
        self.changed(true);
        self.show_counts();
    }

    fn load_entry(&self, i: usize) {
        {
            let mut st = self.st.borrow_mut();
            let Some(e) = st.library.get(i).cloned() else { return };
            let Ok(loaded) = e.loaded else { return };
            st.recipe = loaded.recipe;
            st.wb.stop_at = None;
            // A built-in starter opens as an unsaved copy that can be edited at
            // once; a recipe file stays tied to its file.
            let starter = e.id.starts_with("starter:");
            st.source = (!starter).then(|| e.id.clone());
            // The text is kept so the starter's comments survive a save.
            st.original = Some(e.text.clone());
            st.dirty = false;
            st.selected_step = -1;
            st.params.clear();
        }
        self.checkpoint();
        self.refresh_recipe();
        self.changed(true);
    }

    fn save(&self, path: PathBuf) {
        let result = {
            let st = self.st.borrow();
            library::save(&path, &st.recipe, st.original.as_deref())
        };
        match result {
            Ok(()) => {
                {
                    let mut st = self.st.borrow_mut();
                    st.source = Some(path.display().to_string());
                    st.original = std::fs::read_to_string(&path).ok();
                    st.dirty = false;
                }
                self.reload_library();
                self.refresh_recipe();
                self.save_workspace();
            }
            Err(e) => self.toast(e.into(), false),
        }
    }

    fn start_work(&self, work: Work) {
        let Some(dir) = self.st.borrow().dirs.as_ref().map(|d| d.data.clone()) else { return };
        if self.st.borrow().run.is_some() {
            return;
        }
        let handle = runner::start(dir, work, move |ev| {
            let _ = slint::invoke_from_event_loop(move || {
                RUN_SINK.with(|sink| {
                    if let Some(f) = sink.borrow().as_ref() {
                        f(ev);
                    }
                });
            });
        });
        self.st.borrow_mut().run = Some(handle);
        if let Some(ui) = self.ui() {
            ui.set_running(true);
            ui.set_progress(0.0);
            ui.set_progress_text(SharedString::new());
            ui.set_failure(SharedString::new());
        }
        self.show_counts();
    }

    fn on_run_event(&self, ev: Event) {
        let Some(ui) = self.ui() else { return };
        let strings = ui.global::<Strings>();
        match ev {
            Event::Progress { done, total } => {
                ui.set_progress(if total == 0 { 1.0 } else { done as f32 / total as f32 });
                ui.set_progress_text(format!("{done} / {total}").into());
            }
            Event::Failed { what, error, changed } => {
                let why = if changed { strings.invoke_changed_since_preview().to_string() } else { error };
                ui.set_failure(strings.invoke_op_failed(what.into(), why.into()));
            }
            Event::Done(o) => {
                // Older edit states name files that have just moved.
                self.reset_history();
                ui.set_running(false);
                ui.set_failure(SharedString::new());
                ui.set_recovery(SharedString::new());
                let close = {
                    let mut st = self.st.borrow_mut();
                    st.run = None;
                    // Paths the app holds follow the renames.
                    st.inputs.paths = st.inputs.paths.iter().map(|p| follow(p, &o.moves)).collect();
                    st.excluded = st.excluded.iter().map(|p| follow(p, &o.moves)).collect();
                    // A hand-made name has done its job once its file is renamed.
                    st.manual.retain(|p, _| !o.moves.iter().any(|(from, _)| from == p));
                    st.removed = st.removed.iter().map(|p| follow(p, &o.moves)).collect();
                    if o.kind == RunKind::Run && o.done > 0 && o.status != EndStatus::RolledBack {
                        st.last_run = Some(o.run_id.clone());
                    } else if o.kind == RunKind::Undo {
                        st.last_run = None;
                    }
                    if let Some(d) = &st.dirs {
                        let _ = Store::open(&d.data).and_then(|s| s.prune(st.settings.keep_runs, persist::KEEP_DAYS));
                    }
                    st.close_after_run
                };
                if close {
                    self.save_workspace();
                    let _ = slint::quit_event_loop();
                    return;
                }
                let msg = if let Some(e) = o.error {
                    e.into()
                } else {
                    match (o.kind, o.status) {
                        (_, EndStatus::RolledBack) => strings.invoke_rolled_back(),
                        (_, EndStatus::Partial) => strings.invoke_partial(o.done as i32, o.skipped as i32),
                        (RunKind::Undo, _) => strings.invoke_undone(o.done as i32),
                        (RunKind::Run, _) => match self.model.latest().map(|p| p.action) {
                            Some(edict_engine::plan::Action::Copy) => strings.invoke_copied(o.done as i32),
                            Some(edict_engine::plan::Action::MoveTo) => strings.invoke_moved(o.done as i32),
                            _ => strings.invoke_renamed(o.done as i32),
                        },
                    }
                };
                let undo = self.st.borrow().last_run.is_some() && o.kind == RunKind::Run;
                self.toast(msg, undo);
                self.changed(true);
                if ui.get_history_open() {
                    self.load_history();
                }
            }
        }
    }

    fn load_history(&self) {
        let Some(ui) = self.ui() else { return };
        let st = self.st.borrow();
        let Some(d) = &st.dirs else { return };
        let Ok(store) = Store::open(&d.data) else { return };
        let undone = store.undone().unwrap_or_default();
        let mut rows: Vec<HistoryRow> = store
            .journals()
            .unwrap_or_default()
            .into_iter()
            .filter_map(Result::ok)
            .map(|j| {
                let status = match j.end {
                    None => "interrupted",
                    Some(EndStatus::Complete) => "complete",
                    Some(EndStatus::Partial) => "partial",
                    Some(EndStatus::RolledBack) => "rolled back",
                    Some(EndStatus::Abandoned) => "abandoned",
                };
                let is_undone = undone.contains(&j.header.run_id);
                HistoryRow {
                    id: j.header.run_id.clone().into(),
                    time: j
                        .header
                        .created
                        .to_zoned_datetime(jiff::tz::TimeZone::system())
                        .strftime("%Y-%m-%d %H:%M")
                        .to_string()
                        .into(),
                    is_undo: j.header.kind == RunKind::Undo,
                    renames: j.rename_count() as i32,
                    status: status.into(),
                    undone: is_undone,
                    can_undo: j.end.is_some() && !j.applied().is_empty() && !is_undone,
                }
            })
            .collect();
        rows.reverse();
        ui.set_history(ModelRc::new(VecModel::from(rows)));
    }
}

fn recipe_runnable(r: &Recipe, source: Option<&str>) -> bool {
    recipe_issues(r, recipe_base(source)).is_empty()
}

/// The folder of a recipe file (lookup files are relative to it); none for
/// starters and unsaved recipes.
fn recipe_base(source: Option<&str>) -> Option<&Path> {
    source.filter(|s| !s.starts_with("starter:")).and_then(|s| Path::new(s).parent())
}

/// Blocking problems of the recipe as edited (same checks as loading a file).
fn recipe_issues(r: &Recipe, base: Option<&Path>) -> Vec<String> {
    match recipe::save("", r).map(|t| recipe::parse_with_base(&t, base)) {
        Ok(Ok(l)) => {
            l.issues.into_iter().filter(|i| i.blocks_run).map(|i| format!("{}: {}", i.path, i.message)).collect()
        }
        Ok(Err(e)) => vec![e.to_string()],
        Err(e) => vec![e.to_string()],
    }
}

pub fn install(ui: &AppWindow, args: Vec<PathBuf>, dirs: Option<Dirs>) -> Result<App, Box<dyn std::error::Error>> {
    let mut settings = dirs.as_ref().map(persist::load_settings).unwrap_or_default();
    settings.layout = settings.layout.clone().sanitized();
    // Before any text is read. Tests look texts up in English, whatever
    // language the machine they run on speaks.
    let language = if cfg!(test) { "en" } else { settings.language.as_str() };
    if !language.is_empty() {
        let _ = slint::select_bundled_translation(language);
    }
    let (ws, missing) = dirs.as_ref().map(persist::load_workspace).unwrap_or_default();
    let untitled = ui.global::<Strings>().invoke_untitled().to_string();
    let (recipe, source, original, dirty) =
        match recipe::parse_with_base(&ws.recipe_text, recipe_base(ws.recipe_source.as_deref())) {
            Ok(l) if !ws.recipe_text.is_empty() => {
                // A session saved while a built-in starter was open (older
                // versions locked those) comes back as an editable copy.
                let source = ws.recipe_source.clone().filter(|s| !s.starts_with("starter:"));
                (l.recipe, source, ws.recipe_original.clone(), ws.dirty)
            }
            _ => (empty_recipe(&untitled), None, None, false),
        };
    let mut inputs = ws.inputs.clone();
    if !args.is_empty() {
        inputs.paths = args;
    }
    let st = Rc::new(RefCell::new(State {
        dirs,
        settings,
        inputs,
        excluded: ws.excluded.into_iter().collect(),
        manual: ws.manual.into_iter().collect(),
        removed: HashSet::new(),
        goals_dismissed: false,
        recipe,
        source,
        original,
        dirty,
        params: ws.params,
        selected_step: -1,
        library: Vec::new(),
        presets: Vec::new(),
        generation: 0,
        rescan: true,
        anchor: None,
        likes: Vec::new(),
        prompt: None,
        pending: None,
        options_open: false,
        run: None,
        last_run: None,
        close_after_run: false,
        trace: None,
        mode: 0,
        wb: crate::workbench::Workbench::new(),
        pending_text: None,
        from_text: false,
        history: undo::History::default(),
        problem_groups: Vec::new(),
        example: Vec::new(),
        example_wanted: String::new(),
        collapsed: HashSet::new(),
        trials: trials::Trials::default(),
        count_cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        count_serial: 0,
        counts: None,
    }));

    let model = Rc::new(PreviewModel::default());
    ui.set_rows(ModelRc::from(model.clone()));
    let weak = ui.as_weak();
    let worker = Rc::new(Worker::spawn_with_progress(
        move |p| {
            let _ = slint::invoke_from_event_loop(move || {
                PREVIEW_SINK.with(|sink| {
                    if let Some(f) = sink.borrow().as_ref() {
                        f(p);
                    }
                });
            });
        },
        move |p| {
            let _ = slint::invoke_from_event_loop(move || {
                PROGRESS_SINK.with(|sink| {
                    if let Some(f) = sink.borrow().as_ref() {
                        f(p);
                    }
                });
            });
        },
        move |t| {
            let _ = slint::invoke_from_event_loop(move || {
                TRACE_SINK.with(|sink| {
                    if let Some(f) = sink.borrow().as_ref() {
                        f(t);
                    }
                });
            });
        },
    ));
    let ctx = Ctx {
        ui: weak.clone(),
        st: st.clone(),
        model: model.clone(),
        worker,
        trials: Rc::new(Worker::spawn_with_progress(
            move |p| {
                let _ = slint::invoke_from_event_loop(move || {
                    TRIAL_SINK.with(|sink| {
                        if let Some(f) = sink.borrow().as_ref() {
                            f(p);
                        }
                    });
                });
            },
            |_| {},
            |_| {},
        )),
        debounce: Rc::new(Timer::default()),
        save_timer: Rc::new(Timer::default()),
        toast_timer: Rc::new(Timer::default()),
        text_timer: Rc::new(Timer::default()),
    };
    {
        let c = ctx.clone();
        PREVIEW_SINK.with(|sink| {
            *sink.borrow_mut() = Some(Box::new(move |p: crate::worker::Preview| {
                if p.generation != c.st.borrow().generation {
                    return; // outdated
                }
                let Some(ui) = c.ui() else { return };
                let s = ui.global::<Strings>();
                let mut parts: Vec<String> = Vec::new();
                if p.not_matching > 0 {
                    parts.push(s.invoke_not_matching(p.not_matching as i32).into());
                }
                if p.hidden_skipped > 0 {
                    parts.push(s.invoke_hidden_skipped(p.hidden_skipped as i32).into());
                }
                if p.scan_errors > 0 {
                    parts.push(s.invoke_unreadable(p.scan_errors as i32).into());
                }
                if p.when_dropped > 0 {
                    parts.push(s.invoke_when_dropped(p.when_dropped as i32).into());
                }
                if p.discovered > 0 {
                    parts.push(s.invoke_companions_found(p.discovered as i32).into());
                }
                if let Some(e) = &p.output_error {
                    parts.push(e.clone());
                }
                let note = SharedString::from(parts.join(" · "));
                ui.set_rename_action(match p.action {
                    edict_engine::plan::Action::Rename => 0,
                    edict_engine::plan::Action::MoveTo => 1,
                    edict_engine::plan::Action::Copy => 2,
                });
                ui.set_progress_meta(SharedString::new());
                c.st.borrow_mut().trace = p.trace.clone();
                let present: HashSet<PathBuf> = p.plan.rows.iter().map(|r| r.source.clone()).collect();
                c.model.set(Arc::new(p));
                let first = c.model.source(0);
                {
                    let mut st = c.st.borrow_mut();
                    if st.mode == 1 {
                        st.wb.prune(&|p| present.contains(p));
                        if st.wb.focus.is_none()
                            && let Some(f) = first
                        {
                            st.wb.show(f);
                        }
                    }
                }
                c.refresh_result();
                c.refresh_tokens();
                ui.set_note(note);
                ui.set_busy(false);
                c.show_counts();
                c.refresh_workbench();
            }));
        });
    }

    {
        let c = ctx.clone();
        TRACE_SINK.with(|sink| {
            *sink.borrow_mut() = Some(Box::new(move |t: crate::worker::TraceResult| {
                if t.generation != c.st.borrow().generation {
                    return;
                }
                c.st.borrow_mut().trace = t.trace;
                c.refresh_result();
                c.refresh_workbench();
            }));
        });
    }
    {
        let c = ctx.clone();
        RUN_SINK.with(|sink| *sink.borrow_mut() = Some(Box::new(move |ev| c.on_run_event(ev))));
    }
    {
        let c = ctx.clone();
        PROGRESS_SINK.with(|sink| {
            *sink.borrow_mut() = Some(Box::new(move |p: crate::worker::Progress| {
                if p.generation != c.st.borrow().generation {
                    return;
                }
                let Some(ui) = c.ui() else { return };
                let text = if p.done >= p.total {
                    SharedString::new()
                } else {
                    ui.global::<Strings>().invoke_reading_meta(p.done as i32, p.total as i32)
                };
                ui.set_progress_meta(text);
            }));
        });
    }

    // Initial UI state.
    {
        let s = st.borrow();
        ui.global::<Theme>().set_mode(s.settings.theme);
        ui.global::<Theme>().set_density(s.settings.density.clamp(0, 2));
        ui.set_theme_mode(s.settings.theme);
        ui.set_language(match s.settings.language.as_str() {
            "en" => 1,
            "de" => 2,
            _ => 0,
        });
        ui.set_policy(s.settings.policy);
        ui.set_portable(s.settings.portable);
        ui.set_keep_runs(i32::try_from(s.settings.keep_runs).unwrap_or(i32::MAX));
        ui.set_recursive(s.inputs.recursive);
        ui.set_drop_supported(drop_supported());
        let l = &s.settings.layout;
        ui.set_recipe_ratio(l.recipe_ratio);
        ui.set_recipe_open(l.recipe_open_narrow);
        ui.set_wb_ratio(l.workbench_ratio);
        ui.set_mode(l.mode);
        if let Some((w, h)) = l.window {
            ui.window().set_size(slint::LogicalSize::new(w as f32, h as f32));
        }
        if l.maximized {
            ui.window().set_maximized(true);
        }
    }
    ui.set_library(ModelRc::new(VecModel::from(
        recipe_edit::LIBRARY
            .iter()
            .map(|(group, kind)| LibraryItem { group: (*group).into(), kind: (*kind).into() })
            .collect::<Vec<_>>(),
    )));
    ctx.reload_library();
    {
        let mut st = st.borrow_mut();
        st.mode = st.settings.layout.mode;
    }
    ctx.refresh_recipe();
    ctx.show_recent();
    ctx.show_counts();
    if missing > 0 {
        ctx.toast(ui.global::<Strings>().invoke_restored_missing(missing as i32), false);
    } else if !st.borrow().settings.layout.workbench_hint_seen && st.borrow().dirs.is_some() {
        st.borrow_mut().settings.layout.workbench_hint_seen = true;
        ctx.save_settings();
        ctx.toast(ui.global::<Strings>().invoke_workbench_hint(), false);
    }
    ctx.changed(true);

    // Old journals (whole undo chains) beyond the retention settings.
    if let Some(d) = &st.borrow().dirs
        && let Ok(store) = Store::open(&d.data)
    {
        let _ = store.prune(st.borrow().settings.keep_runs, persist::KEEP_DAYS);
    }

    // Interrupted run from a previous session?
    if let Some(d) = &st.borrow().dirs
        && let Ok(store) = Store::open(&d.data)
        && let Some(j) = store.incomplete().ok().and_then(|v| v.into_iter().next())
    {
        let applied = edict_engine::recover::analyse(&edict_engine::fs::RealFs, &j)
            .map(|s| s.iter().filter(|x| **x == edict_engine::exec::OpStatus::Done).count())
            .unwrap_or(0);
        ui.set_recovery(ui.global::<Strings>().invoke_recovery_text(applied as i32, j.ops.len() as i32));
    }

    {
        use crate::dates;
        let shown = |p: Option<dates::Parts>| match p {
            Some(p) => crate::DateParts {
                valid: true,
                year: p.year,
                month: p.month,
                day: p.day,
                hour: p.hour,
                minute: p.minute,
                timed: p.timed,
                level: p.level,
            },
            None => crate::DateParts::default(),
        };
        let d = ui.global::<crate::Dates>();
        // Tests always get weeks that start on Monday.
        let week_start = if cfg!(test) { 0 } else { dates::week_start(&dates::time_locale()) };
        d.set_week_start(week_start);
        d.on_parse(move |text| shown(dates::parse(&text)));
        d.on_grid(move |year, month| {
            let (offset, days, before) = dates::grid(year, month, week_start);
            crate::MonthGrid { offset, days, before }
        });
        d.on_text(|year, month, day, hour, minute, timed| {
            let level = if timed { 3 } else { 2 };
            dates::text(dates::Parts { year, month, day, hour, minute, timed, level }).into()
        });
        d.on_coarse(|year, month, level| {
            let level = level.clamp(0, 1);
            dates::text(dates::Parts { year, month, day: 1, hour: 0, minute: 0, timed: false, level }).into()
        });
        d.on_today(move || shown(Some(dates::parts(dates::today()))));
        d.on_preset(move |id| shown(dates::preset(&id, dates::today()).map(dates::parts)));
    }
    {
        ui.global::<Util>().on_matches(|text, query| matches_words(&text, &query));
        let weak = ui.as_weak();
        ui.global::<Util>().on_first_match(move |values, labels, key, query| {
            let Some(ui) = weak.upgrade() else { return -1 };
            let strings = ui.global::<Strings>();
            let n = values.row_count().max(labels.row_count());
            (0..n)
                .find(|&i| {
                    let label = labels.row_data(i).filter(|_| i < labels.row_count()).unwrap_or_else(|| {
                        strings.invoke_choice_label_for(key.clone(), values.row_data(i).unwrap_or_default())
                    });
                    matches_words(&label, &query)
                })
                .map_or(-1, |i| i as i32)
        });
    }
    {
        // "Insert value": the first value the search matches.
        let weak = ui.as_weak();
        ui.global::<crate::TokenSearch>().on_first(move |tokens, query| {
            let Some(ui) = weak.upgrade() else { return SharedString::new() };
            let strings = ui.global::<Strings>();
            tokens
                .iter()
                .find(|t| {
                    let text = format!(
                        "{} {} {} {}",
                        strings.invoke_token_label(t.name.clone()),
                        t.name,
                        t.value,
                        strings.invoke_token_group(t.group.clone())
                    );
                    matches_words(&text, &query)
                })
                .map(|t| t.name)
                .unwrap_or_default()
        });
    }
    {
        // Engine messages in the user's language.
        let weak = ui.as_weak();
        crate::messages::set_translator(Box::new(move |k| {
            weak.upgrade()
                .map(|ui| {
                    let [a, b, c] = k.args.clone();
                    ui.global::<Strings>().invoke_issue(k.code.into(), a.into(), b.into(), c.into()).to_string()
                })
                .unwrap_or_default()
        }));
    }
    wire(ui, &ctx);
    {
        let c = ctx.clone();
        TRIAL_SINK.with(|sink| *sink.borrow_mut() = Some(Box::new(move |p: crate::worker::Preview| c.on_trial(p))));
        let c = ctx.clone();
        counts::COUNT_SINK
            .with(|sink| *sink.borrow_mut() = Some(Box::new(move |r: counts::Counted| c.show_value_counts(r))));
        let c = ctx.clone();
        ui.global::<crate::Details>().on_opened(move || c.start_value_counts());
        let groups = ui.global::<crate::Groups>();
        let c = ctx.clone();
        groups.on_action(move |i, what| c.group_action(i.max(0) as usize, &what));
        let c = ctx.clone();
        groups.on_toggled(move |i, on| c.group_toggled(i.max(0) as usize, on));
        let example = ui.global::<crate::Example>();
        let c = ctx.clone();
        example.on_changed(move |wanted| {
            // An empty text is the panel opening: start from the file's name.
            if wanted.is_empty() {
                c.example_reset();
            } else {
                c.example_changed(&wanted);
            }
        });
        let c = ctx.clone();
        example.on_second_changed(move || c.example_second_changed());
        let c = ctx.clone();
        example.on_use(move |i| c.example_use(i.max(0) as usize));
        let c = ctx.clone();
        ui.global::<crate::Palette>().on_search(move |q| c.palette_search(&q));
        let c = ctx.clone();
        ui.global::<crate::Palette>().on_run(move |id| c.palette_run(&id));
    }
    ctx.reset_history();
    Ok(App {
        _timers: Vec::new(),
        #[cfg(test)]
        ctx: ctx.clone(),
    })
}

type Sink<T> = RefCell<Option<Box<dyn Fn(T)>>>;

thread_local! {
    // UI-thread receivers for results posted from worker threads (Rc state is not Send).
    static PREVIEW_SINK: Sink<crate::worker::Preview> = const { RefCell::new(None) };
    static TRIAL_SINK: Sink<crate::worker::Preview> = const { RefCell::new(None) };
    static RUN_SINK: Sink<Event> = const { RefCell::new(None) };
    static PROGRESS_SINK: Sink<crate::worker::Progress> = const { RefCell::new(None) };
    static TRACE_SINK: Sink<crate::worker::TraceResult> = const { RefCell::new(None) };
}

fn pick_files() -> Vec<PathBuf> {
    rfd::FileDialog::new().pick_files().unwrap_or_default()
}

fn pick_folders() -> Vec<PathBuf> {
    rfd::FileDialog::new().pick_folders().unwrap_or_default()
}

fn wire(ui: &AppWindow, ctx: &Ctx) {
    let goals = ui.global::<Goals>();
    goals.set_cards(ModelRc::new(VecModel::from(
        crate::goals::GALLERY
            .iter()
            .map(|(id, kind)| GoalCard { id: (*id).into(), kind: (*kind).into() })
            .collect::<Vec<_>>(),
    )));
    {
        let c = ctx.clone();
        goals.on_picked(move |id| c.discard_guard(Pending::Starter(id.to_string())));
        let c = ctx.clone();
        goals.on_hint(move |id| {
            let Some(hint) = crate::goals::Hint::from_id(&id) else { return };
            let text = format!("schema = 1\nname = \"hint\"\n{}", hint.steps());
            let Ok(loaded) = recipe::parse(&text) else { return };
            {
                let mut st = c.st.borrow_mut();
                st.recipe.steps.extend(loaded.recipe.steps);
                st.selected_step = st.recipe.steps.len() as i32 - 1;
            }
            c.recipe_changed();
            if let Some(ui) = c.ui() {
                let title = ui.global::<Strings>().invoke_step_title(hint.step_kind().into());
                c.toast_edit(ui.global::<Strings>().invoke_step_added(title));
            }
        });
        let c = ctx.clone();
        goals.on_dismissed(move || {
            c.st.borrow_mut().goals_dismissed = true;
            c.refresh_goals();
        });
    }
    wire_files::wire_files(ui, ctx);
    wire_recipe::wire_recipe(ui, ctx);
    wire_inspect::wire_inspect(ui, ctx);
    wire_problems::wire_problems(ui, ctx);
    {
        // Names typed by hand in the list.
        let names = ui.global::<Names>();
        let c = ctx.clone();
        names.on_typed(move |row, text| {
            let Some(path) = c.model.source(row.max(0) as usize) else { return };
            let name = text.trim().to_owned();
            {
                let mut st = c.st.borrow_mut();
                if name.is_empty() {
                    st.manual.remove(&path);
                } else {
                    st.manual.insert(path, name);
                }
            }
            c.checkpoint();
            c.changed(false);
        });
        let c = ctx.clone();
        ui.global::<crate::Selection>().on_act(move |what| c.selection_act(&what));
        let c = ctx.clone();
        ui.global::<crate::Selection>().on_open(move |row, reveal| c.open_file(c.row_file(row), reveal));
        let c = ctx.clone();
        ui.global::<crate::Details>().on_launch(move |reveal| c.open_file(c.focus_path(), reveal));
        let c = ctx.clone();
        names.on_edit_selected(move || {
            // The selected row, as the list shows it now.
            let Some(ui) = c.ui() else { return };
            let Some(path) = c.model.selection().into_iter().next() else { return };
            let row = (0..ui.get_rows().row_count()).find(|&i| c.model.source(i).as_ref() == Some(&path));
            if let Some(row) = row {
                ui.global::<Names>().set_editing(row as i32);
            }
        });
        let c = ctx.clone();
        names.on_inspect(move |row| {
            let Some(path) = c.model.source(row.max(0) as usize) else { return };
            c.set_mode(1);
            c.wb_show(path);
        });
        let c = ctx.clone();
        names.on_reset(move |row| {
            let Some(path) = c.model.source(row.max(0) as usize) else { return };
            if c.st.borrow_mut().manual.remove(&path).is_some() {
                c.checkpoint();
                c.changed(false);
            }
        });
    }
    wire_run::wire_run(ui, ctx);
}

#[cfg(test)]
mod shots;
#[cfg(test)]
mod tests;
