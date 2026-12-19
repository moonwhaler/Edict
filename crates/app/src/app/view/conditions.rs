//! Conditions as rows of pickers, and what they apply to (`Conditions`).

use std::cell::RefCell;
use std::collections::HashMap;

use edict_engine::recipe::Recipe;
use slint::{ComponentHandle, SharedString};

use super::list;
use crate::app::Ctx;
use crate::{AppWindow, CondRow, Conditions, Strings, TokenChip, cond_edit};

thread_local! {
    /// The selected file's values, as examples in condition rows.
    static HINTS: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
    /// Pieces the recipe's "take apart the name" steps produce ("part.season").
    static PARTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// Remembers the values in `chips` as examples.
pub(super) fn note_hints(chips: &[TokenChip]) {
    HINTS.with(|h| {
        *h.borrow_mut() =
            chips.iter().filter(|c| !c.value.is_empty()).map(|c| (c.name.to_string(), c.value.to_string())).collect();
    });
}

/// The values a condition can test, in picker order: pieces taken out of
/// the name first, then everything a file has.
pub(in crate::app) fn cond_tokens() -> Vec<String> {
    use edict_engine::metadata::Family;
    let mut out = PARTS.with(|p| p.borrow().clone());
    out.extend(
        edict_engine::tokens::TOKENS
            .iter()
            .filter(|t| !matches!(t.family, Family::Hash(_)) && !matches!(t.name, "dir" | "path" | "depth"))
            .map(|t| t.name.to_owned()),
    );
    out
}

/// Offers the values a condition can test, when the recipe's extracted parts
/// are others than the ones offered.
pub(super) fn show_tokens(ui: &AppWindow, recipe: &Recipe) {
    if note_parts(recipe) {
        ui.global::<Conditions>().set_tokens(list(cond_tokens().into_iter().map(SharedString::from)));
    }
}

/// Remembers the recipe's extracted parts; true when they changed.
fn note_parts(recipe: &Recipe) -> bool {
    let mut parts: Vec<String> = Vec::new();
    for step in &recipe.steps {
        if let edict_engine::steps::StepConfig::Extract(e) = step {
            for name in e.parts() {
                let token = format!("part.{name}");
                if !parts.contains(&token) {
                    parts.push(token);
                }
            }
        }
    }
    PARTS.with(|p| {
        let changed = *p.borrow() != parts;
        *p.borrow_mut() = parts;
        changed
    })
}

/// The rows `source` stands for, whether one of them is enough, and whether it
/// can be shown as rows at all.
pub(super) fn cond_rows(source: &str) -> (Vec<CondRow>, bool, bool) {
    let Some(simple) = cond_edit::parse(source) else { return (Vec::new(), false, false) };
    let tokens = cond_tokens();
    let rows = simple
        .rows
        .iter()
        .map(|r| {
            let ops = cond_edit::ops_for(&r.token);
            CondRow {
                token: r.token.as_str().into(),
                token_index: tokens.iter().position(|t| *t == r.token).map_or(-1, |i| i as i32),
                op: r.op.into(),
                op_index: ops.iter().position(|o| *o == r.op).map_or(-1, |i| i as i32),
                value: r.value.as_str().into(),
                ops: list(ops.iter().map(|o| SharedString::from(*o))),
                hint: HINTS.with(|h| h.borrow().get(&r.token).cloned().unwrap_or_default()).into(),
                date: cond_edit::is_date(&r.token),
            }
        })
        .collect();
    (rows, simple.any, true)
}

impl Ctx {
    /// "Applies to 37 of 412 files" for the selected step's condition and
    /// for the recipe's file filter.
    pub(in crate::app) fn refresh_cond_notes(&self) {
        let Some(ui) = self.ui() else { return };
        let strings = ui.global::<Strings>();
        let conditions = ui.global::<Conditions>();
        let st = self.st.borrow();
        let preview = self.model.latest();
        let step = preview.as_ref().filter(|p| p.evaluated > 0).and_then(|p| {
            let left_out = *p.skipped.get(usize::try_from(st.selected_step).ok()?)?;
            Some(strings.invoke_applies_to((p.evaluated - left_out.min(p.evaluated)) as i32, p.evaluated as i32))
        });
        conditions.set_step_note(step.unwrap_or_default());
        let filter = preview
            .as_ref()
            .filter(|p| p.evaluated + p.when_dropped > 0)
            .map(|p| strings.invoke_applies_to(p.evaluated as i32, (p.evaluated + p.when_dropped) as i32));
        conditions.set_filter_note(filter.unwrap_or_default());
    }
}
