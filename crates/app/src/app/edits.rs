//! The one way an edit gets from the session to the screen.

use super::*;

/// What an edit changed, which decides what is refreshed after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Change {
    /// What happens to the listed files: left out, taken off, named by hand,
    /// or given values the recipe asks for.
    Files,
    /// Which files and folders are read.
    Listing,
    /// One setting. The others keep what was typed in them, also when the
    /// recipe can't take it.
    Setting,
    /// The steps, or the recipe as a whole.
    Recipe,
    /// Another recipe was opened.
    Document,
    /// The recipe's text, typed in Inspect.
    Text,
    /// How clashes and other systems' rules are treated.
    Checks,
}

impl Ctx {
    /// Call after an edit of the session: makes it an undo step and shows it.
    pub(super) fn edited(&self, change: Change) {
        {
            let mut st = self.st.borrow_mut();
            if matches!(change, Change::Recipe | Change::Document | Change::Text) {
                st.refused.clear();
            }
            if matches!(change, Change::Setting | Change::Recipe | Change::Document) {
                st.pending_text = None;
            }
        }
        self.checkpoint();
        if change == Change::Checks {
            self.save_settings();
        }
        if !matches!(change, Change::Files | Change::Listing) {
            self.st.borrow_mut().from_text = change == Change::Text;
            self.refresh_recipe();
            self.st.borrow_mut().from_text = false;
        }
        self.changed(matches!(change, Change::Listing | Change::Document));
        if change == Change::Listing {
            self.show_counts();
        }
    }
}
