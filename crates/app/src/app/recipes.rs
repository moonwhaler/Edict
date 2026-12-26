//! Opening, editing and saving recipes, and the recipe library.

use super::*;
use crate::messages::Notice;

/// What to do once the user agrees to discard unsaved recipe edits.
pub(super) enum Pending {
    Load(Box<Entry>),
    New,
    /// A built-in starter picked from the goals gallery, by name.
    Starter(String),
    /// Leave recipe text with an error: for the other page, or for good.
    Mode(i32),
    Close,
    /// Save over a recipe file that another program changed.
    Overwrite(PathBuf),
}

impl Ctx {
    pub(super) fn discard_guard(&self, action: Pending) {
        self.apply_text();
        let (unsaved, bad_text) = {
            let st = self.st.borrow();
            // The next start brings the session back, unsaved edits included.
            let lost = !matches!(action, Pending::Close) || !st.keeps_session();
            (lost && st.unsaved(), st.pending_text.is_some())
        };
        if !unsaved && !bad_text {
            return self.perform(action);
        }
        if let Some(ui) = self.ui() {
            let strings = ui.global::<Strings>();
            let text = match action {
                Pending::Mode(_) | Pending::Close if bad_text => strings.invoke_discard_bad_text(),
                _ => strings.invoke_discard_text(),
            };
            self.ask(text, action);
        }
    }

    /// Asks before `action` is carried out.
    fn ask(&self, text: SharedString, action: Pending) {
        let Some(ui) = self.ui() else { return };
        ui.set_confirm_replace(matches!(action, Pending::Overwrite(_)));
        ui.set_confirm_text(text);
        self.st.borrow_mut().pending = Some(action);
    }

    pub(super) fn perform(&self, action: Pending) {
        match action {
            Pending::Load(entry) => self.load_entry(*entry),
            Pending::Overwrite(file) => self.save(file),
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
            Pending::New => self.replace_recipe(Session::open_new),
        }
    }

    /// Opens another recipe in the editor.
    fn replace_recipe(&self, open: impl FnOnce(&mut Session)) {
        {
            let mut st = self.st.borrow_mut();
            open(&mut st);
            st.wb.stop_at = None;
        }
        self.edited(Change::Document);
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

    pub(super) fn load_entry(&self, listed: Entry) {
        // The file as it is now: the list may be older.
        let e = listed.path.clone().map_or_else(|| listed.clone(), library::read);
        match e.loaded {
            // A built-in starter opens as an unsaved copy that can be edited at
            // once; a recipe file stays tied to its file. Either way the text is
            // kept, so comments survive a save.
            Ok(loaded) => self.replace_recipe(|s| s.open(loaded.recipe, Some((e.text, e.path)), -1)),
            Err(why) => {
                self.reload_library();
                self.refresh_recipe();
                if let Some(ui) = self.ui() {
                    let text = ui
                        .global::<Strings>()
                        .invoke_recipe_unreadable(listed.name().into(), Notice::from(&why).text().into());
                    self.toast(text);
                }
            }
        }
    }

    /// Takes over text typed just before a save. Says so, and gives false,
    /// when it is no recipe.
    pub(super) fn ready_to_save(&self) -> bool {
        self.apply_text();
        let ready = self.st.borrow().pending_text.is_none();
        if let Some(ui) = self.ui().filter(|_| !ready) {
            self.toast(ui.global::<Strings>().invoke_bad_text_not_saved());
        }
        ready
    }

    /// Saves the recipe to the file it is from. Asks first when another
    /// program changed the file.
    pub(super) fn save_to_source(&self, file: PathBuf) {
        let changed = self.st.borrow().changed_on_disk();
        match self.ui() {
            Some(ui) if changed => {
                let name = file_name(&file);
                self.ask(ui.global::<Strings>().invoke_changed_outside(name.into()), Pending::Overwrite(file));
            }
            _ => self.save(file),
        }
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
                    history.states_mut().for_each(|state| state.share_file(session));
                }
                self.reload_library();
                self.refresh_recipe();
                self.save_workspace();
            }
            Err(e) => self.not_saved(&file_name(&path), &e),
        }
    }

    /// Says why the recipe or the preset `name` was not saved.
    pub(super) fn not_saved(&self, name: &str, error: &RecipeError) {
        if let Some(ui) = self.ui() {
            let why = Notice::from(error).text();
            self.toast(ui.global::<Strings>().invoke_not_saved(name.into(), why.into()));
        }
    }
}
