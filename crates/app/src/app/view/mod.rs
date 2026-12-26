//! From the state to the window: each module fills the globals of one part.

mod conditions;
mod forms;
mod goals;
mod inspect;
mod issues;
mod problems;
mod recipe;
mod values;

pub(super) use conditions::cond_tokens;
#[cfg(test)]
pub(super) use forms::result_line;
pub(super) use issues::issue_line;
pub(super) use recipe::{show_library, shown_name};
pub(super) use values::{item_at, token_chips};

use std::path::Path;

use slint::{Model, ModelRc, VecModel};

use super::Ctx;

/// A list for the UI.
pub(super) fn list<T: Clone + 'static>(items: impl IntoIterator<Item = T>) -> ModelRc<T> {
    ModelRc::new(items.into_iter().collect::<VecModel<T>>())
}

/// The last part of `p`; empty when it has none.
pub(super) fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The folders and the file name of a trace name ("folders/file").
fn split_folder(name: &str) -> (String, String) {
    let (folder, file) = name.rsplit_once('/').unwrap_or(("", name));
    (folder.to_owned(), file.to_owned())
}

/// Shows `rows` through `current`. While the list keeps its shape, its rows
/// are updated in place and `None` is returned; the UI then keeps the
/// elements it has, so a field being typed in keeps the keyboard focus.
/// Otherwise the new model to set is returned.
fn sync<T: Clone + PartialEq + Keep + 'static>(
    current: &ModelRc<T>,
    rows: Vec<T>,
    same_shape: impl Fn(&T, &T) -> bool,
) -> Option<ModelRc<T>> {
    let model = current.as_any().downcast_ref::<VecModel<T>>();
    match model {
        Some(model) if model.row_count() == rows.len() && model.iter().zip(&rows).all(|(a, b)| same_shape(&a, b)) => {
            for (i, mut row) in rows.into_iter().enumerate() {
                if let Some(old) = model.row_data(i) {
                    row.keep(&old);
                }
                if model.row_data(i).as_ref() != Some(&row) {
                    model.set_row_data(i, row);
                }
            }
            None
        }
        _ => Some(ModelRc::new(VecModel::from(rows))),
    }
}

/// Lists nested in a row are kept too (updated in place), so typing inside
/// them keeps the focus as well.
trait Keep {
    fn keep(&mut self, _old: &Self) {}
}

/// Keeps `old`'s list (updated in place) when `new` has the same shape.
fn keep_rows<T: Clone + PartialEq + Keep + 'static>(
    new: &mut ModelRc<T>,
    old: &ModelRc<T>,
    same: impl Fn(&T, &T) -> bool,
) {
    if sync(old, new.iter().collect(), same).is_none() {
        *new = old.clone();
    }
}

impl Ctx {
    /// Shows the recipe: its steps, its settings and what they do.
    pub(super) fn refresh_recipe(&self) {
        let Some(ui) = self.ui() else { return };
        {
            let st = self.st.borrow();
            conditions::show_tokens(&ui, &st.recipe);
            recipe::show(&ui, &st);
            forms::show_step(&ui, &st);
            forms::show_options(&ui, &st);
            inspect::show_text(&ui, &st);
        }
        self.refresh_goals();
        self.refresh_cond_notes();
        self.refresh_result();
        self.refresh_workbench();
    }
}
