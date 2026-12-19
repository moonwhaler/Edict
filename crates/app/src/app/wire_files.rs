//! Callbacks: files.

use super::*;

fn pick_files() -> Vec<PathBuf> {
    rfd::FileDialog::new().pick_files().unwrap_or_default()
}

fn pick_folders() -> Vec<PathBuf> {
    rfd::FileDialog::new().pick_folders().unwrap_or_default()
}

pub(super) fn wire_files(ui: &AppWindow, ctx: &Ctx) {
    let files = ui.global::<Files>();
    let selection = ui.global::<Selection>();

    // Intake
    on!(ctx, files.on_add_files, |c| {
        c.add_paths(pick_files());
    });
    on!(ctx, files.on_add_folder, |c| {
        c.add_paths(pick_folders());
    });
    on!(ctx, files.on_paste_paths, |c| {
        let text = arboard::Clipboard::new().and_then(|mut cb| cb.get_text()).unwrap_or_default();
        let paths = text
            .lines()
            .map(|l| l.trim().trim_start_matches("file://"))
            .filter(|l| !l.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.exists())
            .collect();
        c.add_paths(paths);
    });
    on!(ctx, files.on_open_recent, |c, i| {
        let path = c.st.borrow().settings.recent.get(i as usize).cloned();
        if let Some(p) = path.filter(|p| p.exists()) {
            c.add_paths(vec![p]);
        }
    });
    on!(ctx, files.on_clear, |c| {
        c.st.borrow_mut().clear_files();
        c.model.clear();
        c.checkpoint();
        c.changed(true);
        c.show_counts();
    });
    on!(ctx, files.on_recursive_changed, |c, v| {
        c.st.borrow_mut().set_recursive(v);
        if let Some(ui) = c.ui() {
            ui.global::<Files>().set_recursive(v);
        }
        c.checkpoint();
        c.changed(true);
    });
    {
        use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
        let c = ctx.clone();
        ui.window().on_winit_window_event(move |_, event| {
            match event {
                winit::event::WindowEvent::DroppedFile(path) => {
                    c.add_paths(vec![path.clone()]);
                    EventResult::PreventDefault
                }
                // Files may have changed while the window was in the background.
                winit::event::WindowEvent::Focused(true) => {
                    c.changed(true);
                    EventResult::Propagate
                }
                _ => EventResult::Propagate,
            }
        });
    }

    // Preview table
    on!(ctx, files.on_filter_changed, |c, f| {
        c.model.set_filter(f);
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
        c.checkpoint();
        c.changed(false);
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
