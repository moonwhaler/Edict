//! The recipe itself, and the saved ones and presets around it
//! (`CurrentRecipe`, `Library`).

use edict_engine::steps::StepConfig;
use slint::{ComponentHandle, SharedString};

use super::{Keep, list, sync};
use crate::app::State;
use crate::messages::localize;
use crate::{AppWindow, CurrentRecipe, Library, ParamField, StepCard, Strings, recipe_edit};

impl Keep for StepCard {}

fn card(st: &State, strings: &Strings, i: usize) -> StepCard {
    let step = &st.recipe.steps[i];
    let group = step.group().unwrap_or_default();
    let block = recipe_edit::block(&st.recipe, i);
    let members = &st.recipe.steps[block.clone()];
    let above = i.checked_sub(1).and_then(|p| st.recipe.steps[p].group()).unwrap_or_default();
    StepCard {
        kind: recipe_edit::kind_of(step).into(),
        summary: step.summary(&|k, v| strings.invoke_choice_label_for(k.into(), v.into()).to_string()).into(),
        enabled: step.enabled(),
        group: group.into(),
        head: !group.is_empty() && block.start == i,
        members: members.len() as i32,
        group_on: members.iter().any(StepConfig::enabled),
        // A folded group says what is inside it.
        group_summary: members
            .iter()
            .map(|m| strings.invoke_step_title(recipe_edit::kind_of(m).into()).to_string())
            .collect::<Vec<_>>()
            .join(" · ")
            .into(),
        hidden: !group.is_empty() && st.collapsed.contains(group),
        above: if group.is_empty() { above.into() } else { SharedString::new() },
    }
}

pub(super) fn show(ui: &AppWindow, st: &State) {
    let shown = ui.global::<CurrentRecipe>();
    let strings = ui.global::<Strings>();
    let cards = (0..st.recipe.steps.len()).map(|i| card(st, &strings, i)).collect();
    if let Some(m) = sync(&shown.get_steps(), cards, |a, b| a.kind == b.kind) {
        shown.set_steps(m);
    }
    shown.set_selected(st.selected_step);
    shown.set_params(list(st.recipe.params.iter().map(|p| ParamField {
        id: p.id.clone().into(),
        prompt: p.prompt().into(),
        value: st.param(&p.id).cloned().or_else(|| p.default.clone()).unwrap_or_default().into(),
    })));
    shown.set_issues(list(st.issues().iter().map(|i| {
        let message = localize(&i.message);
        if i.path.is_empty() { message.into() } else { SharedString::from(format!("{}: {message}", i.path)) }
    })));
    shown.set_name(st.recipe.name.clone().into());
    shown.set_dirty(st.dirty());
    show_library(ui, st);
}

/// The saved recipes, which one is open, and the step presets.
pub(in crate::app) fn show_library(ui: &AppWindow, st: &State) {
    let shown = ui.global::<CurrentRecipe>();
    shown.set_saved(list(st.library.iter().map(|e| SharedString::from(e.name()))));
    let current = st.library.iter().position(|e| e.path.is_some() && e.path.as_deref() == st.source());
    shown.set_saved_index(current.map_or(-1, |i| i as i32));
    ui.global::<Library>().set_presets(list(st.presets.iter().map(|p| SharedString::from(p.name.clone()))));
}
