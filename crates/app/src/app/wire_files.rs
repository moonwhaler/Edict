//! Callbacks: files.

use super::*;

pub(super) fn wire_files(ui: &AppWindow, ctx: &Ctx) {
    macro_rules! on {
        ($name:ident, |$c:ident $(, $arg:ident)*| $body:block) => {{
            let $c = ctx.clone();
            ui.$name(move |$($arg),*| $body);
        }};
    }

    // Intake
    on!(on_add_files, |c| {
        c.add_paths(pick_files());
    });
    on!(on_add_folder, |c| {
        c.add_paths(pick_folders());
    });
    on!(on_paste_paths, |c| {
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
    on!(on_open_recent, |c, i| {
        let path = c.st.borrow().settings.recent.get(i as usize).cloned();
        if let Some(p) = path.filter(|p| p.exists()) {
            c.add_paths(vec![p]);
        }
    });
    on!(on_clear_items, |c| {
        {
            let mut st = c.st.borrow_mut();
            st.inputs.paths.clear();
            st.excluded.clear();
            st.removed.clear();
        }
        c.model.clear();
        c.changed(true);
        c.show_counts();
    });
    on!(on_recursive_changed, |c, v| {
        c.st.borrow_mut().inputs.recursive = v;
        if let Some(ui) = c.ui() {
            ui.set_recursive(v);
        }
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
                    c.worker.fs.invalidate_all();
                    c.changed(false);
                    EventResult::Propagate
                }
                _ => EventResult::Propagate,
            }
        });
    }

    // Preview table
    on!(on_filter_changed, |c, f| {
        c.model.set_filter(f);
        if let Some(ui) = c.ui() {
            ui.set_filter(f);
        }
    });
    on!(on_row_pressed, |c, i, shift, ctrl| {
        let anchor = c.st.borrow().anchor;
        c.model.press(i as usize, shift, ctrl, anchor);
        if !shift {
            c.st.borrow_mut().anchor = Some(i as usize);
        }
        c.refresh_tokens();
        c.request_trace();
        c.refresh_selection();
    });
    on!(on_select_all, |c| {
        c.model.select_all();
        c.refresh_selection();
    });
    on!(on_toggle_exclude, |c, i| {
        let Some(path) = c.model.source(i as usize) else { return };
        {
            let mut st = c.st.borrow_mut();
            if !st.excluded.remove(&path) {
                st.excluded.insert(path);
            }
        }
        c.checkpoint();
        c.changed(false);
    });
    on!(on_remove_selected, |c| {
        let sel = c.model.selection();
        if sel.is_empty() {
            return;
        }
        {
            let mut st = c.st.borrow_mut();
            for p in &sel {
                if let Some(pos) = st.inputs.paths.iter().position(|x| x == p) {
                    st.inputs.paths.remove(pos);
                } else {
                    st.removed.insert(p.clone());
                }
            }
        }
        c.model.deselect(&sel);
        c.checkpoint();
        c.changed(false);
    });
}
