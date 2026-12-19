//! Starters for an empty recipe, and patterns spotted in the names (`Goals`).

use slint::{ComponentHandle, Model, SharedString};

use super::list;
use crate::app::Ctx;
use crate::{GoalCard, Goals, Strings, recipe_edit};

impl Ctx {
    /// Offers the starters that fit the loaded files while the recipe is
    /// still empty (and the offer wasn't closed).
    pub(in crate::app) fn refresh_goals(&self) {
        let Some(ui) = self.ui() else { return };
        let goals = ui.global::<Goals>();
        let st = self.st.borrow();
        let found = (st.recipe.steps.is_empty() && !st.goals_dismissed)
            .then(|| self.model.latest())
            .flatten()
            .and_then(|p| crate::goals::mostly(p.plan.rows.iter().map(|r| r.source.as_path())));
        let (title, cards) = match found {
            Some((kind, n, total)) => {
                let cards: Vec<GoalCard> = kind
                    .starters()
                    .iter()
                    .filter_map(|s| crate::goals::GALLERY.iter().find(|(id, _)| id == s))
                    .map(|(id, k)| GoalCard { id: (*id).into(), kind: (*k).into() })
                    .collect();
                (ui.global::<Strings>().invoke_mostly(kind.id().into(), n as i32, total as i32), cards)
            }
            None => (SharedString::new(), Vec::new()),
        };
        // Patterns in the names, unless the recipe already deals with them.
        let hints: Vec<crate::NameHint> = if st.goals_dismissed {
            Vec::new()
        } else {
            self.model
                .latest()
                .map(|p| crate::goals::hints(p.plan.rows.iter().take(20_000).map(|r| r.source.as_path())))
                .unwrap_or_default()
                .into_iter()
                .filter(|(h, _)| !st.recipe.steps.iter().any(|s| recipe_edit::kind_of(s) == h.step_kind()))
                .take(3)
                .map(|(h, n)| crate::NameHint { id: h.id().into(), count: n as i32 })
                .collect()
        };
        if hints.len() != goals.get_hints().row_count() || goals.get_hints().iter().zip(&hints).any(|(a, b)| a != *b) {
            goals.set_hints(list(hints));
        }
        goals.set_fitting_title(title);
        if goals.get_fitting().row_count() != cards.len() || !cards.is_empty() {
            goals.set_fitting(list(cards));
        }
    }
}
