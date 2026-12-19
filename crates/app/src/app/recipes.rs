//! Opening, editing and saving recipes, and the recipe library.

use super::*;

/// What to do once the user agrees to discard unsaved recipe edits.
pub(super) enum Pending {
    Load(usize),
    New,
    /// A built-in starter picked from the goals gallery, by name.
    Starter(String),
    /// Leave recipe text with an error: for the other page, or for good.
    Mode(i32),
    Close,
}

impl Ctx {
    pub(super) fn discard_guard(&self, action: Pending) {
        self.apply_text();
        let (dirty, bad_text) = {
            let st = self.st.borrow();
            (st.dirty(), st.pending_text.is_some())
        };
        if dirty || bad_text {
            if let Some(ui) = self.ui() {
                let strings = ui.global::<Strings>();
                ui.set_confirm_text(match action {
                    Pending::Mode(_) | Pending::Close => strings.invoke_discard_bad_text(),
                    _ => strings.invoke_discard_text(),
                });
            }
            self.st.borrow_mut().pending = Some(action);
        } else {
            self.perform(action);
        }
    }

    pub(super) fn perform(&self, action: Pending) {
        match action {
            Pending::Load(i) => self.load_entry(i),
            Pending::Starter(name) => {
                // An editable, unsaved copy: the steps can be changed at once.
                let id = format!("starter:{name}");
                let Some(Ok(loaded)) = library::starters().into_iter().find(|e| e.id == id).map(|e| e.loaded) else {
                    return;
                };
                let selected = if loaded.recipe.steps.is_empty() { -1 } else { 0 };
                self.replace_recipe(|s| s.open(loaded.recipe, None, selected));
            }
            Pending::Mode(mode) => {
                self.st.borrow_mut().pending_text = None;
                self.set_mode(mode);
            }
            Pending::Close => {
                self.save_all();
                if !self.stop_run_to_close() {
                    let _ = slint::quit_event_loop();
                }
            }
            Pending::New => {
                let name = self.ui().map(|u| u.global::<Strings>().invoke_untitled().to_string()).unwrap_or_default();
                self.replace_recipe(|s| s.open_new(&name));
            }
        }
    }

    /// Opens another recipe in the editor.
    fn replace_recipe(&self, open: impl FnOnce(&mut Session)) {
        {
            let mut st = self.st.borrow_mut();
            open(&mut st);
            st.wb.stop_at = None;
            st.pending_text = None;
        }
        self.checkpoint();
        self.refresh_recipe();
        self.changed(true);
    }

    /// Reads the recipe library and the step presets again.
    pub(super) fn reload_library(&self) {
        let folders = self.st.borrow().dirs.as_ref().map(|d| (d.recipes(), d.presets()));
        let asked = self.st.borrow_mut().library_request.ask();
        self.latest(
            asked,
            move |_| {
                let mut entries = library::starters();
                let Some((recipes, presets)) = folders else { return (entries, Vec::new()) };
                entries.extend(library::list(&recipes).unwrap_or_default());
                (entries, library::presets(&presets).unwrap_or_default())
            },
            |c, (entries, presets)| {
                {
                    let mut st = c.st.borrow_mut();
                    st.library = entries;
                    st.presets = presets;
                }
                if let Some(ui) = c.ui() {
                    show_library(&ui, &c.st.borrow());
                }
            },
        );
    }

    /// Recipe edits: refresh the panel and the preview.
    pub(super) fn recipe_changed(&self) {
        self.st.borrow_mut().pending_text = None;
        self.checkpoint();
        self.refresh_recipe();
        self.changed(false);
    }

    pub(super) fn load_entry(&self, i: usize) {
        let Some(e) = self.st.borrow().library.get(i).cloned() else { return };
        match e.loaded {
            // A built-in starter opens as an unsaved copy that can be edited at
            // once; a recipe file stays tied to its file. Either way the text is
            // kept, so comments survive a save.
            Ok(loaded) => self.replace_recipe(|s| s.open(loaded.recipe, Some((e.text, e.path)), -1)),
            Err(message) => {
                self.refresh_recipe();
                self.toast(message.into(), false);
            }
        }
    }

    /// Takes over text typed just before a save. Says so, and gives false,
    /// when it is no recipe.
    pub(super) fn ready_to_save(&self) -> bool {
        self.apply_text();
        let ready = self.st.borrow().pending_text.is_none();
        if let Some(ui) = self.ui().filter(|_| !ready) {
            self.toast(ui.global::<Strings>().invoke_bad_text_not_saved(), false);
        }
        ready
    }

    pub(super) fn save(&self, path: PathBuf) {
        let (text, result) = {
            let st = self.st.borrow();
            (st.text().unwrap_or_default(), library::save(&path, &st.recipe, st.original()))
        };
        match result {
            Ok(()) => {
                {
                    let mut st = self.st.borrow_mut();
                    st.saved_as(path, text);
                    let State { session, history, .. } = &mut *st;
                    history.saved(session);
                }
                self.reload_library();
                self.refresh_recipe();
                self.save_workspace();
            }
            Err(e) => self.toast(e.into(), false),
        }
    }
}
