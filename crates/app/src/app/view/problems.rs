//! The problems grouped by cause, each with its fixes (`Problems`).

use std::rc::Rc;

use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use super::list;
use crate::app::Ctx;
use crate::{FixOffer, ProblemGroup, Problems, Strings, recipe_edit};

impl Ctx {
    /// Groups the preview's problems by cause and lists the fixes for each.
    pub(in crate::app) fn refresh_problems(&self) {
        use edict_engine::resolve::{self, Cause};
        let Some(ui) = self.ui() else { return };
        let strings = ui.global::<Strings>();
        let mut st = self.st.borrow_mut();
        let preview = self.model.latest();
        let mut shown = Vec::new();
        let mut kept = Vec::new();
        let mut offers = Vec::new();
        for g in preview.as_ref().map(|p| resolve::groups(&p.plan)).unwrap_or_default() {
            let Some(p) = preview.as_ref() else { break };
            // Files left out of the rename have nothing to fix.
            let rows: Vec<usize> =
                g.rows.into_iter().filter(|&i| !p.excluded.get(i).copied().unwrap_or(false)).collect();
            if rows.is_empty() {
                continue;
            }
            let (cause, arg) = match &g.cause {
                Cause::Clash => ("clash", String::new()),
                Cause::UnsafeName => ("unsafe", String::new()),
                Cause::NameTooLong => ("long", String::new()),
                Cause::PathTooLong => ("path", String::new()),
                Cause::Missing { token, step } => {
                    let info =
                        step.and_then(|s| st.recipe.steps.get(s)).is_some_and(|s| recipe_edit::kind_of(s) == "info");
                    let name = if info {
                        strings.invoke_choice_label_for("field".into(), token.as_str().into()).to_string()
                    } else {
                        token.clone()
                    };
                    ("missing", name)
                }
                Cause::EmptyName => ("empty", String::new()),
                Cause::Folder => ("folder", String::new()),
                Cause::NotEnoughSpace => ("space", String::new()),
                Cause::Gone => ("gone", String::new()),
                Cause::Step { message, .. } => ("step", message.clone()),
                Cause::Group => ("group", String::new()),
                Cause::Other => ("other", String::new()),
            };
            let apart = if g.cause == Cause::Clash { st.apart.clone() } else { None };
            let apart_label =
                apart.as_ref().map(|(token, _)| strings.invoke_token_label(token.as_str().into())).unwrap_or_default();
            let fixes = crate::fixes::offers(&g.cause, &st.recipe, st.checks.portable, st.checks.policy, apart);
            shown.push(ProblemGroup {
                cause: cause.into(),
                arg: arg.into(),
                count: rows.len() as i32,
                fixes: {
                    // Counts start unknown (-1); trials fill them in.
                    let model = Rc::new(VecModel::from(
                        fixes
                            .iter()
                            .map(|f| FixOffer {
                                id: f.id().into(),
                                arg: if f.id() == "tell_apart" { apart_label.clone() } else { SharedString::new() },
                                solved: -1,
                                fresh: 0,
                            })
                            .collect::<Vec<_>>(),
                    ));
                    offers.push(model.clone());
                    ModelRc::from(model)
                },
            });
            kept.push((rows.iter().map(|&i| p.plan.rows[i].source.clone()).collect(), fixes));
        }
        st.problem_groups = kept;
        st.trials.offers = offers;
        drop(st);
        let problems = ui.global::<Problems>();
        let notes: Vec<crate::CoverageNote> = preview
            .as_ref()
            .map(|p| {
                p.coverage
                    .iter()
                    .map(|(token, have, total)| crate::CoverageNote {
                        token: token.as_str().into(),
                        have: *have as i32,
                        total: *total as i32,
                    })
                    .collect()
            })
            .unwrap_or_default();
        if !notes.is_empty() || problems.get_notes().row_count() > 0 {
            problems.set_notes(list(notes));
        }
        if shown.is_empty() && problems.get_groups().row_count() == 0 {
            return;
        }
        problems.set_groups(list(shown));
        if problems.get_open() {
            self.start_trials();
        }
    }
}
