//! Undo and redo for edits: recipe changes, fixes, exclusions and the two
//! run settings. Nothing here touches the disk; undoing a finished rename is
//! the runner's job.

use std::time::Instant;

use super::*;

/// Edits closer together than this count as one (typing in a field).
const MERGE: Duration = Duration::from_millis(700);
const DEPTH: usize = 50;

/// Everything an edit can change.
#[derive(Clone)]
pub(super) struct Snapshot {
    recipe: Recipe,
    source: Option<String>,
    original: Option<String>,
    dirty: bool,
    params: HashMap<String, String>,
    selected_step: i32,
    // Shared between snapshots: these sets can hold every loaded file.
    excluded: Arc<HashSet<PathBuf>>,
    removed: Arc<HashSet<PathBuf>>,
    manual: HashMap<PathBuf, String>,
    policy: i32,
    portable: bool,
}

#[derive(Default)]
pub(super) struct History {
    /// The state as of the last checkpoint.
    base: Option<Snapshot>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    last_edit: Option<Instant>,
    /// The edit being recorded is typing in a field (set by the caller).
    pub(super) typing: bool,
    last_was_typing: bool,
}

impl History {
    #[cfg(test)]
    pub(super) fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
}

fn shared(now: &HashSet<PathBuf>, before: Option<&Arc<HashSet<PathBuf>>>) -> Arc<HashSet<PathBuf>> {
    match before {
        Some(b) if **b == *now => b.clone(),
        _ => Arc::new(now.clone()),
    }
}

impl Ctx {
    fn snapshot(&self) -> Snapshot {
        let st = self.st.borrow();
        let base = st.history.base.as_ref();
        Snapshot {
            recipe: st.recipe.clone(),
            source: st.source.clone(),
            original: st.original.clone(),
            dirty: st.dirty,
            params: st.params.clone(),
            selected_step: st.selected_step,
            excluded: shared(&st.excluded, base.map(|b| &b.excluded)),
            removed: shared(&st.removed, base.map(|b| &b.removed)),
            manual: st.manual.clone(),
            policy: st.settings.policy,
            portable: st.settings.portable,
        }
    }

    /// Forgets all edits: at start, and after a rename run (the files the
    /// older states talk about have moved).
    pub(super) fn reset_history(&self) {
        let base = self.snapshot();
        self.st.borrow_mut().history = History { base: Some(base), ..History::default() };
    }

    /// Call after an edit: the state before it becomes one undo step.
    pub(super) fn checkpoint(&self) {
        let now = self.snapshot();
        let mut st = self.st.borrow_mut();
        let h = &mut st.history;
        // Only keystrokes merge: a fix or a click right after typing is its own step.
        let typing = std::mem::take(&mut h.typing);
        let merge =
            typing && h.last_was_typing && h.last_edit.is_some_and(|t| t.elapsed() < MERGE) && !h.undo.is_empty();
        h.last_was_typing = typing;
        if let (Some(before), false) = (h.base.take(), merge) {
            h.undo.push(before);
            if h.undo.len() > DEPTH {
                h.undo.remove(0);
            }
        }
        h.redo.clear();
        h.base = Some(now);
        h.last_edit = Some(Instant::now());
    }

    /// Steps back (or forward again). False when there is nothing to step to.
    pub(super) fn step_history(&self, back: bool) -> bool {
        let current = self.snapshot();
        let target = {
            let mut st = self.st.borrow_mut();
            let h = &mut st.history;
            let (from, to) = if back { (&mut h.undo, &mut h.redo) } else { (&mut h.redo, &mut h.undo) };
            let Some(target) = from.pop() else { return false };
            to.push(current);
            h.base = Some(target.clone());
            h.last_edit = None;
            h.last_was_typing = false;
            target
        };
        self.restore(target);
        true
    }

    fn restore(&self, s: Snapshot) {
        {
            let mut st = self.st.borrow_mut();
            st.recipe = s.recipe;
            st.source = s.source;
            st.original = s.original;
            st.dirty = s.dirty;
            st.params = s.params;
            let steps = st.recipe.steps.len() as i32;
            st.selected_step = if s.selected_step < steps { s.selected_step } else { -1 };
            st.excluded = (*s.excluded).clone();
            st.removed = (*s.removed).clone();
            st.manual = s.manual;
            st.settings.policy = s.policy;
            st.settings.portable = s.portable;
            // A partial preview or half-typed recipe text must not survive.
            st.wb.stop_at = None;
            st.pending_text = None;
            st.from_text = false;
        }
        if let Some(ui) = self.ui() {
            ui.set_policy(s.policy);
            ui.set_portable(s.portable);
            ui.set_toast(SharedString::new());
        }
        self.save_settings();
        self.refresh_recipe();
        self.changed(true);
    }
}
