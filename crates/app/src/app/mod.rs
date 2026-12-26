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
mod dialogs;
mod edits;
mod globals;
mod groups;
mod install;
mod language;
mod palette;
mod previews;
mod recipes;
mod refused;
mod rows;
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
use edict_engine::recipe::{self, Recipe, RecipeError};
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
    HistoryRow, Inspect, Library, LibraryItem, Names, OptionsForm, Palette, Place, Problems, Selection, Strings, Theme,
    ToastAction, TokenSearch, Util,
};
use background::{Latest, on_ui};
use edits::Change;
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
    /// The strip of patterns spotted in the names was closed.
    hints_dismissed: bool,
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
    /// A file dialog of the system is open.
    dialog_open: bool,
    /// Files dropped a moment ago: they arrive one by one.
    dropped: Vec<PathBuf>,
    options_open: bool,
    run: Option<runner::Handle>,
    /// No run may start: the store is being checked for an interrupted run, or
    /// one waits for the user to finish it or roll it back.
    recovery: bool,
    /// The run made last in this session, until all of it is undone.
    last_run: Option<runs::LastRun>,
    /// The run being undone.
    undoing: Option<String>,
    /// A rename has just been made: the next one waits for an edit or for
    /// "Rename again".
    finished: bool,
    /// The list is the saved one: files on it may be gone.
    restored: bool,
    /// The lock of the window that keeps the session (see
    /// [`persist::lock_workspace`]); `Ok(None)` when another window does.
    session_lock: std::io::Result<Option<std::fs::File>>,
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
    /// Settings as typed that the recipe can't take, until they are corrected.
    refused: refused::Refused,
    /// The recipe shown comes from the text view: don't rewrite its text.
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

impl State {
    /// Whether this window's session is the one the next start brings back.
    fn keeps_session(&self) -> bool {
        !matches!(self.session_lock, Ok(None))
    }

    /// Something typed is not part of the recipe, so the preview does not show
    /// what the user is looking at.
    fn has_unusable_text(&self) -> bool {
        self.pending_text.is_some() || !self.refused.is_empty()
    }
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
    rename_timer: Rc<Timer>,
    text_timer: Rc<Timer>,
    drop_timer: Rc<Timer>,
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

    fn toast(&self, text: SharedString) {
        self.toast_with(text, ToastAction::None);
    }

    /// A toast with a button.
    fn toast_with(&self, text: SharedString, action: ToastAction) {
        let Some(ui) = self.ui() else { return };
        ui.set_toast(text);
        ui.set_toast_action(action);
        self.time_toast();
    }

    /// Takes the toast away after a while, unless the pointer or the focus is
    /// on it. Starts over when it is let go.
    fn time_toast(&self) {
        let Some(ui) = self.ui() else { return };
        if ui.get_toast_held() {
            self.toast_timer.stop();
            return;
        }
        let w = self.ui.clone();
        self.toast_timer.start(TimerMode::SingleShot, Duration::from_secs(8), move || {
            if let Some(ui) = w.upgrade() {
                ui.set_toast(SharedString::new());
            }
        });
    }

    /// Takes a dropped file or folder. Those of one drop are added together.
    fn drop_path(&self, path: PathBuf) {
        self.st.borrow_mut().dropped.push(path);
        let c = self.clone();
        self.drop_timer.start(TimerMode::SingleShot, Duration::from_millis(30), move || {
            let paths = std::mem::take(&mut c.st.borrow_mut().dropped);
            c.add_paths(paths);
        });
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
        self.edited(Change::Listing);
    }
}

#[cfg(test)]
mod after_run_tests;
#[cfg(test)]
mod bar_tests;
#[cfg(test)]
mod edit_tests;
#[cfg(test)]
mod example_names_tests;
#[cfg(test)]
mod example_tests;
#[cfg(test)]
mod hint_tests;
#[cfg(test)]
mod keyboard;
#[cfg(test)]
mod list_tests;
#[cfg(test)]
mod look_tests;
#[cfg(test)]
mod metadata_tests;
#[cfg(test)]
mod name_tests;
#[cfg(test)]
mod place_tests;
#[cfg(test)]
mod preview_tests;
#[cfg(test)]
mod recipe_tests;
#[cfg(test)]
mod recovery_tests;
#[cfg(test)]
mod rows_tests;
#[cfg(test)]
mod run_tests;
#[cfg(test)]
mod session_tests;
#[cfg(test)]
mod shots;
#[cfg(test)]
mod suggestion_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod text_tests;
#[cfg(test)]
mod window_tests;
#[cfg(test)]
mod wording_tests;
