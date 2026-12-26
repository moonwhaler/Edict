//! What the list shows changes: what hangs on its rows goes along.

use super::*;

impl Ctx {
    /// Changes which rows are listed. A name being typed stays with its file.
    pub(super) fn change_rows(&self, change: impl FnOnce(&PreviewModel)) {
        let Some(ui) = self.ui() else { return };
        let names = ui.global::<Names>();
        let edited = usize::try_from(names.get_editing()).ok().and_then(|row| self.model.source(row));
        change(&self.model);
        if let Some(edited) = edited {
            match self.model.row_of(&edited) {
                Some(row) => names.invoke_move_to(row as i32),
                None => names.invoke_stop(),
            }
        }
    }

    /// Nothing is listed: no word about the last preview stays.
    pub(super) fn reset_preview(&self) {
        self.worker.cancel();
        self.change_rows(|model| {
            model.show_only(None);
            model.clear();
        });
        self.st.borrow_mut().trace = None;
        self.refresh_result();
        let Some(ui) = self.ui() else { return };
        let files = ui.global::<Files>();
        files.set_note(SharedString::new());
        files.set_progress(SharedString::new());
        ui.global::<Problems>().set_showing(SharedString::new());
    }
}
