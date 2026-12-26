//! The system's file dialogs. The window goes on working while one is open.

use super::*;

impl Ctx {
    /// Waits for the answer of a file dialog and hands what was picked to
    /// `done`. Asks for nothing while another dialog is open.
    pub(super) fn pick<T: 'static>(
        &self,
        answer: impl Future<Output = Option<T>> + 'static,
        done: impl FnOnce(&Ctx, T) + 'static,
    ) {
        if std::mem::replace(&mut self.st.borrow_mut().dialog_open, true) {
            return;
        }
        let c = self.clone();
        let asked = slint::spawn_local(async move {
            let picked = answer.await;
            c.st.borrow_mut().dialog_open = false;
            if let Some(picked) = picked {
                done(&c, picked);
            }
        });
        if asked.is_err() {
            self.st.borrow_mut().dialog_open = false;
        }
    }
}

/// Where the picked files and folders are.
pub(super) fn paths(picked: Vec<rfd::FileHandle>) -> Vec<PathBuf> {
    picked.into_iter().map(Into::into).collect()
}
