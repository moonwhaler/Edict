//! Groups of steps: named blocks that fold, switch and move as one.

use super::*;
use crate::GroupAction;

impl Ctx {
    /// Asks for a group name (new group, or renaming one).
    fn ask_group_name(&self, prompt: Prompt, current: &str) {
        let Some(ui) = self.ui() else { return };
        self.st.borrow_mut().prompt = Some(prompt);
        ui.set_prompt_value(current.into());
        ui.set_prompt_title(ui.global::<Strings>().invoke_group_prompt());
    }

    /// The answer to `ask_group_name`. True when `prompt` was a group prompt.
    pub(super) fn group_named(&self, prompt: &Prompt, name: &str) -> bool {
        let name = name.trim();
        match prompt {
            Prompt::NewGroup(i) => {
                recipe_edit::set_group(&mut self.st.borrow_mut().recipe, *i, Some(name));
            }
            Prompt::RenameGroup(i) => {
                let mut st = self.st.borrow_mut();
                let old = st.recipe.steps.get(*i).and_then(|s| s.group()).map(str::to_owned);
                for at in recipe_edit::block(&st.recipe, *i) {
                    recipe_edit::set_group(&mut st.recipe, at, Some(name));
                }
                // A folded group stays folded under its new name.
                if let Some(old) = old
                    && st.collapsed.remove(&old)
                {
                    st.collapsed.insert(name.to_owned());
                }
            }
            _ => return false,
        }
        self.edited(Change::Recipe);
        true
    }

    pub(super) fn group_toggled(&self, index: usize, on: bool) {
        {
            let mut st = self.st.borrow_mut();
            for at in recipe_edit::block(&st.recipe, index) {
                recipe_edit::set_enabled(&mut st.recipe, at, on);
            }
        }
        self.edited(Change::Recipe);
    }

    pub(super) fn group_action(&self, index: usize, what: GroupAction) {
        let Some(ui) = self.ui() else { return };
        let (len, group) = {
            let st = self.st.borrow();
            (st.recipe.steps.len(), st.recipe.steps.get(index).and_then(|s| s.group()).map(str::to_owned))
        };
        if index >= len {
            return;
        }
        match (what, group) {
            // Folding is a matter of view: no undo step, the recipe is the same.
            (GroupAction::Fold, Some(name)) => {
                {
                    let mut st = self.st.borrow_mut();
                    if !st.collapsed.remove(&name) {
                        st.collapsed.insert(name);
                    }
                    // A step hidden by the fold can't stay selected.
                    st.selected_step = -1;
                }
                self.refresh_recipe();
                return;
            }
            (GroupAction::Group, None) => {
                let name = ui.global::<Strings>().invoke_group_default().to_string();
                self.ask_group_name(Prompt::NewGroup(index), &name);
                return;
            }
            (GroupAction::Rename, Some(name)) => {
                self.ask_group_name(Prompt::RenameGroup(index), &name);
                return;
            }
            (GroupAction::Join, None) => {
                let mut st = self.st.borrow_mut();
                let above = index.checked_sub(1).and_then(|p| st.recipe.steps[p].group()).map(str::to_owned);
                recipe_edit::set_group(&mut st.recipe, index, above.as_deref());
            }
            (GroupAction::Leave, Some(_)) => {
                // The step moves behind its group, so the group stays whole.
                let mut st = self.st.borrow_mut();
                let end = recipe_edit::block(&st.recipe, index).end;
                recipe_edit::set_group(&mut st.recipe, index, None);
                let to = recipe_edit::move_to(&mut st.recipe.steps, index, end).unwrap_or(index);
                st.selected_step = to as i32;
                st.wb.stop_at = None;
            }
            (GroupAction::Up | GroupAction::Down, Some(_)) => {
                let mut st = self.st.borrow_mut();
                let start =
                    recipe_edit::move_block(&mut st.recipe, index, if what == GroupAction::Up { -1 } else { 1 });
                st.selected_step = if st.selected_step >= 0 { start as i32 } else { -1 };
                st.wb.stop_at = None;
            }
            (GroupAction::Duplicate, Some(name)) => {
                let mut st = self.st.borrow_mut();
                let block = recipe_edit::block(&st.recipe, index);
                let copy: Vec<_> = st.recipe.steps[block.clone()].to_vec();
                let count = copy.len();
                st.recipe.steps.splice(block.end..block.end, copy);
                // A name of its own, or it would simply extend the original.
                let new_name = ui.global::<Strings>().invoke_group_copy(name.into()).to_string();
                for at in block.end..block.end + count {
                    recipe_edit::set_group(&mut st.recipe, at, Some(&new_name));
                }
                st.wb.stop_at = None;
            }
            (GroupAction::Ungroup, Some(_)) => {
                let mut st = self.st.borrow_mut();
                for at in recipe_edit::block(&st.recipe, index) {
                    recipe_edit::set_group(&mut st.recipe, at, None);
                }
            }
            (GroupAction::Delete, Some(_)) => {
                let mut st = self.st.borrow_mut();
                let block = recipe_edit::block(&st.recipe, index);
                st.recipe.steps.drain(block);
                st.selected_step = -1;
                st.wb.stop_at = None;
            }
            // Not offered for a step like this one.
            (GroupAction::Group | GroupAction::Join, Some(_)) => return,
            (
                GroupAction::Fold
                | GroupAction::Rename
                | GroupAction::Up
                | GroupAction::Down
                | GroupAction::Duplicate
                | GroupAction::Ungroup
                | GroupAction::Delete
                | GroupAction::Leave,
                None,
            ) => return,
        }
        self.edited(Change::Recipe);
    }
}
