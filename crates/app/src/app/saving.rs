//! Keeps the settings and the session on disk.

use super::*;
use crate::messages::Notice;

impl Ctx {
    pub(super) fn save_workspace(&self) {
        let file = {
            let st = self.st.borrow();
            let Some(d) = st.dirs.as_ref().filter(|_| st.keeps_session()) else { return };
            (d.workspace(), persist::workspace_text(&st.workspace()))
        };
        self.write(file);
    }

    pub(super) fn save_settings(&self) {
        let file = {
            let st = self.st.borrow();
            let Some(d) = &st.dirs else { return };
            (d.settings(), persist::settings_text(&st.settings, st.checks))
        };
        self.write(file);
    }

    fn write(&self, (path, text): (PathBuf, std::io::Result<String>)) {
        match text {
            Ok(text) => self.saver.write(path, text),
            Err(e) => self.save_failed(e),
        }
        if cfg!(test) {
            self.saver.flush();
        }
    }

    /// Says once that nothing can be saved.
    pub(super) fn save_failed(&self, error: std::io::Error) {
        if std::mem::replace(&mut self.st.borrow_mut().save_failure_shown, true) {
            return;
        }
        if let Some(ui) = self.ui() {
            self.toast(ui.global::<Strings>().invoke_save_failed(Notice::from(error).text().into()));
        }
    }

    /// Saves everything before the app ends.
    pub(super) fn save_all(&self) {
        self.apply_text();
        self.save_workspace();
        self.remember_window();
        self.saver.flush();
    }

    /// Stops and rolls back a run in progress; the app ends after it. False
    /// when nothing runs.
    pub(super) fn stop_run_to_close(&self) -> bool {
        let mut st = self.st.borrow_mut();
        let Some(run) = &st.run else { return false };
        run.cancel.store(true, Ordering::SeqCst);
        let _ = run.choices.send(Choice::Rollback);
        st.close_after_run = true;
        true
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
}
