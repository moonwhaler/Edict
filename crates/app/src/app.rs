//! Wires the UI to state, the preview worker and the rename thread.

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
    AppWindow, CompanionRow, DiffPart, Field, FlowRow, HistoryRow, LibraryItem, ParamField, PinRow, Span, StepCard,
    Strings, Theme, TokenChip, Util,
};

/// Every word of `query` appears in `text`, ignoring case.
fn matches_words(text: &str, query: &str) -> bool {
    let text = text.to_lowercase();
    query.split_whitespace().all(|w| text.contains(&w.to_lowercase()))
}

enum Prompt {
    SaveAs,
    Preset(usize),
}

/// What to do once the user agrees to discard unsaved recipe edits.
enum Pending {
    Load(usize),
    New,
}

struct State {
    dirs: Option<Dirs>,
    settings: Settings,
    inputs: Inputs,
    excluded: HashSet<PathBuf>,
    removed: HashSet<PathBuf>,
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
}

impl State {
    fn readonly(&self) -> bool {
        self.source.as_deref().is_some_and(|s| s.starts_with("starter:"))
    }

    fn workspace(&self) -> Workspace {
        Workspace {
            inputs: self.inputs.clone(),
            excluded: self.excluded.iter().cloned().collect(),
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
    // winit 0.30 delivers drops on X11 only (spikes/RESULTS.md, S2).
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
        let w = self.ui.clone();
        self.toast_timer.start(TimerMode::SingleShot, Duration::from_secs(8), move || {
            if let Some(ui) = w.upgrade() {
                ui.set_toast(SharedString::new());
            }
        });
    }

    fn refresh_recipe(&self) {
        let Some(ui) = self.ui() else { return };
        let strings = ui.global::<Strings>();
        let label = |k: &str, v: &str| strings.invoke_choice_label_for(k.into(), v.into()).to_string();
        let st = self.st.borrow();
        let cards: Vec<StepCard> = st
            .recipe
            .steps
            .iter()
            .map(|s| StepCard {
                kind: recipe_edit::kind_of(s).into(),
                summary: recipe_edit::summary(s, &label).into(),
                enabled: s.enabled(),
            })
            .collect();
        ui.set_steps(ModelRc::new(VecModel::from(cards)));
        ui.set_selected_step(st.selected_step);
        let fields: Vec<Field> = if st.selected_step >= 0 {
            recipe_edit::fields(&st.recipe, st.selected_step as usize)
                .into_iter()
                .filter(|f| !f.hidden)
                .map(to_field)
                .collect()
        } else {
            Vec::new()
        };
        ui.set_fields(ModelRc::new(VecModel::from(fields)));
        let options: Vec<Field> = recipe_edit::options(&st.recipe).into_iter().map(to_field).collect();
        ui.set_options(ModelRc::new(VecModel::from(options)));
        ui.set_options_open(st.options_open);
        let params: Vec<ParamField> = st
            .recipe
            .params
            .iter()
            .map(|p| ParamField {
                id: p.id.clone().into(),
                prompt: p.prompt().into(),
                value: st.params.get(&p.id).cloned().or_else(|| p.default.clone()).unwrap_or_default().into(),
            })
            .collect();
        ui.set_params(ModelRc::new(VecModel::from(params)));
        let issues: Vec<SharedString> =
            recipe_issues(&st.recipe, recipe_base(st.source.as_deref())).into_iter().map(Into::into).collect();
        ui.set_issues(ModelRc::new(VecModel::from(issues)));
        ui.set_recipe_name(st.recipe.name.clone().into());
        ui.set_dirty(st.dirty);
        ui.set_readonly(st.readonly());
        let names: Vec<SharedString> = st.library.iter().map(|e| SharedString::from(e.name())).collect();
        ui.set_library_names(ModelRc::new(VecModel::from(names)));
        let current =
            st.source.as_ref().and_then(|s| st.library.iter().position(|e| &e.id == s)).map_or(-1, |i| i as i32);
        ui.set_library_current(current);
        let presets: Vec<SharedString> = st.presets.iter().map(|p| SharedString::from(p.name.clone())).collect();
        ui.set_preset_names(ModelRc::new(VecModel::from(presets)));
        if st.mode == 1 && !st.from_text {
            let text = recipe::save(st.original.as_deref().unwrap_or(""), &st.recipe).unwrap_or_default();
            ui.set_recipe_text(text.into());
            ui.set_text_error(SharedString::new());
        }
        drop(st);
        self.refresh_result();
        self.refresh_workbench();
    }

    /// Shows `path` as the Workbench example.
    fn wb_show(&self, path: PathBuf) {
        self.st.borrow_mut().wb.show(path);
        self.wb_focus_changed();
    }

    fn wb_focus_changed(&self) {
        self.refresh_tokens();
        self.request_trace();
        self.refresh_workbench();
    }

    /// Everything the Workbench page shows, from the latest preview, the
    /// trace of the example and the recipe.
    fn refresh_workbench(&self) {
        use edict_engine::pipeline::TraceState;
        use edict_engine::plan::RowStatus;

        use crate::workbench::diff;
        let Some(ui) = self.ui() else { return };
        let st = self.st.borrow();
        if st.mode != 1 {
            return;
        }
        let parts = |v: Vec<(String, i32)>| {
            ModelRc::new(VecModel::from(
                v.into_iter().map(|(text, kind)| DiffPart { text: text.into(), kind }).collect::<Vec<_>>(),
            ))
        };
        let name_of = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let roots: Vec<PathBuf> = st.inputs.paths.clone();
        // "Photos/2024" for /home/me/Photos/2024/x.jpg added as /home/me/Photos.
        let folder_of = |p: &Path| -> String {
            let parent = p.parent().unwrap_or(Path::new(""));
            for r in &roots {
                let base = if r.is_dir() { r.as_path() } else { r.parent().unwrap_or(Path::new("")) };
                if let Ok(rel) = parent.strip_prefix(base) {
                    let top = name_of(base);
                    let rel = rel.to_string_lossy();
                    return if rel.is_empty() { top } else { format!("{top}/{rel}") };
                }
            }
            parent.display().to_string()
        };
        let latest = self.model.latest();
        let rows: &[edict_engine::plan::Row] = latest.as_ref().map_or(&[], |p| &p.plan.rows);
        let target_of = |r: &edict_engine::plan::Row| r.final_path.as_ref().or(r.target.as_ref()).cloned();
        let focus = st.wb.focus.clone();
        let idx = focus.as_ref().and_then(|f| rows.iter().position(|r| &r.source == f));
        ui.set_wb_has_example(idx.is_some());
        ui.set_wb_file_count(rows.len() as i32);
        ui.set_wb_filter_text(st.recipe.filter.extensions.join(", ").into());
        ui.set_wb_output_mode(match st.recipe.output.as_ref().map(|o| o.mode) {
            Some(recipe::OutputMode::Move) => 1,
            Some(recipe::OutputMode::Copy) => 2,
            _ => 0,
        });
        ui.set_stop_at(st.wb.stop_at.map_or(-1, |s| s as i32));
        ui.set_wb_pool(st.wb.pool.index());
        ui.set_wb_can_back(st.wb.can_back());
        ui.set_wb_can_forward(st.wb.can_forward());
        ui.set_wb_pinned(focus.as_ref().is_some_and(|f| st.wb.pins.contains(f)));

        // Header
        let (mut problem_step, mut problem_text) = (-1, String::new());
        if let (Some(i), Some(f)) = (idx, focus.as_ref()) {
            let row = &rows[i];
            let original = name_of(f);
            let target = target_of(row).unwrap_or_else(|| f.clone());
            ui.set_wb_folder(folder_of(f).into());
            ui.set_wb_original(original.clone().into());
            ui.set_wb_target(parts(diff(&original, &name_of(&target), false)));
            let dest = match latest.as_ref().and_then(|p| p.dest.as_ref()) {
                Some(d) => target
                    .parent()
                    .and_then(|tp| tp.strip_prefix(d).ok())
                    .map(|rel| format!("{}/{}", name_of(d), rel.display()))
                    .unwrap_or_default(),
                None if target.parent() != f.parent() => folder_of(&target),
                None => String::new(),
            };
            ui.set_wb_dest(dest.trim_end_matches('/').to_owned().into());
            if let RowStatus::Problems { problems } = &row.status {
                problem_text = problems.iter().map(ToString::to_string).collect::<Vec<_>>().join("; ");
            }
            let roles = latest.as_ref().map(|p| p.roles.clone()).unwrap_or_default();
            let companions: Vec<CompanionRow> = (i + 1..rows.len())
                .take_while(|&k| roles.get(k) == Some(&2))
                .map(|k| CompanionRow {
                    original: name_of(&rows[k].source).into(),
                    target: target_of(&rows[k]).map(|t| name_of(&t)).unwrap_or_else(|| name_of(&rows[k].source)).into(),
                })
                .collect();
            ui.set_wb_companions(ModelRc::new(VecModel::from(companions)));
        } else {
            ui.set_wb_folder(SharedString::new());
            ui.set_wb_original(SharedString::new());
            ui.set_wb_target(parts(Vec::new()));
            ui.set_wb_dest(SharedString::new());
            ui.set_wb_companions(ModelRc::new(VecModel::from(Vec::<CompanionRow>::new())));
        }

        // Flow: the name after every step, changes marked.
        let trace = st.trace.as_ref().filter(|t| idx.is_some() && focus.as_deref().is_some_and(|f| t.path == f));
        ui.set_wb_companion_of(trace.and_then(|t| t.companion_of.as_deref()).map(&name_of).unwrap_or_default().into());
        let label = |k: &str, v: &str| ui.global::<Strings>().invoke_choice_label_for(k.into(), v.into()).to_string();
        // Trace names are "folders/file": rows show the file name, and the
        // folder only where a step changed it.
        let split = |s: &str| -> (String, String) {
            match s.rsplit_once('/') {
                Some((d, f)) => (d.to_owned(), f.to_owned()),
                None => (String::new(), s.to_owned()),
            }
        };
        let mut prev = trace.map(|t| t.before.clone()).unwrap_or_default();
        let flow: Vec<FlowRow> = st
            .recipe
            .steps
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let stopped = st.wb.stop_at.is_some_and(|k| i > k);
                let state = trace.and_then(|t| t.steps.get(i)).map(|t| &t.state);
                let (prev_dir, prev_file) = split(&prev);
                let same = Vec::new;
                let mut folder = String::new();
                let (code, name, note) = match state {
                    _ if stopped => (6, same(), String::new()),
                    Some(TraceState::Done(n)) => {
                        let (dir, file) = split(n);
                        let d = crate::workbench::change_summary(&diff(&prev_file, &file, true));
                        if dir != prev_dir {
                            folder = dir;
                        }
                        prev = n.clone();
                        (1, d, String::new())
                    }
                    Some(TraceState::Skipped) => (2, same(), String::new()),
                    Some(TraceState::Disabled) => (3, same(), String::new()),
                    Some(TraceState::Failed(m)) => {
                        if problem_step < 0 {
                            problem_step = i as i32;
                            problem_text = m.clone();
                        }
                        (4, Vec::new(), m.clone())
                    }
                    Some(TraceState::NotReached) => (5, Vec::new(), String::new()),
                    None => (0, Vec::new(), String::new()),
                };
                FlowRow {
                    kind: recipe_edit::kind_of(s).into(),
                    summary: recipe_edit::summary(s, &label).into(),
                    enabled: s.enabled(),
                    name: parts(name),
                    folder: folder.into(),
                    state: code,
                    note: note.into(),
                }
            })
            .collect();
        ui.set_wb_flow(ModelRc::new(VecModel::from(flow)));
        ui.set_wb_problem_step(problem_step);
        ui.set_wb_problem_text(problem_text.into());

        // Key facts of the example.
        let facts: Vec<TokenChip> = ui
            .get_tokens()
            .iter()
            .filter(|t| {
                !t.value.is_empty()
                    && matches!(
                        t.name.as_str(),
                        "size"
                            | "modified"
                            | "media.date"
                            | "exif.model"
                            | "audio.artist"
                            | "audio.album"
                            | "audio.track"
                    )
            })
            .collect();
        ui.set_wb_facts(ModelRc::new(VecModel::from(facts)));

        // Pinned files: their end result from the preview.
        let pins: Vec<PinRow> = st
            .wb
            .pins
            .iter()
            .filter_map(|p| rows.iter().find(|r| &r.source == p))
            .map(|r| {
                let original = name_of(&r.source);
                let target = target_of(r).map(|t| name_of(&t)).unwrap_or_else(|| original.clone());
                PinRow {
                    folder: folder_of(&r.source).into(),
                    original: original.clone().into(),
                    target: parts(diff(&original, &target, false)),
                    problem: matches!(r.status, RowStatus::Problems { .. }),
                }
            })
            .collect();
        ui.set_wb_pins(ModelRc::new(VecModel::from(pins)));
    }

    /// Rows of the latest preview for the random picker.
    fn wb_rows(&self) -> Vec<(PathBuf, crate::workbench::RowKind)> {
        use edict_engine::plan::RowStatus;

        use crate::workbench::RowKind;
        let Some(p) = self.model.latest() else { return Vec::new() };
        p.plan
            .rows
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let kind = match &r.status {
                    _ if p.excluded.get(i).copied().unwrap_or(false) => RowKind::Unchanged,
                    RowStatus::Problems { .. } => RowKind::Problem,
                    RowStatus::Ok => RowKind::Changed,
                    RowStatus::Unchanged => RowKind::Unchanged,
                };
                (r.source.clone(), kind)
            })
            .collect()
    }

    /// Switches between Simple (0) and Workbench (1).
    fn set_mode(&self, mode: i32) {
        let stop_cleared = {
            let mut st = self.st.borrow_mut();
            st.mode = mode;
            st.settings.layout.mode = mode;
            if mode == 1 && st.wb.focus.is_none() {
                let first = self.model.selection().into_iter().next().or_else(|| self.model.source(0));
                if let Some(f) = first {
                    st.wb.show(f);
                }
            }
            mode == 0 && st.wb.stop_at.take().is_some()
        };
        if let Some(ui) = self.ui() {
            ui.set_mode(mode);
        }
        self.save_settings();
        if stop_cleared {
            self.changed(false);
        }
        self.refresh_recipe();
        self.wb_focus_changed();
        self.show_counts();
    }

    /// Applies recipe text typed in the Workbench, if it is valid.
    fn apply_text(&self) {
        let Some(text) = self.st.borrow_mut().pending_text.take() else { return };
        let Some(ui) = self.ui() else { return };
        let base = recipe_base(self.st.borrow().source.as_deref()).map(Path::to_path_buf);
        match recipe::parse_with_base(&text, base.as_deref()) {
            Ok(loaded) => {
                {
                    let mut st = self.st.borrow_mut();
                    st.recipe = loaded.recipe;
                    st.original = Some(text);
                    st.dirty = true;
                    let n = st.recipe.steps.len();
                    st.wb.clamp_stop(n);
                    if st.selected_step >= n as i32 {
                        st.selected_step = -1;
                    }
                    st.from_text = true;
                }
                ui.set_text_error(SharedString::new());
                self.refresh_recipe();
                self.st.borrow_mut().from_text = false;
                self.changed(false);
            }
            Err(e) => {
                let msg = e.to_string();
                ui.set_text_error(msg.lines().take(3).collect::<Vec<_>>().join(" ").into());
            }
        }
    }

    /// The step editor's result line: what the selected step does to the
    /// focused file.
    fn refresh_result(&self) {
        let Some(ui) = self.ui() else { return };
        let st = self.st.borrow();
        let (state, before, after, folder) = result_line(st.trace.as_ref(), st.selected_step);
        ui.set_result_state(state);
        ui.set_result_before(before.into());
        ui.set_result_after(after.into());
        ui.set_result_folder(folder.into());
    }

    /// Re-traces the focused file after the selection changed.
    /// The file the result line and the Workbench follow: the Workbench's
    /// example, or the Simple selection (else the first row).
    fn focus_path(&self) -> Option<PathBuf> {
        let st = self.st.borrow();
        let wb = if st.mode == 1 { st.wb.focus.clone() } else { None };
        drop(st);
        wb.or_else(|| self.model.selection().into_iter().next()).or_else(|| self.model.source(0))
    }

    fn request_trace(&self) {
        if let Some(path) = self.focus_path() {
            self.worker.trace(self.st.borrow().generation, path);
        }
    }

    /// Token chips from the selected row (or the first one).
    fn refresh_tokens(&self) {
        let Some(ui) = self.ui() else { return };
        let chips = self.focus_path().map(|p| token_chips(&p, &*self.worker.meta)).unwrap_or_default();
        ui.set_tokens(ModelRc::new(VecModel::from(chips)));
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
            st.source = Some(e.id.clone());
            st.original = Some(e.text.clone());
            st.dirty = false;
            st.selected_step = -1;
            st.params.clear();
        }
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
                ui.set_running(false);
                ui.set_failure(SharedString::new());
                ui.set_recovery(SharedString::new());
                let close = {
                    let mut st = self.st.borrow_mut();
                    st.run = None;
                    // Paths the app holds follow the renames.
                    st.inputs.paths = st.inputs.paths.iter().map(|p| follow(p, &o.moves)).collect();
                    st.excluded = st.excluded.iter().map(|p| follow(p, &o.moves)).collect();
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

fn to_field(f: FieldView) -> Field {
    Field {
        key: f.key.into(),
        kind: f.kind as i32,
        value: f.value.into(),
        checked: f.checked,
        choices: ModelRc::new(VecModel::from(f.choices.iter().map(|c| SharedString::from(*c)).collect::<Vec<_>>())),
        current: i32::try_from(f.current).unwrap_or(-1),
        spans: ModelRc::new(VecModel::from(
            f.spans.into_iter().map(|(text, kind)| Span { text: text.into(), kind }).collect::<Vec<_>>(),
        )),
        error: f.error.into(),
    }
}

/// State (see `RecipePanel.result-state`), the name before the step and
/// the name after it (or the problem) for the step at `selected`.
/// Names are file names only; the fourth value is the new folder when the
/// step changed it (trace names are "folders/file").
fn result_line(trace: Option<&edict_engine::pipeline::Trace>, selected: i32) -> (i32, String, String, String) {
    let (state, before, after) = result_line_full(trace, selected);
    let split = |s: &str| match s.rsplit_once('/') {
        Some((d, f)) => (d.to_owned(), f.to_owned()),
        None => (String::new(), s.to_owned()),
    };
    let (bd, bf) = split(&before);
    if state != 1 {
        return (state, bf, after, String::new());
    }
    let (ad, af) = split(&after);
    let folder = if ad != bd { ad } else { String::new() };
    (state, bf, af, folder)
}

fn result_line_full(trace: Option<&edict_engine::pipeline::Trace>, selected: i32) -> (i32, String, String) {
    use edict_engine::pipeline::TraceState;
    let none = (0, String::new(), String::new());
    let (Some(t), Ok(sel)) = (trace, usize::try_from(selected)) else { return none };
    if let Some(p) = &t.companion_of {
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        return (6, t.before.clone(), name);
    }
    let Some(s) = t.steps.get(sel) else { return none };
    let before = t.steps[..sel]
        .iter()
        .rev()
        .find_map(|s| if let TraceState::Done(n) = &s.state { Some(n.clone()) } else { None })
        .unwrap_or_else(|| t.before.clone());
    match &s.state {
        TraceState::Done(n) => (1, before, n.clone()),
        TraceState::Skipped => (2, before, String::new()),
        TraceState::Disabled => (3, before, String::new()),
        TraceState::Failed(m) => (4, before, m.clone()),
        TraceState::NotReached => (5, before, String::new()),
    }
}

/// The insert picker's groups, in order.
const TOKEN_GROUPS: &[&str] = &["file", "dates", "numbering", "music", "photo", "video", "checksum"];

fn token_group(t: &edict_engine::tokens::TokenInfo) -> &'static str {
    use edict_engine::metadata::Family;
    use edict_engine::value::ValueKind;
    if t.kind == ValueKind::DateTime {
        return "dates";
    }
    match t.family {
        Family::File => "file",
        Family::Audio => "music",
        Family::Image | Family::Media => "photo",
        Family::Video => "video",
        Family::Hash(_) => "checksum",
    }
}

/// Every token for the insert picker, grouped, with its value for one file.
/// Hash values stay empty (computing one reads the whole file).
fn token_chips(path: &Path, meta: &dyn edict_engine::metadata::MetaSource) -> Vec<TokenChip> {
    use edict_engine::metadata::Family;
    use edict_engine::tokens::{ItemTokens, TOKENS};
    use edict_engine::value::{Value, ValueKind};
    let kind = if path.is_dir() { edict_engine::ItemKind::Dir } else { edict_engine::ItemKind::File };
    let root = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let item = edict_engine::Item::new(path.to_path_buf(), root, kind);
    let fs = edict_engine::fs::RealFs;
    let tokens = ItemTokens::new(&item, &fs).with_meta(Some(meta));
    let tz = jiff::tz::TimeZone::system();
    let kind_name = |k: ValueKind| match k {
        ValueKind::DateTime => "date",
        ValueKind::Int | ValueKind::Float => "number",
        ValueKind::Str => "text",
    };
    let mut chips: Vec<TokenChip> = TOKENS
        .iter()
        .filter(|t| !matches!(t.name, "dir" | "path" | "depth" | "kind"))
        .map(|t| {
            let value = if matches!(t.family, Family::Hash(_)) {
                String::new()
            } else {
                match tokens.resolve(t.name, None, &tz) {
                    Value::Missing => String::new(),
                    Value::DateTime(z) => z.strftime("%Y-%m-%d %H:%M").to_string(),
                    v => v.to_string(),
                }
            };
            TokenChip {
                name: t.name.into(),
                value: value.into(),
                group: token_group(t).into(),
                kind: kind_name(t.kind).into(),
            }
        })
        .collect();
    chips.push(TokenChip { name: "n".into(), value: "1".into(), group: "numbering".into(), kind: "number".into() });
    chips.sort_by_key(|c| TOKEN_GROUPS.iter().position(|g| *g == c.group.as_str()).unwrap_or(usize::MAX));
    chips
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
    let (ws, missing) = dirs.as_ref().map(persist::load_workspace).unwrap_or_default();
    let untitled = ui.global::<Strings>().invoke_untitled().to_string();
    let (recipe, source, original, dirty) =
        match recipe::parse_with_base(&ws.recipe_text, recipe_base(ws.recipe_source.as_deref())) {
            Ok(l) if !ws.recipe_text.is_empty() => {
                (l.recipe, ws.recipe_source.clone(), ws.recipe_original.clone(), ws.dirty)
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
        removed: HashSet::new(),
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
    wire(ui, &ctx);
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
    macro_rules! on {
        ($name:ident, |$c:ident $(, $arg:ident)*| $body:block) => {{
            let $c = ctx.clone();
            ui.$name(move |$($arg),*| $body);
        }};
    }

    // Intake
    on!(on_add_files, |c| {
        c.add_paths(pick_files());
    });
    on!(on_add_folder, |c| {
        c.add_paths(pick_folders());
    });
    on!(on_paste_paths, |c| {
        let text = arboard::Clipboard::new().and_then(|mut cb| cb.get_text()).unwrap_or_default();
        let paths = text
            .lines()
            .map(|l| l.trim().trim_start_matches("file://"))
            .filter(|l| !l.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.exists())
            .collect();
        c.add_paths(paths);
    });
    on!(on_open_recent, |c, i| {
        let path = c.st.borrow().settings.recent.get(i as usize).cloned();
        if let Some(p) = path.filter(|p| p.exists()) {
            c.add_paths(vec![p]);
        }
    });
    on!(on_clear_items, |c| {
        {
            let mut st = c.st.borrow_mut();
            st.inputs.paths.clear();
            st.excluded.clear();
            st.removed.clear();
        }
        c.model.clear();
        c.changed(true);
        c.show_counts();
    });
    on!(on_recursive_changed, |c, v| {
        c.st.borrow_mut().inputs.recursive = v;
        if let Some(ui) = c.ui() {
            ui.set_recursive(v);
        }
        c.changed(true);
    });
    {
        use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
        let c = ctx.clone();
        ui.window().on_winit_window_event(move |_, event| {
            match event {
                winit::event::WindowEvent::DroppedFile(path) => {
                    c.add_paths(vec![path.clone()]);
                    EventResult::PreventDefault
                }
                // Files may have changed while the window was in the background.
                winit::event::WindowEvent::Focused(true) => {
                    c.worker.fs.invalidate_all();
                    c.changed(false);
                    EventResult::Propagate
                }
                _ => EventResult::Propagate,
            }
        });
    }

    // Preview table
    on!(on_filter_changed, |c, f| {
        c.model.set_filter(f);
        if let Some(ui) = c.ui() {
            ui.set_filter(f);
        }
    });
    on!(on_row_pressed, |c, i, shift, ctrl| {
        let anchor = c.st.borrow().anchor;
        c.model.press(i as usize, shift, ctrl, anchor);
        if !shift {
            c.st.borrow_mut().anchor = Some(i as usize);
        }
        c.refresh_tokens();
        c.request_trace();
    });
    on!(on_select_all, |c| {
        c.model.select_all();
    });
    on!(on_toggle_exclude, |c, i| {
        let Some(path) = c.model.source(i as usize) else { return };
        {
            let mut st = c.st.borrow_mut();
            if !st.excluded.remove(&path) {
                st.excluded.insert(path);
            }
        }
        c.changed(false);
    });
    on!(on_remove_selected, |c| {
        let sel = c.model.selection();
        if sel.is_empty() {
            return;
        }
        {
            let mut st = c.st.borrow_mut();
            for p in &sel {
                if let Some(pos) = st.inputs.paths.iter().position(|x| x == p) {
                    st.inputs.paths.remove(pos);
                } else {
                    st.removed.insert(p.clone());
                }
            }
        }
        c.model.deselect(&sel);
        c.changed(false);
    });

    // Recipe and library
    on!(on_library_selected, |c, i| {
        c.discard_guard(Pending::Load(i as usize));
    });
    on!(on_new_recipe, |c| {
        c.discard_guard(Pending::New);
    });
    on!(on_confirm_done, |c, ok| {
        if let Some(ui) = c.ui() {
            ui.set_confirm_text(SharedString::new());
        }
        let pending = c.st.borrow_mut().pending.take();
        match (ok, pending) {
            (true, Some(p)) => c.perform(p),
            _ => c.refresh_recipe(),
        }
    });
    on!(on_toggle_options, |c| {
        {
            let mut st = c.st.borrow_mut();
            st.options_open = !st.options_open;
        }
        c.refresh_recipe();
    });
    let option = |c: &Ctx, key: &str, e: Edit| {
        if recipe_edit::apply_option(&mut c.st.borrow_mut().recipe, key, e).is_ok() {
            c.recipe_changed();
            // The filter decides which items exist: scan again.
            if key.starts_with("filter.") {
                c.changed(true);
            }
        }
    };
    {
        let c = ctx.clone();
        ui.on_option_edited(move |k, v| option(&c, &k, Edit::Text(v.to_string())));
        let c = ctx.clone();
        ui.on_option_toggled(move |k, v| option(&c, &k, Edit::Switch(v)));
        let c = ctx.clone();
        ui.on_option_chosen(move |k, i| option(&c, &k, Edit::Choice(i.max(0) as usize)));
        let c = ctx.clone();
        ui.on_option_pick(move |k| {
            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                option(&c, &k, Edit::Text(dir.display().to_string()));
            }
        });
    }
    on!(on_cancel_preview, |c| {
        c.worker.cancel();
        if let Some(ui) = c.ui() {
            ui.set_progress_meta(SharedString::new());
            ui.set_busy(false);
        }
    });
    on!(on_insert_token, |c, key, token| {
        let i = c.st.borrow().selected_step;
        if i >= 0 && recipe_edit::insert_token(&mut c.st.borrow_mut().recipe, i as usize, &key, &token).is_ok() {
            c.recipe_changed();
        }
    });
    on!(on_duplicate_recipe, |c| {
        {
            let mut st = c.st.borrow_mut();
            st.recipe.name = format!("{} (2)", st.recipe.name);
            st.source = None;
            st.dirty = true;
        }
        c.refresh_recipe();
    });
    on!(on_save_recipe, |c| {
        let path = {
            let st = c.st.borrow();
            if st.readonly() { None } else { st.source.as_ref().map(PathBuf::from) }
        };
        match path {
            Some(p) => c.save(p),
            None => {
                c.st.borrow_mut().prompt = Some(Prompt::SaveAs);
                if let Some(ui) = c.ui() {
                    ui.set_prompt_value(c.st.borrow().recipe.name.clone().into());
                    ui.set_prompt_title(ui.global::<Strings>().invoke_save_as_title());
                }
            }
        }
    });
    on!(on_save_recipe_as, |c| {
        c.st.borrow_mut().prompt = Some(Prompt::SaveAs);
        if let Some(ui) = c.ui() {
            ui.set_prompt_value(c.st.borrow().recipe.name.clone().into());
            ui.set_prompt_title(ui.global::<Strings>().invoke_save_as_title());
        }
    });
    on!(on_save_preset, |c, i| {
        c.st.borrow_mut().prompt = Some(Prompt::Preset(i as usize));
        if let Some(ui) = c.ui() {
            let kind = c.st.borrow().recipe.steps.get(i as usize).map(recipe_edit::kind_of).unwrap_or("");
            let title = ui.global::<Strings>().invoke_step_title(kind.into());
            ui.set_prompt_value(title);
            ui.set_prompt_title(ui.global::<Strings>().invoke_preset_title());
        }
    });
    on!(on_prompt_done, |c, ok| {
        let prompt = c.st.borrow_mut().prompt.take();
        let Some(ui) = c.ui() else { return };
        let value = ui.get_prompt_value().to_string();
        ui.set_prompt_title(SharedString::new());
        if !ok || value.trim().is_empty() {
            return;
        }
        let Some(dirs) = c.st.borrow().dirs.as_ref().map(|d| (d.recipes(), d.presets())) else { return };
        match prompt {
            Some(Prompt::SaveAs) => {
                c.st.borrow_mut().recipe.name = value.trim().to_owned();
                let path = library::new_path(&dirs.0, value.trim());
                c.save(path);
            }
            Some(Prompt::Preset(i)) => {
                let step = c.st.borrow().recipe.steps.get(i).cloned();
                if let Some(step) = step {
                    if let Err(e) = library::save_preset(&dirs.1, value.trim(), &step) {
                        c.toast(e.into(), false);
                    }
                    c.reload_library();
                    c.refresh_recipe();
                }
            }
            None => {}
        }
    });
    on!(on_library_search, |c, query| {
        let Some(ui) = c.ui() else { return };
        let s = ui.global::<Strings>();
        // Group titles are left out: "Numbers & dates" would make every
        // step of that group match "date".
        let text = |_group: &str, kind: &str| {
            format!(
                "{} {} {}",
                s.invoke_step_title(kind.into()),
                s.invoke_step_hint(kind.into()),
                s.invoke_step_example(kind.into())
            )
        };
        let items: Vec<LibraryItem> = recipe_edit::search_library(&query, &text)
            .into_iter()
            .map(|(group, kind)| LibraryItem { group: group.into(), kind: kind.into() })
            .collect();
        ui.set_library(ModelRc::new(VecModel::from(items)));
        ui.set_library_filtered(!query.trim().is_empty());
    });
    on!(on_mode_changed, |c, mode| {
        c.set_mode(mode);
    });
    on!(on_open_workbench, |c, i| {
        c.st.borrow_mut().selected_step = i;
        c.set_mode(1);
    });
    on!(on_wb_ratio_committed, |c, ratio| {
        c.st.borrow_mut().settings.layout.workbench_ratio = ratio;
        c.save_settings();
    });
    on!(on_wb_random, |c| {
        let rows = c.wb_rows();
        let pick = c.st.borrow_mut().wb.pick_random(&rows);
        if let Some(p) = pick {
            c.wb_show(p);
        }
    });
    on!(on_wb_pool_changed, |c, i| {
        c.st.borrow_mut().wb.pool = crate::workbench::Pool::from_index(i);
        let rows = c.wb_rows();
        let pick = c.st.borrow_mut().wb.pick_random(&rows);
        match pick {
            Some(p) => c.wb_show(p),
            None => c.refresh_workbench(),
        }
    });
    on!(on_wb_back, |c| {
        if c.st.borrow_mut().wb.back() {
            c.wb_focus_changed();
        }
    });
    on!(on_wb_forward, |c| {
        if c.st.borrow_mut().wb.forward() {
            c.wb_focus_changed();
        }
    });
    on!(on_wb_pin, |c| {
        {
            let mut st = c.st.borrow_mut();
            if let Some(f) = st.wb.focus.clone() {
                st.wb.toggle_pin(&f);
            }
        }
        c.refresh_workbench();
    });
    on!(on_wb_unpin, |c, i| {
        {
            let mut st = c.st.borrow_mut();
            if (i as usize) < st.wb.pins.len() {
                st.wb.pins.remove(i as usize);
            }
        }
        c.refresh_workbench();
    });
    on!(on_wb_show_pin, |c, i| {
        let p = c.st.borrow().wb.pins.get(i as usize).cloned();
        if let Some(p) = p {
            c.wb_show(p);
        }
    });
    on!(on_wb_search, |c, query| {
        let q = query.to_lowercase();
        let hits: Vec<PathBuf> = c
            .model
            .latest()
            .map(|p| {
                p.plan
                    .rows
                    .iter()
                    .map(|r| r.source.clone())
                    .filter(|s| s.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().contains(&q)))
                    .take(8)
                    .collect()
            })
            .unwrap_or_default();
        if let Some(ui) = c.ui() {
            let names: Vec<SharedString> = hits
                .iter()
                .map(|h| {
                    let n = h.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let d = h
                        .parent()
                        .and_then(|p| p.file_name())
                        .map(|d| d.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    SharedString::from(if d.is_empty() { n } else { format!("{n}  ·  {d}") })
                })
                .collect();
            ui.set_wb_search_results(ModelRc::new(VecModel::from(names)));
        }
        c.st.borrow_mut().wb.hits = hits;
    });
    on!(on_wb_pick, |c, i| {
        let p = c.st.borrow().wb.hits.get(i as usize).cloned();
        if let Some(p) = p {
            c.wb_show(p);
        }
    });
    on!(on_wb_stop, |c, i| {
        {
            let mut st = c.st.borrow_mut();
            let i = i as usize;
            st.wb.stop_at = if st.wb.stop_at == Some(i) { None } else { Some(i) };
            let n = st.recipe.steps.len();
            st.wb.clamp_stop(n);
        }
        c.changed(false);
        c.refresh_workbench();
        c.show_counts();
    });
    on!(on_wb_clear_stop, |c| {
        c.st.borrow_mut().wb.stop_at = None;
        c.changed(false);
        c.refresh_workbench();
        c.show_counts();
    });
    on!(on_wb_text_edited, |c, text| {
        c.st.borrow_mut().pending_text = Some(text.to_string());
        let c2 = c.clone();
        c.text_timer.start(TimerMode::SingleShot, Duration::from_millis(300), move || c2.apply_text());
    });
    on!(on_wb_next_problem, |c| {
        use edict_engine::plan::RowStatus;
        let Some(p) = c.model.latest() else { return };
        let rows = &p.plan.rows;
        let cur = c.st.borrow().wb.focus.clone();
        let start = cur.and_then(|f| rows.iter().position(|r| r.source == f)).map_or(0, |i| i + 1);
        let next = (0..rows.len())
            .map(|k| (start + k) % rows.len())
            .find(|&k| matches!(rows[k].status, RowStatus::Problems { .. }))
            .map(|k| rows[k].source.clone());
        if let Some(n) = next {
            c.wb_show(n);
        }
    });
    on!(on_layout_changed, |c, ratio| {
        c.st.borrow_mut().settings.layout.recipe_ratio = ratio;
        c.save_settings();
    });
    on!(on_recipe_open_changed, |c, open| {
        c.st.borrow_mut().settings.layout.recipe_open_narrow = open;
        c.save_settings();
    });
    on!(on_select_step, |c, i| {
        c.st.borrow_mut().selected_step = i;
        c.refresh_recipe();
    });
    on!(on_toggle_step, |c, i, v| {
        recipe_edit::set_enabled(&mut c.st.borrow_mut().recipe, i as usize, v);
        c.recipe_changed();
    });
    on!(on_move_step_to, |c, from, slot| {
        let moved = {
            let mut st = c.st.borrow_mut();
            let (Ok(from), Ok(slot)) = (usize::try_from(from), usize::try_from(slot)) else { return };
            let to = recipe_edit::move_to(&mut st.recipe.steps, from, slot);
            if let Some(to) = to {
                st.selected_step = recipe_edit::follow_move(st.selected_step, from, to);
                st.wb.step_moved(from, to);
            }
            to.is_some()
        };
        if moved {
            c.recipe_changed();
        }
    });
    on!(on_move_step, |c, i, d| {
        {
            let mut st = c.st.borrow_mut();
            let (i, j) = (i as usize, (i + d) as usize);
            if j < st.recipe.steps.len() && i < st.recipe.steps.len() {
                st.recipe.steps.swap(i, j);
                st.wb.step_moved(i, j);
                if st.selected_step == i as i32 {
                    st.selected_step = j as i32;
                }
            }
        }
        c.recipe_changed();
    });
    on!(on_delete_step, |c, i| {
        {
            let mut st = c.st.borrow_mut();
            if (i as usize) < st.recipe.steps.len() {
                st.recipe.steps.remove(i as usize);
                st.wb.step_removed(i as usize);
            }
            st.selected_step = -1;
        }
        c.recipe_changed();
    });
    on!(on_duplicate_step, |c, i| {
        {
            let mut st = c.st.borrow_mut();
            if let Some(s) = st.recipe.steps.get(i as usize).cloned() {
                st.recipe.steps.insert(i as usize + 1, s);
                st.wb.step_inserted(i as usize + 1);
                st.selected_step = i + 1;
            }
        }
        c.recipe_changed();
    });
    on!(on_add_step, |c, kind| {
        if let Some(step) = recipe_edit::new_step(&kind) {
            let mut st = c.st.borrow_mut();
            st.recipe.steps.push(step);
            st.selected_step = st.recipe.steps.len() as i32 - 1;
        }
        c.recipe_changed();
    });
    on!(on_add_preset, |c, i| {
        {
            let mut st = c.st.borrow_mut();
            if let Some(p) = st.presets.get(i as usize).cloned() {
                st.recipe.steps.push(p.step);
                st.selected_step = st.recipe.steps.len() as i32 - 1;
            }
        }
        c.recipe_changed();
    });
    on!(on_quick_action, |c, id| {
        {
            let mut st = c.st.borrow_mut();
            let steps = recipe_edit::quick_action(&id);
            let first = st.recipe.steps.len() as i32;
            st.recipe.steps.extend(steps);
            if recipe_edit::quick_action_companions(&id) && st.recipe.companions.is_none() {
                st.recipe.companions = Some(Default::default());
            }
            st.selected_step = first;
        }
        c.recipe_changed();
    });
    let edit = |c: &Ctx, key: &str, e: Edit| {
        let i = c.st.borrow().selected_step;
        if i < 0 {
            return;
        }
        let r = recipe_edit::apply(&mut c.st.borrow_mut().recipe, i as usize, key, e);
        if r.is_ok() {
            c.recipe_changed();
        }
    };
    {
        let c = ctx.clone();
        ui.on_field_edited(move |k, v| edit(&c, &k, Edit::Text(v.to_string())));
        let c = ctx.clone();
        ui.on_field_toggled(move |k, v| edit(&c, &k, Edit::Switch(v)));
        let c = ctx.clone();
        ui.on_field_chosen(move |k, i| edit(&c, &k, Edit::Choice(i.max(0) as usize)));
    }
    on!(on_param_edited, |c, id, v| {
        c.st.borrow_mut().params.insert(id.to_string(), v.to_string());
        c.changed(false);
    });

    // Run settings
    on!(on_policy_changed, |c, i| {
        c.st.borrow_mut().settings.policy = i;
        if let Some(ui) = c.ui() {
            ui.set_policy(i);
        }
        c.save_settings();
        c.changed(false);
    });
    on!(on_portable_changed, |c, v| {
        c.st.borrow_mut().settings.portable = v;
        if let Some(ui) = c.ui() {
            ui.set_portable(v);
        }
        c.save_settings();
        c.changed(false);
    });

    // Running
    on!(on_rename, |c| {
        let Some(p) = c.model.latest() else { return };
        if !p.plan.is_clean() || p.plan.ops.is_empty() || p.stop_after.is_some() {
            return;
        }
        let recipe = serde_json::to_value(&c.st.borrow().recipe).ok();
        c.start_work(Work::Run { ops: p.plan.ops.clone(), recipe });
    });
    on!(on_cancel_run, |c| {
        if let Some(h) = &c.st.borrow().run {
            h.cancel.store(true, Ordering::SeqCst);
        }
    });
    on!(on_failure_choice, |c, i| {
        let choice = match i {
            0 => Choice::Retry,
            1 => Choice::Skip,
            _ => Choice::Rollback,
        };
        if let Some(h) = &c.st.borrow().run {
            let _ = h.choices.send(choice);
        }
        if let Some(ui) = c.ui() {
            ui.set_failure(SharedString::new());
        }
    });
    on!(on_recovery_choice, |c, i| {
        if let Some(ui) = c.ui() {
            ui.set_recovery(SharedString::new());
        }
        c.start_work(Work::Recover { resume: i == 0 });
    });
    let undo_last = |c: &Ctx| {
        let id = c.st.borrow().last_run.clone().or_else(|| {
            let st = c.st.borrow();
            let store = Store::open(&st.dirs.as_ref()?.data).ok()?;
            let undone = store.undone().ok()?;
            store
                .journals()
                .ok()?
                .into_iter()
                .filter_map(Result::ok)
                .rev()
                .find(|j| {
                    j.header.kind == RunKind::Run
                        && j.end.is_some()
                        && !j.applied().is_empty()
                        && !undone.contains(&j.header.run_id)
                })
                .map(|j| j.header.run_id)
        });
        if let Some(id) = id {
            if let Some(ui) = c.ui() {
                ui.set_toast(SharedString::new());
            }
            c.start_work(Work::Undo { run_id: id });
        }
    };
    {
        let c = ctx.clone();
        ui.on_toast_action(move || undo_last(&c));
        let c = ctx.clone();
        ui.on_undo_last(move || undo_last(&c));
    }
    on!(on_toast_dismiss, |c| {
        if let Some(ui) = c.ui() {
            ui.set_toast(SharedString::new());
        }
    });
    on!(on_open_history, |c| {
        c.load_history();
        if let Some(ui) = c.ui() {
            ui.set_history_open(true);
        }
    });
    on!(on_close_history, |c| {
        if let Some(ui) = c.ui() {
            ui.set_history_open(false);
        }
    });
    on!(on_undo_run, |c, id| {
        c.start_work(Work::Undo { run_id: id.to_string() });
    });

    // Settings
    on!(on_open_settings, |c| {
        if let Some(ui) = c.ui() {
            ui.set_settings_open(true);
        }
    });
    on!(on_close_settings, |c| {
        if let Some(ui) = c.ui() {
            ui.set_settings_open(false);
        }
    });
    on!(on_density_changed, |c, i| {
        let d = i.clamp(0, 2);
        if let Some(ui) = c.ui() {
            ui.global::<Theme>().set_density(d);
        }
        c.st.borrow_mut().settings.density = d;
        c.save_settings();
    });
    on!(on_theme_changed, |c, i| {
        c.st.borrow_mut().settings.theme = i;
        if let Some(ui) = c.ui() {
            ui.global::<Theme>().set_mode(i);
            ui.set_theme_mode(i);
        }
        c.save_settings();
    });
    on!(on_keep_runs_changed, |c, t| {
        if let Ok(n) = t.trim().parse::<usize>() {
            c.st.borrow_mut().settings.keep_runs = n.max(1);
            c.save_settings();
        }
    });

    // Closing during a run stops it and rolls back; the app quits afterwards.
    {
        let c = ctx.clone();
        ui.window().on_close_requested(move || {
            c.save_workspace();
            c.remember_window();
            let running = c.st.borrow().run.is_some();
            if running {
                c.st.borrow_mut().close_after_run = true;
                if let Some(h) = &c.st.borrow().run {
                    h.cancel.store(true, Ordering::SeqCst);
                    let _ = h.choices.send(Choice::Rollback);
                }
                return slint::CloseRequestResponse::KeepWindowShown;
            }
            slint::CloseRequestResponse::HideWindow
        });
    }
    let _ = ui.get_rows().row_count();
}

#[cfg(test)]
mod tests {
    use slint::Model;

    use super::*;

    fn setup() -> (tempfile::TempDir, AppWindow, App) {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().unwrap();
        let dirs = Dirs { config: dir.path().join("config"), data: dir.path().join("data") };
        let ui = AppWindow::new().unwrap();
        let app = install(&ui, Vec::new(), Some(dirs)).unwrap();
        (dir, ui, app)
    }

    #[test]
    fn one_click_is_enough() {
        // A FocusScope above a TouchArea used to swallow the first press
        // (it takes focus instead), so buttons needed two clicks.
        use i_slint_backend_testing::ElementHandle;
        use slint::platform::PointerEventButton;
        let (_dir, ui, _app) = setup();
        ui.window().set_size(slint::LogicalSize::new(1200.0, 800.0));
        ui.show().unwrap();
        let find = |label: &str| {
            ElementHandle::find_by_accessible_label(&ui, label)
                .find(|e| {
                    matches!(
                        e.accessible_role(),
                        Some(
                            i_slint_backend_testing::AccessibleRole::Button
                                | i_slint_backend_testing::AccessibleRole::Switch
                        )
                    )
                })
                .unwrap_or_else(|| panic!("no button {label}"))
        };
        assert!(!ui.get_settings_open());
        find("Settings").mock_single_click(PointerEventButton::Left);
        assert!(ui.get_settings_open(), "one click on a Button");
        find("Done").mock_single_click(PointerEventButton::Left);
        assert!(!ui.get_settings_open());

        let toggle = find("Include subfolders");
        assert_eq!(toggle.accessible_checked(), Some(false));
        toggle.mock_single_click(PointerEventButton::Left);
        assert_eq!(toggle.accessible_checked(), Some(true), "one click on a Toggle");
    }

    /// Renders the app with the software renderer and writes PPM screenshots
    /// to `EDICT_SHOTS` (a folder): the Number step with its result
    /// line, the steps library and the insert picker. Run alone:
    /// `cargo test -p edict-app screenshots -- --ignored`.
    #[test]
    #[ignore = "writes screenshots for a visual check"]
    fn screenshots() {
        use std::rc::Rc;

        use i_slint_backend_testing::ElementHandle;
        use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType, Rgb565Pixel};
        use slint::platform::{Platform, PointerEventButton, WindowAdapter, WindowEvent};

        struct P(Rc<MinimalSoftwareWindow>);
        impl Platform for P {
            fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
                Ok(self.0.clone())
            }
        }
        let Some(out) = std::env::var_os("EDICT_SHOTS").map(PathBuf::from) else { return };
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(P(window.clone()))).unwrap();
        let (w, h) = (1280u32, 860u32);
        window.set_size(slint::PhysicalSize::new(w, h));
        let dir = tempfile::tempdir().unwrap();
        let dirs = Dirs { config: dir.path().join("config"), data: dir.path().join("data") };
        let ui = AppWindow::new().unwrap();
        let _app = install(&ui, Vec::new(), Some(dirs)).unwrap();
        ui.show().unwrap();
        let shot = |name: &str| {
            // Let animations (button colours, slides) finish first.
            std::thread::sleep(Duration::from_millis(250));
            slint::platform::update_timers_and_animations();
            let mut buf = vec![Rgb565Pixel(0); (w * h) as usize];
            window.request_redraw();
            window.draw_if_needed(|r| {
                r.render(&mut buf, w as usize);
            });
            let mut ppm = format!("P6 {w} {h} 255\n").into_bytes();
            for p in &buf {
                let v = p.0;
                ppm.extend([((v >> 11) << 3) as u8, (((v >> 5) & 0x3f) << 2) as u8, ((v & 0x1f) << 3) as u8]);
            }
            std::fs::write(out.join(format!("{name}.ppm")), ppm).unwrap();
        };
        let click = |label: &str| {
            let e = ElementHandle::find_by_accessible_label(&ui, label)
                .find(|e| e.type_name().is_some_and(|t| t == "Button"))
                .unwrap_or_else(|| panic!("no button {label}"));
            let (p, s) = (e.absolute_position(), e.size());
            let position = slint::LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0);
            ui.window().dispatch_event(WindowEvent::PointerMoved { position });
            ui.window().dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
            ui.window().dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
        };
        ui.invoke_add_step("date".into());
        ui.invoke_add_step("number".into());
        for (sw, sh) in [(1600u32, 1000u32), (1024, 700), (700, 520)] {
            window.set_size(slint::PhysicalSize::new(sw, sh));
            let mut buf = vec![Rgb565Pixel(0); (sw * sh) as usize];
            window.request_redraw();
            window.draw_if_needed(|r| {
                r.render(&mut buf, sw as usize);
            });
            let mut ppm = format!("P6 {sw} {sh} 255\n").into_bytes();
            for p in &buf {
                let v = p.0;
                ppm.extend([((v >> 11) << 3) as u8, (((v >> 5) & 0x3f) << 2) as u8, ((v & 0x1f) << 3) as u8]);
            }
            std::fs::write(out.join(format!("0-size-{sw}x{sh}.ppm")), ppm).unwrap();
        }
        window.set_size(slint::PhysicalSize::new(w, h));
        ui.set_result_state(1);
        ui.set_result_before("2024-07-15 IMG_0042.jpg".into());
        ui.set_result_after("001 2024-07-15 IMG_0042.jpg".into());
        shot("1-number-step");
        // Off-screen elements aren't found: close the editor so the button shows.
        ui.invoke_select_step(-1);
        click("Add step");
        shot("2-library");
        ui.invoke_library_search("date".into());
        shot("2b-library-search");
        ui.window().dispatch_event(WindowEvent::KeyPressed { text: slint::platform::Key::Escape.into() });
        // A long dropdown with its search box, filtered.
        ui.invoke_add_step("info".into());
        // The "Value" dropdown of the info step (the one below the step cards).
        let value_select = ElementHandle::find_by_element_type_name(&ui, "Select")
            .filter(|s| s.absolute_position().y > 400.0 && s.absolute_position().x > 800.0)
            .min_by(|a, b| a.absolute_position().y.total_cmp(&b.absolute_position().y));
        if let Some(sel) = value_select {
            let (p, s) = (sel.absolute_position(), sel.size());
            let c = slint::LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0);
            ui.window().dispatch_event(WindowEvent::PointerPressed { position: c, button: PointerEventButton::Left });
            ui.window().dispatch_event(WindowEvent::PointerReleased { position: c, button: PointerEventButton::Left });
            shot("2c-select-open");
            for ch in "cam".chars() {
                ui.window().dispatch_event(WindowEvent::KeyPressed { text: ch.to_string().into() });
                ui.window().dispatch_event(WindowEvent::KeyReleased { text: ch.to_string().into() });
            }
            shot("2d-select-search");
            ui.window().dispatch_event(WindowEvent::KeyPressed { text: slint::platform::Key::Escape.into() });
        }
        ui.window().dispatch_event(WindowEvent::KeyPressed { text: slint::platform::Key::Escape.into() });
        ui.window().dispatch_event(WindowEvent::KeyReleased { text: slint::platform::Key::Escape.into() });
        ui.invoke_add_step("template".into());
        let sample = dir.path().join("IMG_0042.jpg");
        std::fs::write(&sample, "x").unwrap();
        let meta = edict_meta::MetaCache::new(Arc::new(edict_engine::fs::RealFs));
        ui.set_tokens(ModelRc::new(VecModel::from(token_chips(&sample, &meta))));
        ui.set_result_state(1);
        ui.set_result_before("IMG_0042.jpg".into());
        ui.set_result_after("IMG_0042 2024-07-15.jpg".into());
        shot("3-custom-name");
        click("Insert value…");
        shot("4-insert-picker");

        // Workbench with real files, a pin and a stop.
        ui.window().dispatch_event(WindowEvent::KeyPressed { text: slint::platform::Key::Escape.into() });
        let files = dir.path().join("Holiday 2024");
        std::fs::create_dir_all(&files).unwrap();
        for n in ["IMG_0042.jpg", "IMG_0043.jpg", "beach_party [HD].jpg", "notes.txt"] {
            std::fs::write(files.join(n), "x").unwrap();
        }
        _app.ctx.add_paths(vec![files.clone()]);
        {
            let mut st = _app.ctx.st.borrow_mut();
            st.recipe.steps.clear();
            for s in [
                "type = \"clean\"",
                "type = \"case\"\nmode = \"title\"",
                "type = \"date\"\nsource = \"modified\"",
                "type = \"number\"\ndigits = 3\nposition = \"end\"",
            ] {
                st.recipe.steps.push(toml::from_str(s).unwrap());
            }
            st.selected_step = 1;
        }
        _app.ctx.refresh_recipe();
        ui.invoke_mode_changed(1);
        preview_now(&_app);
        ui.invoke_wb_search("beach".into());
        ui.invoke_wb_pick(0);
        ui.invoke_wb_pin();
        ui.invoke_wb_search("0043".into());
        ui.invoke_wb_pick(0);
        ui.invoke_wb_pin();
        ui.invoke_wb_search("0042".into());
        ui.invoke_wb_pick(0);
        preview_now(&_app);
        shot("5-workbench");
        // Mid-drag: the floating card keeps its own height.
        {
            let cards: Vec<_> = ElementHandle::find_by_element_type_name(&ui, "FlowItem").collect();
            if let Some(c) = cards.get(1) {
                let (p, s) = (c.absolute_position(), c.size());
                let start = slint::LogicalPosition::new(p.x + 200.0, p.y + s.height / 2.0);
                ui.window().dispatch_event(WindowEvent::PointerMoved { position: start });
                ui.window()
                    .dispatch_event(WindowEvent::PointerPressed { position: start, button: PointerEventButton::Left });
                for dy in [10.0, 40.0, 90.0] {
                    let to = slint::LogicalPosition::new(start.x, start.y + dy);
                    ui.window().dispatch_event(WindowEvent::PointerMoved { position: to });
                }
                shot("5b-workbench-drag");
                ui.window().dispatch_event(WindowEvent::KeyPressed { text: slint::platform::Key::Escape.into() });
                let to = slint::LogicalPosition::new(start.x, start.y + 90.0);
                ui.window()
                    .dispatch_event(WindowEvent::PointerReleased { position: to, button: PointerEventButton::Left });
            }
        }
        ui.invoke_wb_stop(2);
        preview_now(&_app);
        shot("6-workbench-stop");
        window.set_size(slint::PhysicalSize::new(760, 560));
        let mut buf = vec![Rgb565Pixel(0); 760 * 560];
        window.request_redraw();
        window.draw_if_needed(|r| {
            r.render(&mut buf, 760);
        });
        let mut ppm = b"P6 760 560 255\n".to_vec();
        for p in &buf {
            let v = p.0;
            ppm.extend([((v >> 11) << 3) as u8, (((v >> 5) & 0x3f) << 2) as u8, ((v & 0x1f) << 3) as u8]);
        }
        std::fs::write(out.join("7-workbench-narrow.ppm"), ppm).unwrap();

        // Long names and a step that creates folders.
        window.set_size(slint::PhysicalSize::new(w, h));
        ui.invoke_wb_clear_stop();
        let long = "Summer holiday in Portugal with the whole family - beach day at Praia da Marinha (original export, full resolution).jpg";
        std::fs::write(files.join(long), "x").unwrap();
        {
            let mut st = _app.ctx.st.borrow_mut();
            st.rescan = true;
            st.recipe.steps.clear();
            for s in [
                "type = \"folders\"\nby = \"year_slash_day\"\nsource = \"modified\"",
                "type = \"template\"\npattern = \"{modified:%Y-%m-%d %H.%M.%S} {stem} - {parent} - copy of the original\"",
                "type = \"number\"\ndigits = 4\nposition = \"end\"",
            ] {
                st.recipe.steps.push(toml::from_str(s).unwrap());
            }
            st.selected_step = 0;
        }
        _app.ctx.refresh_recipe();
        preview_now(&_app);
        ui.invoke_wb_search("Portugal".into());
        ui.invoke_wb_pick(0);
        ui.invoke_wb_pin();
        preview_now(&_app);
        shot("8-workbench-long");
        ui.invoke_mode_changed(0);
        ui.invoke_select_step(1);
        shot("9-simple-long");
        for d in 0..3 {
            ui.invoke_density_changed(d);
            shot(&format!("10-density-{d}"));
        }
        // The portable-names hint on hover.
        ui.invoke_density_changed(1);
        let info = i_slint_backend_testing::ElementQuery::from_root(&ui)
            .match_descendants()
            .match_predicate(|e| {
                e.accessible_label().is_some_and(|l| l.starts_with("Also checks")) && e.size().width < 30.0
            })
            .find_first();
        if let Some(i) = info {
            let (p, s) = (i.absolute_position(), i.size());
            let pos = slint::LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0);
            ui.window().dispatch_event(WindowEvent::PointerMoved { position: pos });
        }
        shot("11-portable-hint");
    }

    fn element(ui: &AppWindow, type_name: &str) -> i_slint_backend_testing::ElementHandle {
        i_slint_backend_testing::ElementHandle::find_by_element_type_name(ui, type_name)
            .next()
            .unwrap_or_else(|| panic!("no {type_name}"))
    }

    fn press_release(ui: &AppWindow, position: slint::LogicalPosition) {
        use slint::platform::{PointerEventButton, WindowEvent};
        ui.window().dispatch_event(WindowEvent::PointerMoved { position });
        ui.window().dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
        ui.window().dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
    }

    fn center(e: &i_slint_backend_testing::ElementHandle) -> slint::LogicalPosition {
        let (p, s) = (e.absolute_position(), e.size());
        slint::LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0)
    }

    #[test]
    fn panes_resize_with_a_divider_and_remember_it() {
        use slint::platform::PointerEventButton;
        let (dir, ui, _app) = setup();
        ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
        ui.show().unwrap();
        assert!(!ui.get_narrow());
        let width = |name: &str| element(&ui, name).size().width;
        let before = width("RecipePanel");
        assert!((before - 1280.0 * 0.34).abs() < 2.0, "{before}");

        // Drag the divider 200 px to the left: the recipe panel grows.
        let c = center(&element(&ui, "Splitter"));
        element(&ui, "Splitter").mock_drag(slint::LogicalPosition::new(c.x - 200.0, c.y), PointerEventButton::Left);
        let after = width("RecipePanel");
        assert!((after - (before + 200.0)).abs() < 3.0, "{before} -> {after}");
        let saved =
            || persist::load_settings(&Dirs { config: dir.path().join("config"), data: dir.path().join("data") });
        assert!((saved().layout.recipe_ratio - after / 1280.0).abs() < 0.01, "saved after the drag");

        // Far right: the panel keeps its minimum; far left: the preview keeps its own.
        let c = center(&element(&ui, "Splitter"));
        element(&ui, "Splitter").mock_drag(slint::LogicalPosition::new(1279.0, c.y), PointerEventButton::Left);
        assert!(width("RecipePanel") >= 319.0, "{}", width("RecipePanel"));
        let c = center(&element(&ui, "Splitter"));
        element(&ui, "Splitter").mock_drag(slint::LogicalPosition::new(1.0, c.y), PointerEventButton::Left);
        assert!(width("PreviewPane") >= 419.0, "{}", width("PreviewPane"));

        // Double-click resets the default and saves it.
        let c = center(&element(&ui, "Splitter"));
        press_release(&ui, c);
        press_release(&ui, c);
        assert!((ui.get_recipe_ratio() - 0.34).abs() < 0.001, "{}", ui.get_recipe_ratio());
        assert!((saved().layout.recipe_ratio - 0.34).abs() < 0.001);
    }

    #[test]
    fn narrow_windows_slide_the_recipe_in() {
        let (_dir, ui, _app) = setup();
        ui.window().set_size(slint::LogicalSize::new(700.0, 520.0));
        ui.show().unwrap();
        assert!(ui.get_narrow());
        assert!(i_slint_backend_testing::ElementHandle::find_by_element_type_name(&ui, "Splitter").next().is_none());
        // Open by default (remembered), toggled by the Recipe button.
        assert!(ui.get_recipe_open());
        let toggle = i_slint_backend_testing::ElementHandle::find_by_accessible_label(&ui, "Recipe (0)")
            .find(|e| e.type_name().is_some_and(|t| t == "Button"))
            .expect("recipe toggle in narrow windows");
        press_release(&ui, center(&toggle));
        assert!(!ui.get_recipe_open());
        press_release(&ui, center(&toggle));
        assert!(ui.get_recipe_open());
        let panel = element(&ui, "RecipePanel");
        assert!(panel.size().width <= 700.0 * 0.92 + 1.0);
        assert!(panel.absolute_position().x + panel.size().width <= 701.0, "inside the window");
        // Wide again: docked, the divider is back.
        ui.window().set_size(slint::LogicalSize::new(1100.0, 700.0));
        assert!(!ui.get_narrow());
        assert!(i_slint_backend_testing::ElementHandle::find_by_element_type_name(&ui, "Splitter").next().is_some());
    }

    #[test]
    fn dialogs_and_history_fit_small_windows() {
        let (_dir, ui, _app) = setup();
        ui.window().set_size(slint::LogicalSize::new(640.0, 480.0));
        ui.show().unwrap();
        assert_eq!(ui.window().size().to_logical(ui.window().scale_factor()).width as u32, 640);
        ui.invoke_open_settings();
        assert!(ui.get_settings_open());
        let modals: Vec<_> = i_slint_backend_testing::ElementHandle::find_by_element_type_name(&ui, "Modal").collect();
        assert!(!modals.is_empty(), "the settings dialog is shown");
        for e in modals {
            let (p, s) = (e.absolute_position(), e.size());
            assert!(p.x >= 0.0 && p.y >= 0.0 && p.x + s.width <= 640.5 && p.y + s.height <= 480.5, "{p:?} {s:?}");
        }
        let done = i_slint_backend_testing::ElementHandle::find_by_accessible_label(&ui, "Done")
            .find(|e| e.type_name().is_some_and(|t| t == "Button"));
        if let Some(d) = done {
            let (p, s) = (d.absolute_position(), d.size());
            assert!(p.y + s.height <= 480.5 && p.x + s.width <= 640.5, "{p:?} {s:?}");
        }
        ui.invoke_close_settings();
        ui.invoke_open_history();
        // Long wrapped text in a dialog wraps inside the card instead of widening it.
        ui.set_failure("x ".repeat(400).into());
        for e in i_slint_backend_testing::ElementHandle::find_by_element_type_name(&ui, "Modal") {
            assert!(e.size().width <= 640.5);
        }
    }

    /// Runs the preview the app would request and delivers it like the
    /// event loop would (headless tests have none).
    fn preview_now(app: &App) {
        let job = app.ctx.job();
        let (tx, rx) = std::sync::mpsc::channel();
        let w = Worker::spawn(move |p| {
            let _ = tx.send(p);
        });
        w.submit(job);
        let p = rx.recv_timeout(Duration::from_secs(10)).expect("preview");
        PREVIEW_SINK.with(|s| (s.borrow().as_ref().expect("sink"))(p));
    }

    fn key(ui: &AppWindow, text: &str) {
        use slint::platform::WindowEvent;
        ui.window().dispatch_event(WindowEvent::KeyPressed { text: text.into() });
        ui.window().dispatch_event(WindowEvent::KeyReleased { text: text.into() });
    }

    #[test]
    fn workbench_end_to_end() {
        let (dir, ui, app) = setup();
        ui.window().set_size(slint::LogicalSize::new(1400.0, 900.0));
        ui.show().unwrap();
        let files = dir.path().join("files");
        std::fs::create_dir_all(&files).unwrap();
        for n in ["a_1.txt", "b_2.txt", "c_3.txt"] {
            std::fs::write(files.join(n), "x").unwrap();
        }
        app.ctx.add_paths(vec![files.clone()]);
        ui.invoke_add_step("case".into());
        ui.invoke_field_chosen("mode".into(), 3); // UPPER
        ui.invoke_add_step("number".into());
        app.ctx.st.borrow_mut().wb = crate::workbench::Workbench::with_seed(7);

        ui.invoke_mode_changed(1);
        assert_eq!(ui.get_mode(), 1);
        let saved = persist::load_settings(&Dirs { config: dir.path().join("config"), data: dir.path().join("data") });
        assert_eq!(saved.layout.mode, 1, "the mode is remembered");
        preview_now(&app);
        assert!(ui.get_wb_has_example());
        assert_eq!(ui.get_wb_original(), "a_1.txt");
        let flow = ui.get_wb_flow();
        assert_eq!(flow.row_count(), 2);
        let row1 = flow.row_data(1).unwrap();
        assert_eq!(row1.state, 1, "applied");
        let name: String = row1.name.iter().map(|p| p.text.to_string()).collect();
        assert_eq!(name, "+ 1␣", "only what the step changed");
        assert!(row1.name.iter().any(|p| p.kind == crate::workbench::INSERTED));

        // Random: another file.
        ui.invoke_wb_random();
        assert_ne!(ui.get_wb_original(), "a_1.txt");
        ui.invoke_wb_back();
        assert_eq!(ui.get_wb_original(), "a_1.txt");

        // Search and pick.
        ui.invoke_wb_search("C_".into());
        assert_eq!(ui.get_wb_search_results().row_count(), 1);
        ui.invoke_wb_pick(0);
        assert_eq!(ui.get_wb_original(), "c_3.txt");

        // Pin by key.
        key(&ui, "p");
        assert_eq!(ui.get_wb_pins().row_count(), 1);
        key(&ui, "P");
        assert_eq!(ui.get_wb_pins().row_count(), 0);

        // Stop after step 1: later steps dim, renaming is off until a full preview.
        preview_now(&app);
        assert!(ui.get_can_rename());
        ui.invoke_wb_stop(0);
        assert_eq!(ui.get_stop_at(), 0);
        preview_now(&app);
        assert!(!ui.get_can_rename());
        assert_eq!(ui.get_wb_flow().row_data(1).unwrap().state, 6);
        ui.invoke_wb_clear_stop();
        assert!(!ui.get_can_rename(), "still the partial preview");
        preview_now(&app);
        assert!(ui.get_can_rename());

        // The recipe item shows the recipe settings.
        ui.invoke_select_step(-1);
        assert!(ui.get_options().row_count() > 0);

        // Text view: valid text applies after the pause, invalid text reports.
        ui.set_wb_text_view(true);
        assert!(ui.get_recipe_text().contains("type = \"number\""));
        ui.invoke_wb_text_edited(
            "schema = 1\nname = \"t\"\n# mine\n[[step]]\ntype = \"case\"\nmode = \"lower\"\n".into(),
        );
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(400));
        assert_eq!(ui.get_steps().row_count(), 1);
        assert!(app.ctx.st.borrow().original.as_deref().is_some_and(|o| o.contains("# mine")));
        ui.invoke_wb_text_edited("schema = 1\nname = [".into());
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(400));
        assert!(!ui.get_text_error().is_empty());
        assert_eq!(ui.get_steps().row_count(), 1, "the last valid recipe stays");

        // Back to Simple: the stop is gone, the page too.
        ui.invoke_wb_stop(0);
        ui.invoke_mode_changed(0);
        assert_eq!(app.ctx.st.borrow().wb.stop_at, None);
    }

    #[test]
    fn long_dropdowns_search_as_you_type() {
        assert!(matches_words("Camera model", "cam MOD"));
        assert!(!matches_words("Camera model", "lens"));
        let (_dir, ui, _app) = setup();
        ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
        ui.show().unwrap();
        // The recipe chooser lists more than six recipes: it has a search box.
        // The recipe chooser at the top of the recipe panel.
        let select = i_slint_backend_testing::ElementHandle::find_by_element_type_name(&ui, "Select")
            .find(|s| s.absolute_position().y < 200.0)
            .expect("recipe chooser");
        press_release(&ui, center(&select));
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
        for ch in "photo".chars() {
            key(&ui, &ch.to_string());
        }
        key(&ui, &SharedString::from(slint::platform::Key::Return));
        assert!(ui.get_recipe_name().contains("Photo"), "{}", ui.get_recipe_name());

        // The steps library: typing narrows it, Enter adds the first match.
        ui.invoke_new_recipe();
        ui.invoke_add_step("case".into());
        ui.invoke_select_step(-1);
        let add = i_slint_backend_testing::ElementHandle::find_by_accessible_label(&ui, "Add step")
            .find(|e| e.type_name().is_some_and(|t| t == "Button"))
            .expect("add step button");
        press_release(&ui, center(&add));
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
        for ch in "counter".chars() {
            key(&ui, &ch.to_string());
        }
        assert_eq!(ui.get_library().row_count(), 1);
        key(&ui, &SharedString::from(slint::platform::Key::Return));
        let kinds: Vec<String> = ui.get_steps().iter().map(|s| s.kind.to_string()).collect();
        assert_eq!(kinds.last().map(String::as_str), Some("number"), "{kinds:?}");
    }

    #[test]
    fn density_is_applied_and_remembered() {
        let (dir, ui, _app) = setup();
        assert_eq!(ui.global::<Theme>().get_density(), 1, "comfortable by default");
        ui.invoke_density_changed(2);
        assert_eq!(ui.global::<Theme>().get_density(), 2);
        assert!(ui.global::<Theme>().get_row_h() > 40.0);
        let saved = persist::load_settings(&Dirs { config: dir.path().join("config"), data: dir.path().join("data") });
        assert_eq!(saved.density, 2);
        ui.invoke_density_changed(9);
        assert_eq!(ui.global::<Theme>().get_density(), 2, "clamped");
    }

    #[test]
    fn result_line_follows_the_trace() {
        use edict_engine::pipeline::{StepTrace, Trace, TraceState};
        let t = Trace {
            path: "/r/a.txt".into(),
            before: "a.txt".into(),
            steps: vec![
                StepTrace { index: 0, state: TraceState::Done("A.txt".into()) },
                StepTrace { index: 1, state: TraceState::Skipped },
                StepTrace { index: 2, state: TraceState::Failed("missing value: artist".into()) },
                StepTrace { index: 3, state: TraceState::NotReached },
            ],
            companion_of: None,
        };
        assert_eq!(result_line(Some(&t), 0), (1, "a.txt".into(), "A.txt".into(), String::new()));
        assert_eq!(result_line(Some(&t), 1), (2, "A.txt".into(), String::new(), String::new()));
        assert_eq!(result_line(Some(&t), 2).0, 4);
        assert_eq!(result_line(Some(&t), 3).0, 5);
        assert_eq!(result_line(Some(&t), -1).0, 0);
        assert_eq!(result_line(None, 0).0, 0);
        let c = Trace {
            path: "/x/a.xmp".into(),
            before: "a.xmp".into(),
            steps: vec![],
            companion_of: Some("/x/a.cr3".into()),
        };
        assert_eq!(result_line(Some(&c), 0), (6, "a.xmp".into(), "a.cr3".into(), String::new()));
        // A step that moves the file into folders: file name plus the folder.
        let f = Trace {
            path: "/r/sub/a.jpg".into(),
            before: "sub/a.jpg".into(),
            steps: vec![StepTrace { index: 0, state: TraceState::Done("2024/2024-07-15/a.jpg".into()) }],
            companion_of: None,
        };
        assert_eq!(result_line(Some(&f), 0), (1, "a.jpg".into(), "a.jpg".into(), "2024/2024-07-15".into()));
    }

    #[test]
    fn steps_come_from_the_library_by_mouse() {
        use i_slint_backend_testing::ElementHandle;
        use slint::platform::PointerEventButton;
        let (_dir, ui, _app) = setup();
        ui.window().set_size(slint::LogicalSize::new(1200.0, 900.0));
        ui.show().unwrap();
        ui.invoke_add_step("case".into()); // the add button shows below the steps
        let click = |label: &str| {
            ElementHandle::find_by_accessible_label(&ui, label)
                .find(|e| e.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Button))
                .unwrap_or_else(|| panic!("no button {label}"))
                .mock_single_click(PointerEventButton::Left);
        };
        click("Add step");
        let number =
            ElementHandle::find_by_accessible_label(&ui, "Number").next().expect("the library lists the Number step");
        number.mock_single_click(PointerEventButton::Left);
        assert_eq!(ui.get_steps().row_count(), 2);
        assert_eq!(ui.get_steps().row_data(1).unwrap().kind, "number");
        assert_eq!(ui.get_selected_step(), 1);
        let keys: Vec<String> = ui.get_fields().iter().map(|f| f.key.to_string()).collect();
        assert!(keys.contains(&"digits".to_owned()) && keys.contains(&"position".to_owned()), "{keys:?}");
    }

    #[test]
    fn steps_reorder_by_dragging() {
        use i_slint_backend_testing::ElementHandle;
        use slint::platform::PointerEventButton;
        let (_dir, ui, _app) = setup();
        ui.window().set_size(slint::LogicalSize::new(1200.0, 900.0));
        ui.show().unwrap();
        for k in ["template", "replace", "case"] {
            ui.invoke_add_step(k.into());
        }
        ui.invoke_select_step(-1);
        let kinds = || ui.get_steps().iter().map(|s| s.kind.to_string()).collect::<Vec<_>>();
        let cards = || ElementHandle::find_by_element_type_name(&ui, "StepCardView").collect::<Vec<_>>();
        assert_eq!(cards().len(), 3);

        // First card dropped into the lower half of the last one: it moves to the end.
        let last = &cards()[2];
        let target = slint::LogicalPosition::new(
            last.absolute_position().x + 100.0,
            last.absolute_position().y + last.size().height * 0.8,
        );
        cards()[0].mock_drag(target, PointerEventButton::Left);
        assert_eq!(kinds(), ["replace", "case", "template"]);
        assert_eq!(cards().len(), 3, "the floating copy is gone after the drop");
        assert_eq!(ui.get_selected_step(), -1, "a drag doesn't select");

        // A plain click still selects.
        cards()[1].mock_single_click(PointerEventButton::Left);
        assert_eq!(ui.get_selected_step(), 1);
    }

    #[test]
    fn editing_steps_through_the_ui() {
        let (_dir, ui, _app) = setup();
        assert_eq!(ui.get_steps().row_count(), 0);
        assert!(!ui.get_can_rename());

        ui.invoke_quick_action("clean".into());
        assert_eq!(ui.get_steps().row_count(), 2);
        assert!(ui.get_dirty());
        assert_eq!(ui.get_selected_step(), 0);
        assert!(ui.get_fields().row_count() > 0);

        ui.invoke_add_step("replace".into());
        assert_eq!(ui.get_steps().row_count(), 3);
        assert_eq!(ui.get_selected_step(), 2);
        ui.invoke_field_toggled("regex".into(), true);
        ui.invoke_field_edited("find".into(), "(".into());
        let find = ui.get_fields().iter().find(|f| f.key == "find").unwrap();
        assert_eq!(find.value, "(");
        assert!(!find.error.is_empty(), "invalid regex is reported on the field");
        assert!(ui.get_issues().row_count() > 0, "and blocks the recipe");

        ui.invoke_move_step(2, -1);
        assert_eq!(ui.get_selected_step(), 1);
        assert_eq!(ui.get_steps().row_data(1).unwrap().kind, "replace");
        ui.invoke_delete_step(1);
        assert_eq!(ui.get_steps().row_count(), 2);
        assert_eq!(ui.get_issues().row_count(), 0);
        ui.invoke_toggle_step(0, false);
        assert!(!ui.get_steps().row_data(0).unwrap().enabled);
    }

    #[test]
    fn starters_are_readonly_until_saved_as() {
        let (dir, ui, _app) = setup();
        assert!(ui.get_library_names().row_count() >= 7);
        ui.invoke_library_selected(0);
        assert!(ui.get_readonly());
        assert!(!ui.get_dirty());
        assert_eq!(ui.get_library_current(), 0);

        ui.invoke_save_recipe_as();
        assert!(!ui.get_prompt_title().is_empty());
        ui.set_prompt_value("My numbering".into());
        ui.invoke_prompt_done(true);
        assert!(ui.get_prompt_title().is_empty());
        assert!(!ui.get_readonly());
        assert!(!ui.get_dirty());
        assert_eq!(ui.get_recipe_name(), "My numbering");
        let saved = dir.path().join("config/recipes/my-numbering.toml");
        let text = std::fs::read_to_string(&saved).unwrap();
        assert!(text.contains("name = \"My numbering\""), "{text}");
        assert!(text.contains("# Puts a running number"), "starter comments survive: {text}");
        // The library now lists it and selects it.
        assert_eq!(ui.get_library_names().row_data(ui.get_library_current() as usize).unwrap(), "My numbering");
    }

    #[test]
    fn presets_and_settings_persist() {
        let (dir, ui, _app) = setup();
        ui.invoke_add_step("case".into());
        ui.invoke_save_preset(0);
        ui.set_prompt_value("Title it".into());
        ui.invoke_prompt_done(true);
        assert_eq!(ui.get_preset_names().row_count(), 1);
        ui.invoke_add_preset(0);
        assert_eq!(ui.get_steps().row_count(), 2);

        ui.invoke_theme_changed(2);
        ui.invoke_policy_changed(2);
        let dirs = Dirs { config: dir.path().join("config"), data: dir.path().join("data") };
        let s = persist::load_settings(&dirs);
        assert_eq!((s.theme, s.policy), (2, 2));
    }

    #[test]
    fn unsaved_edits_need_confirmation() {
        let (_dir, ui, _app) = setup();
        ui.invoke_add_step("case".into());
        assert!(ui.get_dirty());
        ui.invoke_library_selected(0);
        assert!(!ui.get_confirm_text().is_empty(), "asks before discarding");
        ui.invoke_confirm_done(false);
        assert!(ui.get_confirm_text().is_empty());
        assert_eq!(ui.get_steps().row_count(), 1, "edits kept");
        ui.invoke_library_selected(0);
        ui.invoke_confirm_done(true);
        assert!(!ui.get_dirty());
        assert!(ui.get_readonly(), "starter loaded");
    }

    #[test]
    fn options_change_the_recipe() {
        let (_dir, ui, _app) = setup();
        assert!(ui.get_options().row_count() >= 7);
        ui.invoke_option_edited("counter.start".into(), "5".into());
        assert!(ui.get_dirty());
        let start = ui.get_options().iter().find(|f| f.key == "counter.start").unwrap();
        assert_eq!(start.value, "5");
    }

    #[test]
    fn inputs_follow_renames() {
        let moves = vec![(PathBuf::from("/a/x"), PathBuf::from("/a/y")), (PathBuf::from("/a"), PathBuf::from("/b"))];
        assert_eq!(follow(Path::new("/a/x"), &moves), PathBuf::from("/b/y"));
        assert_eq!(follow(Path::new("/a/z"), &moves), PathBuf::from("/b/z"));
        assert_eq!(follow(Path::new("/c"), &moves), PathBuf::from("/c"));
    }
}
