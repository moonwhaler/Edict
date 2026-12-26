//! Callbacks: files.

use rfd::AsyncFileDialog;

use super::*;

impl Ctx {
    /// Adds the files and folders pasted text names. Says so when some or all
    /// of it leads nowhere.
    pub(super) fn paste_text(&self, text: &str) {
        let Some(ui) = self.ui() else { return };
        let strings = ui.global::<Strings>();
        let (found, missing): (Vec<PathBuf>, Vec<PathBuf>) =
            crate::pasted::paths(text).into_iter().partition(|p| p.exists());
        if !missing.is_empty() {
            self.toast(strings.invoke_paste_missing(missing.len() as i32));
        } else if found.is_empty() {
            self.toast(strings.invoke_paste_empty());
        }
        self.add_paths(found);
    }
}

pub(super) fn wire_files(ui: &AppWindow, ctx: &Ctx) {
    let files = ui.global::<Files>();
    let selection = ui.global::<Selection>();

    // Intake
    on!(ctx, files.on_add_files, |c| {
        c.pick(AsyncFileDialog::new().pick_files(), |c, picked| c.add_paths(dialogs::paths(picked)));
    });
    on!(ctx, files.on_add_folder, |c| {
        c.pick(AsyncFileDialog::new().pick_folders(), |c, picked| c.add_paths(dialogs::paths(picked)));
    });
    on!(ctx, files.on_paste_paths, |c| {
        let text = arboard::Clipboard::new().and_then(|mut cb| cb.get_text()).unwrap_or_default();
        c.paste_text(&text);
    });
    on!(ctx, files.on_open_recent, |c, i| {
        let path = c.st.borrow().settings.recent.get(i as usize).cloned();
        let (Some(path), Some(ui)) = (path, c.ui()) else { return };
        if path.exists() {
            c.add_paths(vec![path]);
        } else {
            c.toast(ui.global::<Strings>().invoke_folder_gone(path.display().to_string().into()));
        }
    });
    on!(ctx, files.on_clear, |c| {
        c.st.borrow_mut().clear_files();
        c.reset_preview();
        c.edited(Change::Listing);
    });
    on!(ctx, files.on_recursive_changed, |c, v| {
        c.st.borrow_mut().set_recursive(v);
        if let Some(ui) = c.ui() {
            ui.global::<Files>().set_recursive(v);
        }
        c.edited(Change::Listing);
    });
    {
        use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
        let c = ctx.clone();
        ui.window().on_winit_window_event(move |_, event| {
            match event {
                winit::event::WindowEvent::DroppedFile(path) => {
                    c.drop_path(path.clone());
                    EventResult::PreventDefault
                }
                // Files may have changed while the window was in the background.
                winit::event::WindowEvent::Focused(true) => {
                    c.rescan();
                    c.reload_library();
                    EventResult::Propagate
                }
                _ => EventResult::Propagate,
            }
        });
    }

    // Preview table
    on!(ctx, files.on_filter_changed, |c, f| {
        c.change_rows(|model| model.set_filter(f));
        if let Some(ui) = c.ui() {
            ui.global::<Files>().set_filter(f);
        }
    });
    on!(ctx, selection.on_press, |c, i, shift, ctrl| { c.press_row(i as usize, shift, ctrl) });
    on!(ctx, selection.on_select_all, |c| {
        c.model.select_all();
        c.refresh_selection();
    });
    on!(ctx, files.on_toggle_exclude, |c, i| {
        let Some(path) = c.model.source(i as usize) else { return };
        {
            let mut st = c.st.borrow_mut();
            if st.is_excluded(&path) {
                st.include(&[path]);
            } else {
                st.exclude([path]);
            }
        }
        c.edited(Change::Files);
    });
    on!(ctx, files.on_cancel_preview, |c| {
        c.worker.cancel();
        if let Some(ui) = c.ui() {
            let files = ui.global::<Files>();
            files.set_progress(SharedString::new());
            files.set_note(ui.global::<Strings>().invoke_preview_cancelled());
            files.set_busy(false);
        }
    });
}
