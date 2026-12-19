//! The command palette: what it lists for the typed text, and what
//! choosing an entry does.

use super::*;

const ACTIONS: &[&str] = &[
    "add_files",
    "add_folder",
    "by_example",
    "rename",
    "undo",
    "redo",
    "problems",
    "details",
    "mode_rename",
    "mode_inspect",
    "new_recipe",
    "save_recipe",
    "save_recipe_as",
    "clear_files",
    "history",
    "settings",
];

/// Entries shown at most.
const SHOWN: usize = 9;

impl Ctx {
    /// Every entry, in the order shown for an empty search: commands,
    /// steps to add, goals, saved recipes.
    fn palette_all(&self, ui: &AppWindow) -> Vec<(crate::PaletteItem, String)> {
        let s = ui.global::<Strings>();
        let item = |id: String, title: SharedString, group: &str| crate::PaletteItem {
            id: id.into(),
            title,
            group: group.into(),
        };
        let mut out: Vec<(crate::PaletteItem, String)> = ACTIONS
            .iter()
            .map(|a| (item(format!("act:{a}"), s.invoke_palette_action((*a).into()), "action"), String::new()))
            .collect();
        for (_, kind) in recipe_edit::LIBRARY {
            let title = s.invoke_step_title((*kind).into());
            // Steps are also found by what they do ("counter", "underscore").
            let words = format!("{} {}", s.invoke_step_hint((*kind).into()), recipe_edit::keywords(kind));
            out.push((item(format!("step:{kind}"), s.invoke_palette_add_step(title), "step"), words));
        }
        for (name, _) in crate::goals::GALLERY {
            let title = s.invoke_goal_title((*name).into());
            out.push((item(format!("goal:{name}"), s.invoke_palette_goal(title), "goal"), String::new()));
        }
        for (i, e) in self.st.borrow().library.iter().enumerate().filter(|(_, e)| !e.id.starts_with("starter:")) {
            out.push((item(format!("recipe:{i}"), s.invoke_palette_recipe(e.name().into()), "recipe"), String::new()));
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

    pub(super) fn palette_run(&self, id: &str) {
        let Some(ui) = self.ui() else { return };
        ui.global::<Palette>().set_open(false);
        let Some((group, what)) = id.split_once(':') else { return };
        match (group, what) {
            ("step", kind) => ui.global::<Library>().invoke_add_step(kind.into()),
            ("goal", name) => ui.global::<Goals>().invoke_picked(name.into()),
            ("recipe", i) => {
                if let Ok(i) = i.parse::<i32>() {
                    ui.global::<CurrentRecipe>().invoke_open(i);
                }
            }
            ("act", "add_files") => ui.global::<Files>().invoke_add_files(),
            ("act", "by_example") => {
                self.example_reset();
                ui.global::<Example>().set_open(true);
            }
            ("act", "add_folder") => ui.global::<Files>().invoke_add_folder(),
            ("act", "clear_files") => ui.global::<Files>().invoke_clear(),
            ("act", "rename") => {
                if ui.get_can_rename() {
                    ui.invoke_rename();
                }
            }
            ("act", "undo") => ui.invoke_undo_edit(),
            ("act", "redo") => ui.invoke_redo_edit(),
            ("act", "problems") => {
                ui.global::<Problems>().set_open(true);
                ui.global::<Problems>().invoke_opened();
            }
            ("act", "details") => {
                ui.global::<Details>().set_open(true);
                ui.global::<Details>().invoke_opened();
            }
            ("act", "history") => ui.invoke_open_history(),
            ("act", "settings") => ui.invoke_open_settings(),
            ("act", mode @ ("mode_rename" | "mode_inspect")) => {
                let m = i32::from(mode == "mode_inspect");
                ui.set_mode(m);
                ui.invoke_mode_changed(m);
            }
            ("act", "new_recipe") => ui.global::<CurrentRecipe>().invoke_new(),
            ("act", "save_recipe") => ui.global::<CurrentRecipe>().invoke_save(),
            ("act", "save_recipe_as") => ui.global::<CurrentRecipe>().invoke_save_as(),
            _ => {}
        }
    }
}
