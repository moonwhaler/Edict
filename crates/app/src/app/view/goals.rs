//! Starters for an empty recipe, and patterns spotted in the names (`Goals`).

use slint::{ComponentHandle, Model, SharedString};

use super::list;
use crate::app::Ctx;
use crate::{Choice, GoalCard, Goals, Strings, recipe_edit};

impl Ctx {
    /// Offers the starters that fit the loaded files while the recipe is
    /// still empty (and the offer wasn't closed).
    pub(in crate::app) fn refresh_goals(&self) {
        let Some(ui) = self.ui() else { return };
        let goals = ui.global::<Goals>();
        let st = self.st.borrow();
        let latest = self.model.latest();
        let paths = || latest.iter().flat_map(|p| p.plan.rows.iter().map(|r| r.source.as_path()));
        let starting = st.recipe.steps.is_empty() && !st.goals_dismissed;
        let found = starting.then(|| crate::goals::mostly(paths())).flatten();
        let (title, cards) = match found {
            Some((kind, n, total)) => {
                let cards: Vec<GoalCard> = kind
                    .starters(paths())
                    .iter()
                    .filter_map(|s| crate::goals::GALLERY.iter().find(|(id, _)| id == s))
                    .map(|(id, k)| GoalCard { id: (*id).into(), kind: (*k).into() })
                    .collect();
                (ui.global::<Strings>().invoke_mostly(kind.id().into(), n as i32, total as i32), cards)
            }
            None => (SharedString::new(), Vec::new()),
        };
        // Patterns in the names, unless the recipe already deals with them.
        let hints: Vec<crate::NameHint> = if st.hints_dismissed {
            Vec::new()
        } else {
            crate::goals::hints(paths().take(20_000))
                .into_iter()
                .filter(|(h, _)| !st.recipe.steps.iter().any(|s| h.is_settled_by(recipe_edit::kind_of(s))))
                .take(3)
                .map(|(h, n)| crate::NameHint { id: h.id().into(), count: n as i32 })
                .collect()
        };
        let strings = ui.global::<Strings>();
        let starters = cards.iter().map(|g| Choice {
            text: strings.invoke_goal_title(g.id.clone()),
            icon: strings.invoke_goal_icon(g.id.clone(), g.kind.clone()),
        });
        let remedies = hints.iter().map(|h| Choice {
            text: strings.invoke_hint_label(h.id.clone(), h.count),
            icon: strings.invoke_step_icon("clean".into()),
        });
        let ideas: Vec<Choice> = starters.chain(remedies).collect();
        // The same ideas stay as they are: one of them may have the focus.
        if !goals.get_ideas().iter().map(|c| c.text).eq(ideas.iter().map(|c| c.text.clone())) {
            goals.set_ideas(list(ideas));
        }
        goals.set_starting(starting);
        if hints.len() != goals.get_hints().row_count() || goals.get_hints().iter().zip(&hints).any(|(a, b)| a != *b) {
            goals.set_hints(list(hints));
        }
        goals.set_fitting_title(title);
        if goals.get_fitting().row_count() != cards.len() || !cards.is_empty() {
            goals.set_fitting(list(cards));
        }
    }
}
