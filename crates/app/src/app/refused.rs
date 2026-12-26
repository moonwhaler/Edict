//! Settings typed in a way the recipe can't take ("1x" for a number). The
//! field keeps the text and says what is wrong with it, and nothing is renamed
//! until it is corrected.

use std::collections::BTreeMap;

use slint::SharedString;

use super::Strings;
use crate::messages::Notice;
use crate::recipe_edit::FieldView;

/// Where a setting is: its step, or -1 for the recipe's own, and its key.
pub(super) type Place = (i32, String);

struct Entry {
    typed: String,
    why: Notice,
}

#[derive(Default)]
pub(super) struct Refused(BTreeMap<Place, Entry>);

impl Refused {
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn insert(&mut self, place: Place, typed: String, why: Notice) {
        self.0.insert(place, Entry { typed, why });
    }

    /// The setting has a value again. Returns whether it was refused before.
    pub(super) fn remove(&mut self, place: &Place) -> bool {
        self.0.remove(place).is_some()
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }

    /// Puts what was typed, and why it is refused, into the fields of `step`.
    pub(super) fn show_in(&self, step: i32, fields: &mut [FieldView]) {
        for ((_, key), entry) in self.0.iter().filter(|((at, _), _)| *at == step) {
            if let Some(field) = fields.iter_mut().find(|f| f.key == key) {
                field.value.clone_from(&entry.typed);
                field.errors = vec![entry.why.clone()];
            }
        }
    }

    /// One line for each: "Start at: Enter a whole number."
    pub(super) fn lines(&self, strings: &Strings) -> impl Iterator<Item = SharedString> {
        self.0
            .iter()
            .map(|((_, key), entry)| format!("{}: {}", strings.invoke_field_label(key.into()), entry.why.text()).into())
    }
}
