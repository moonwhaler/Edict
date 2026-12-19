//! Wires the UI to state, the preview worker and the rename thread.

/// Connects a callback of the window or of a global; its body gets the app first.
macro_rules! on {
    ($ctx:ident, $target:ident.$name:ident, |$c:ident $(, $arg:ident)*| $body:expr) => {{
        let $c = $ctx.clone();
        $target.$name(move |$($arg),*| $body);
    }};
}

mod apart;
mod background;
mod by_example;
mod counts;
mod globals;
mod groups;
mod install;
mod language;
mod palette;
mod previews;
mod recipes;
mod runs;
mod saving;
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
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use edict_engine::journal::{EndStatus, RunKind};
use edict_engine::library::{self, Entry, Preset};
use edict_engine::recipe::{self, Recipe};
use edict_engine::scan::resolve_inputs;
use edict_engine::store::Store;
use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};

use crate::persist::{self, Dirs, Saver, Settings};
use crate::preview::PreviewModel;
use crate::recipe_edit::{self, Edit};
use crate::runner::{self, Choice, Event, Outcome, Work};
use crate::session::Session;
use crate::worker::{Caches, Job, Preview, Progress, TraceResult, Worker};
use crate::{
    AppWindow, Conditions, CurrentRecipe, Details, DiffPart, Example, Fields, Files, FixOffer, GoalCard, Goals, Groups,
    HistoryRow, Inspect, Library, LibraryItem, Names, OptionsForm, Palette, Problems, Selection, Strings, Theme,
    TokenSearch, Util,
};
use background::{Latest, on_ui};
use globals::matches_words;
pub use install::install;
use recipes::Pending;
use view::*;

enum Prompt {
    SaveAs,
    Preset(usize),
    /// Name for a new group that starts with this step.
    NewGroup(usize),
    /// New name for the group this step is in.
    RenameGroup(usize),
}

/// The session, and what the window shows of it.
struct State {
    session: Session,
    dirs: Option<Dirs>,
    settings: Settings,
    /// The "starters that fit these files" strip was closed.
    goals_dismissed: bool,
    /// The date format typed in the selected step, until a preset is picked.
    typed_format: Option<String>,
    library: Vec<Entry>,
    presets: Vec<Preset>,
    anchor: Option<usize>,
    /// The visible row last pressed: where the arrow keys go on from.
    cursor: Option<usize>,
    /// The conditions offered for the selected files ("files like these").
    likes: Vec<crate::cond_edit::Row>,
    prompt: Option<Prompt>,
    pending: Option<Pending>,
    options_open: bool,
    run: Option<runner::Handle>,
    /// No run may start: the store is being checked for an interrupted run, or
    /// one waits for the user to finish it or roll it back.
    recovery: bool,
    /// The run made last in this session, until it is undone.
    last_run: Option<String>,
    /// The list is the saved one: files on it may be gone.
    restored: bool,
    save_failure_shown: bool,
    close_after_run: bool,
    /// The focused file through every step (the step editor's result line).
    trace: Option<edict_engine::pipeline::Trace>,
    /// 0 Simple, 1 Workbench.
    mode: i32,
    wb: crate::workbench::Workbench,
    /// Recipe text typed in the Workbench, applied after a short pause. Text
    /// that is no valid recipe stays here, and blocks renaming, until it is
    /// corrected or the recipe changes another way.
    pending_text: Option<String>,
    /// A recipe change comes from the text view: don't rewrite its text.
    from_text: bool,
    /// Undo and redo for edits.
    history: undo::History,
    trials: trials::Trials,
    // The newest request for what is read in the background.
    count_request: Latest,
    history_request: Latest,
    likes_request: Latest,
    tokens_request: Latest,
    library_request: Latest,
    apart_request: Latest,
    /// What tells the clashing files of the preview apart (see [`apart`]).
    apart: Option<(String, String)>,
    /// Value counts for the details panel (per value, of how many).
    counts: Option<(HashMap<&'static str, usize>, usize)>,
    /// Groups of steps that are folded (by name; kept for the session).
    collapsed: HashSet<String>,
    example: by_example::Panel,
    /// The groups the Problems panel shows: their files and their fixes.
    problem_groups: Vec<(Vec<PathBuf>, Vec<crate::fixes::Fix>)>,
}

impl Deref for State {
    type Target = Session;

    fn deref(&self) -> &Session {
        &self.session
    }
}

impl DerefMut for State {
    fn deref_mut(&mut self) -> &mut Session {
        &mut self.session
    }
}

pub struct App {
    #[cfg(test)]
    ctx: Ctx,
}

type Shared = Rc<RefCell<State>>;

#[derive(Clone)]
struct Ctx {
    ui: slint::Weak<AppWindow>,
    st: Shared,
    model: Rc<PreviewModel>,
    worker: Rc<Worker>,
    #[cfg(test)]
    caches: Arc<Caches>,
    /// A second worker that only tries fixes ("solves N").
    trials: Rc<Worker>,
    saver: Rc<Saver>,
    debounce: Rc<Timer>,
    save_timer: Rc<Timer>,
    toast_timer: Rc<Timer>,
    text_timer: Rc<Timer>,
}

impl Ctx {
    fn ui(&self) -> Option<AppWindow> {
        self.ui.upgrade()
    }

    fn show_recent(&self) {
        let Some(ui) = self.ui() else { return };
        let st = self.st.borrow();
        let recent = st.settings.recent.iter().map(|p| SharedString::from(p.display().to_string()));
        ui.global::<Files>().set_recent(list(recent));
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

    /// Adds files and folders, as they were dropped, picked or pasted.
    fn add_paths(&self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let paths: Vec<PathBuf> = resolve_inputs(&paths);
        {
            let mut st = self.st.borrow_mut();
            for p in paths.iter().filter(|p| p.is_dir()) {
                st.settings.remember(p);
            }
            st.add_paths(&paths);
        }
        self.save_settings();
        self.show_recent();
        self.checkpoint();
        self.changed(true);
        self.show_counts();
    }

    /// The checks (clashes, other systems' rules) were changed.
    fn checks_changed(&self) {
        self.checkpoint();
        self.save_settings();
        self.refresh_recipe();
        self.changed(false);
    }
}

#[cfg(test)]
mod keyboard;
#[cfg(test)]
mod run_tests;
#[cfg(test)]
mod shots;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod text_tests;
