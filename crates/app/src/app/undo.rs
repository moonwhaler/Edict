//! Undo and redo for edits: files, recipe changes, fixes, exclusions and the
//! checks. Nothing here touches the disk; undoing a finished rename is the
//! runner's job.

use std::time::Instant;

use super::*;

/// Edits closer together than this count as one (typing in a field).
const MERGE: Duration = Duration::from_millis(700);
const DEPTH: usize = 50;

#[derive(Default)]
pub(super) struct History {
    /// The state as of the last checkpoint.
    base: Option<Session>,
    undo: Vec<Session>,
    redo: Vec<Session>,
    last_edit: Option<Instant>,
    /// The edit being recorded is typing in a field (set by the caller).
    pub(super) typing: bool,
    last_was_typing: bool,
    /// The newest edit is text a setting can't take: undo takes back only that.
    pub(super) refused_last: bool,
}

impl History {
    #[cfg(test)]
    pub(super) fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// Every state edits can lead back or forward to.
    pub(super) fn states_mut(&mut self) -> impl Iterator<Item = &mut Session> {
        self.base.iter_mut().chain(&mut self.undo).chain(&mut self.redo)
    }
}

impl Ctx {
    /// Forgets all edits: at start, and after a rename run (the files the
    /// older states talk about have moved).
    pub(super) fn reset_history(&self) {
        let mut st = self.st.borrow_mut();
        st.history = History { base: Some(st.session.clone()), ..History::default() };
    }

    /// Makes the change from `before` to the session as it is an undo step.
    pub(super) fn add_step(&self, before: Session) {
        self.st.borrow_mut().history.base = Some(before);
        self.checkpoint();
    }

    /// The state before an edit becomes one undo step.
    pub(super) fn checkpoint(&self) {
        let mut st = self.st.borrow_mut();
        let now = st.session.clone();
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
        h.refused_last = false;
        h.redo.clear();
        h.base = Some(now);
        h.last_edit = Some(Instant::now());
        drop(st);
        self.leave_finished();
    }

    /// Steps back (or forward again). False when there is nothing to step to.
    pub(super) fn step_history(&self, back: bool) -> bool {
        let refused = std::mem::take(&mut self.st.borrow_mut().history.refused_last);
        if back && refused {
            self.st.borrow_mut().refused.clear();
            self.refresh_recipe();
            self.refresh_can_rename();
            return true;
        }
        {
            let mut st = self.st.borrow_mut();
            let current = st.session.clone();
            let h = &mut st.history;
            let (from, to) = if back { (&mut h.undo, &mut h.redo) } else { (&mut h.redo, &mut h.undo) };
            let Some(target) = from.pop() else { return false };
            to.push(current);
            h.base = Some(target.clone());
            h.last_edit = None;
            h.last_was_typing = false;
            st.go_to(target);
            // A partial preview or half-typed text must not survive.
            st.wb.stop_at = None;
            st.pending_text = None;
            st.refused.clear();
        }
        if let Some(ui) = self.ui() {
            let st = self.st.borrow();
            ui.global::<Files>().set_recursive(st.inputs().recursive);
            ui.set_toast(SharedString::new());
        }
        self.leave_finished();
        self.save_settings();
        self.refresh_recipe();
        self.changed(false);
        self.show_counts();
        true
    }
}
