//! The command palette: what it lists for the typed text, and what
//! choosing an entry does.

use super::*;
use crate::{Command, PaletteGroup, PaletteItem};

pub(super) const COMMANDS: &[Command] = &[
    Command::AddFiles,
    Command::AddFolder,
    Command::ByExample,
    Command::Rename,
    Command::Undo,
    Command::Redo,
    Command::Problems,
    Command::Details,
    Command::ModeRename,
    Command::ModeInspect,
    Command::NewRecipe,
    Command::SaveRecipe,
    Command::SaveRecipeAs,
    Command::ClearFiles,
    Command::History,
    Command::Settings,
];

/// Entries shown at most.
const SHOWN: usize = 9;

impl Ctx {
    /// Every entry, in the order shown for an empty search: commands,
    /// steps to add, goals, saved recipes.
    fn palette_all(&self, ui: &AppWindow) -> Vec<(PaletteItem, String)> {
        let s = ui.global::<Strings>();
        let item = |group, id: &str, title| PaletteItem { group, id: id.into(), title, ..Default::default() };
        let mut out: Vec<(PaletteItem, String)> = COMMANDS
            .iter()
            .map(|&command| {
                let title = s.invoke_palette_action(command);
                (PaletteItem { command, ..item(PaletteGroup::Command, "", title) }, String::new())
            })
            .collect();
        for (_, kind) in recipe_edit::LIBRARY {
            let title = s.invoke_step_title((*kind).into());
            // Steps are also found by what they do ("counter", "underscore").
            let words = format!("{} {}", s.invoke_step_hint((*kind).into()), recipe_edit::keywords(kind));
            out.push((item(PaletteGroup::Step, kind, s.invoke_palette_add_step(title)), words));
        }
        for (name, _) in crate::goals::GALLERY {
            let title = s.invoke_goal_title((*name).into());
            out.push((item(PaletteGroup::Goal, name, s.invoke_palette_goal(title)), String::new()));
        }
        for e in self.st.borrow().library.iter().filter(|e| !e.id.starts_with("starter:")) {
            out.push((item(PaletteGroup::Recipe, &e.id, s.invoke_palette_recipe(e.name().into())), String::new()));
        }
        out
    }

    pub(super) fn palette_search(&self, query: &str) {
        let Some(ui) = self.ui() else { return };
        let found = self
            .palette_all(&ui)
            .into_iter()
            .filter(|(item, words)| matches_words(&format!("{} {words}", item.title), query))
            .map(|(item, _)| item)
            .take(SHOWN);
        ui.global::<Palette>().set_results(list(found));
    }

    pub(super) fn palette_run(&self, item: &PaletteItem) {
        let Some(ui) = self.ui() else { return };
        ui.global::<Palette>().set_open(false);
        match item.group {
            PaletteGroup::Command => self.run_command(&ui, item.command),
            PaletteGroup::Step => ui.global::<Library>().invoke_add_step(item.id.clone()),
            PaletteGroup::Goal => ui.global::<Goals>().invoke_picked(item.id.clone()),
            PaletteGroup::Recipe => {
                let index = self.st.borrow().library.iter().position(|e| item.id == e.id.as_str());
                if let Some(i) = index {
                    ui.global::<CurrentRecipe>().invoke_open(i as i32);
                }
            }
        }
    }

    fn run_command(&self, ui: &AppWindow, command: Command) {
        let switch = |mode| {
            ui.set_mode(mode);
            ui.invoke_mode_changed(mode);
        };
        match command {
            Command::AddFiles => ui.global::<Files>().invoke_add_files(),
            Command::AddFolder => ui.global::<Files>().invoke_add_folder(),
            Command::ByExample => {
                self.example_reset();
                ui.global::<Example>().set_open(true);
            }
            Command::Rename => {
                if ui.get_can_rename() {
                    ui.invoke_rename();
                }
            }
            Command::Undo => ui.invoke_undo_edit(),
            Command::Redo => ui.invoke_redo_edit(),
            Command::Problems => {
                ui.global::<Problems>().set_open(true);
                ui.global::<Problems>().invoke_opened();
            }
            Command::Details => {
                ui.global::<Details>().set_open(true);
                ui.global::<Details>().invoke_opened();
            }
            Command::ModeRename => switch(0),
            Command::ModeInspect => switch(1),
            Command::NewRecipe => ui.global::<CurrentRecipe>().invoke_new(),
            Command::SaveRecipe => ui.global::<CurrentRecipe>().invoke_save(),
            Command::SaveRecipeAs => ui.global::<CurrentRecipe>().invoke_save_as(),
            Command::ClearFiles => ui.global::<Files>().invoke_clear(),
            Command::History => ui.invoke_open_history(),
            Command::Settings => ui.invoke_open_settings(),
        }
    }
}
