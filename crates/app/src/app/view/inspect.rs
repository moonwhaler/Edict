//! The Inspect page: one file through every step (`Inspect`).

use std::path::{Path, PathBuf};

use edict_engine::pipeline::{Trace, TraceState};
use edict_engine::plan::{Row, RowStatus};
use edict_engine::recipe::OutputMode;
use slint::{ComponentHandle, Model, ModelRc, SharedString};

use super::{Keep, file_name, list, split_folder, sync};
use crate::app::{Ctx, Pending, State};
use crate::messages::localize;
use crate::preview::{human_size, problem_code};
use crate::workbench::{RowKind, change_summary, diff};
use crate::worker::Preview;
use crate::{
    AppWindow, CompanionRow, DiffPart, FlowRow, Inspect, PinRow, Strings, TokenChip, TokenSearch, recipe_edit,
};

impl Keep for FlowRow {}

fn parts(v: Vec<(String, i32)>) -> ModelRc<DiffPart> {
    list(v.into_iter().map(|(text, kind)| DiffPart { text: text.into(), kind }))
}

/// "Photos/2024" for /home/me/Photos/2024/x.jpg added as /home/me/Photos.
fn folder_of(roots: &[PathBuf], p: &Path) -> String {
    let parent = p.parent().unwrap_or(Path::new(""));
    for r in roots {
        let base = if r.is_dir() { r.as_path() } else { r.parent().unwrap_or(Path::new("")) };
        if let Ok(rel) = parent.strip_prefix(base) {
            let top = file_name(base);
            let rel = rel.to_string_lossy();
            return if rel.is_empty() { top } else { format!("{top}/{rel}") };
        }
    }
    parent.display().to_string()
}

/// Where the row ends up; where it is when it has no new name.
fn target_of(r: &Row) -> &Path {
    r.final_path.as_ref().or(r.target.as_ref()).unwrap_or(&r.source)
}

/// The header: the example's folder, its names and its companions. Returns the
/// example's problem, if it has one.
fn show_example(ui: &AppWindow, page: &Inspect, st: &State, preview: &Preview, i: usize) -> String {
    let rows = &preview.plan.rows;
    let source = &rows[i].source;
    let target = target_of(&rows[i]);
    let roots = &st.inputs().paths;
    let original = file_name(source);
    page.set_folder(folder_of(roots, source).into());
    page.set_target(parts(diff(&original, &file_name(target), false)));
    page.set_original(original.into());
    let dest = match &preview.dest {
        Some(d) => target
            .parent()
            .and_then(|tp| tp.strip_prefix(d).ok())
            .map(|rel| format!("{}/{}", file_name(d), rel.display()))
            .unwrap_or_default(),
        None if target.parent() != source.parent() => folder_of(roots, target),
        None => String::new(),
    };
    page.set_dest(dest.trim_end_matches('/').into());
    page.set_companions(list(
        rows[i + 1..]
            .iter()
            .zip(preview.roles.get(i + 1..).unwrap_or_default())
            .take_while(|(_, role)| **role == 2)
            .map(|(r, _)| CompanionRow {
                original: file_name(&r.source).into(),
                target: file_name(target_of(r)).into(),
            }),
    ));
    match &rows[i].status {
        RowStatus::Problems { problems } => {
            let strings = ui.global::<Strings>();
            let text = |p| {
                let (code, arg) = problem_code(p);
                strings.invoke_problem(code, arg.into()).to_string()
            };
            problems.iter().map(text).collect::<Vec<_>>().join("; ")
        }
        _ => String::new(),
    }
}

fn show_no_example(page: &Inspect) {
    page.set_folder(SharedString::new());
    page.set_original(SharedString::new());
    page.set_target(parts(Vec::new()));
    page.set_dest(SharedString::new());
    page.set_companions(list([]));
}

/// The name after every step, changes marked. Trace names are "folders/file":
/// rows show the file name, and the folder only where a step changed it.
fn flow(ui: &AppWindow, st: &State, trace: Option<&Trace>) -> Vec<FlowRow> {
    let strings = ui.global::<Strings>();
    let label = |k: &str, v: &str| strings.invoke_choice_label_for(k.into(), v.into()).to_string();
    let mut prev = trace.map(|t| split_folder(&t.before)).unwrap_or_default();
    st.recipe
        .steps
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let mut row = FlowRow {
                kind: recipe_edit::kind_of(s).into(),
                summary: s.summary(&label).into(),
                enabled: s.enabled(),
                name: parts(Vec::new()),
                ..Default::default()
            };
            if st.wb.stop_at.is_some_and(|k| i > k) {
                row.state = 6;
                return row;
            }
            match trace.and_then(|t| t.steps.get(i)).map(|t| &t.state) {
                Some(TraceState::Done(n)) => {
                    let (dir, file) = split_folder(n);
                    row.state = 1;
                    row.name = parts(change_summary(&diff(&prev.1, &file, true)));
                    if dir != prev.0 {
                        row.folder = dir.clone().into();
                    }
                    prev = (dir, file);
                }
                Some(TraceState::Skipped) => row.state = 2,
                Some(TraceState::Disabled) => row.state = 3,
                Some(TraceState::Failed(m)) => {
                    row.state = 4;
                    row.note = localize(m).into();
                }
                Some(TraceState::NotReached) => row.state = 5,
                None => {}
            }
            row
        })
        .collect()
}

/// The values worth showing under the example's name.
fn facts(ui: &AppWindow) -> Vec<TokenChip> {
    const FACTS: [&str; 7] =
        ["size", "modified", "media.date", "exif.model", "audio.artist", "audio.album", "audio.track"];
    ui.global::<TokenSearch>()
        .get_tokens()
        .iter()
        .filter(|t| !t.value.is_empty() && FACTS.contains(&t.name.as_str()))
        // Sizes read better as "2.4 MB" than as a byte count.
        .map(|mut t| {
            if let ("size", Ok(bytes)) = (t.name.as_str(), t.value.parse::<u64>()) {
                t.value = human_size(bytes).into();
                t.name = "size.human".into();
            }
            t
        })
        .collect()
}

/// The recipe's text, unless it is where the recipe is being edited.
pub(super) fn show_text(ui: &AppWindow, st: &State) {
    if st.pending_text.is_some() {
        return;
    }
    let page = ui.global::<Inspect>();
    page.set_text_error(SharedString::new());
    if st.mode == 1 && !st.from_text {
        page.set_text(st.text().unwrap_or_default().into());
    }
}

impl Ctx {
    /// Shows `path` as the Workbench example.
    pub(in crate::app) fn wb_show(&self, path: PathBuf) {
        self.st.borrow_mut().wb.show(path);
        self.wb_focus_changed();
    }

    pub(in crate::app) fn wb_focus_changed(&self) {
        self.refresh_tokens();
        self.request_trace();
        self.refresh_workbench();
    }

    /// Everything the Inspect page shows, from the latest preview, the
    /// trace of the example and the recipe.
    pub(in crate::app) fn refresh_workbench(&self) {
        let Some(ui) = self.ui() else { return };
        let st = self.st.borrow();
        if st.mode != 1 {
            return;
        }
        let page = ui.global::<Inspect>();
        let preview = self.model.latest();
        let rows: &[Row] = preview.as_ref().map_or(&[], |p| &p.plan.rows);
        let focus = st.wb.focus.as_ref();
        let example = focus.and_then(|f| rows.iter().position(|r| &r.source == f));
        page.set_has_example(example.is_some());
        page.set_file_count(rows.len() as i32);
        page.set_filter_text(st.recipe.filter.extensions.join(", ").into());
        page.set_output_mode(match st.recipe.output.as_ref().map(|o| o.mode) {
            Some(OutputMode::Move) => 1,
            Some(OutputMode::Copy) => 2,
            _ => 0,
        });
        page.set_stop_at(st.wb.stop_at.map_or(-1, |s| s as i32));
        page.set_pool(st.wb.pool.index());
        page.set_can_back(st.wb.can_back());
        page.set_can_forward(st.wb.can_forward());
        page.set_pinned(focus.is_some_and(|f| st.wb.pins.contains(f)));
        let problem = match (&preview, example) {
            (Some(p), Some(i)) => show_example(&ui, &page, &st, p, i),
            _ => {
                show_no_example(&page);
                String::new()
            }
        };

        let trace = st.trace.as_ref().filter(|t| example.is_some() && focus == Some(&t.path));
        page.set_companion_of(trace.and_then(|t| t.companion_of.as_deref()).map(file_name).unwrap_or_default().into());
        let flow = flow(&ui, &st, trace);
        // A step that fails says more than the missing name it leads to.
        let failed = flow.iter().position(|s| s.state == 4);
        page.set_problem_step(failed.map_or(-1, |i| i as i32));
        page.set_problem_text(failed.map_or(problem.into(), |i| flow[i].note.clone()));
        if let Some(m) = sync(&page.get_flow(), flow, |a, b| a.kind == b.kind) {
            page.set_flow(m);
        }
        page.set_facts(list(facts(&ui)));
        // Pinned files: their end result from the preview.
        let pinned = st.wb.pins.iter().filter_map(|p| rows.iter().find(|r| &r.source == p));
        page.set_pins(list(pinned.map(|r| {
            let original = file_name(&r.source);
            PinRow {
                folder: folder_of(&st.inputs().paths, &r.source).into(),
                target: parts(diff(&original, &file_name(target_of(r)), false)),
                original: original.into(),
                problem: matches!(r.status, RowStatus::Problems { .. }),
            }
        })));
    }

    /// Rows of the latest preview for the random picker.
    pub(in crate::app) fn wb_rows(&self) -> Vec<(PathBuf, RowKind)> {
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
    pub(in crate::app) fn set_mode(&self, mode: i32) {
        self.apply_text();
        if self.st.borrow().pending_text.is_some() {
            if let Some(ui) = self.ui() {
                ui.set_mode(self.st.borrow().mode);
            }
            return self.discard_guard(Pending::Mode(mode));
        }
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
    pub(in crate::app) fn apply_text(&self) {
        let Some(text) = self.st.borrow_mut().pending_text.take() else { return };
        let Some(ui) = self.ui() else { return };
        let page = ui.global::<Inspect>();
        let applied = self.st.borrow_mut().set_text(&text);
        match applied {
            Ok(()) => {
                {
                    let mut st = self.st.borrow_mut();
                    let n = st.recipe.steps.len();
                    st.wb.clamp_stop(n);
                    st.from_text = true;
                }
                page.set_text_error(SharedString::new());
                self.checkpoint();
                self.refresh_recipe();
                self.st.borrow_mut().from_text = false;
                self.changed(false);
            }
            Err(e) => {
                let msg = e.to_string();
                page.set_text_error(msg.lines().take(3).collect::<Vec<_>>().join(" ").into());
                page.set_text(text.as_str().into());
                self.st.borrow_mut().pending_text = Some(text);
            }
        }
    }
}
