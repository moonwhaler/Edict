//! Where the insert step puts its text, as one menu. Two of its entries count
//! characters: they edit the engine's `index`, whose sign is the direction, so
//! the number shown is always positive.

use super::Edit;
use super::form::{FieldView, place_in};
use crate::messages::{Code, Notice};

const AFTER_CHARACTER: &str = "after_character";
const FROM_END: &str = "from_end";
const MENU: [&str; 6] = ["start", "end", AFTER_CHARACTER, FROM_END, "after_text", "before_text"];

/// The settings edited here instead of one by one.
pub(super) const KEYS: [&str; 2] = ["position", "index"];

fn index_of(step: &toml::Table) -> Option<i64> {
    step.get("index").and_then(toml::Value::as_integer)
}

/// Turns the fields of the insert step `step` into the menu, and the number or
/// the text that belongs to the chosen entry.
pub(super) fn show(fields: &mut [FieldView], step: &toml::Table) {
    let index = index_of(step);
    for field in fields {
        match field.key {
            "position" => {
                if let Some(i) = index {
                    field.value = if i < 0 { FROM_END } else { AFTER_CHARACTER }.into();
                }
                field.choices = MENU.to_vec();
                field.current = place_in(&MENU, &field.value);
            }
            "index" => {
                field.value = index.map(|i| i.unsigned_abs().to_string()).unwrap_or_default();
                field.hidden = index.is_none();
            }
            "anchor" => field.hidden |= index.is_some(),
            _ => {}
        }
    }
}

/// Applies an edit of one of the `KEYS` to the insert step `step`.
pub(super) fn apply(step: &mut toml::Table, key: &str, edit: Edit) -> Result<(), Notice> {
    let old = index_of(step);
    let index = match (key, edit) {
        ("position", Edit::Choice(i)) => {
            let place = *MENU.get(i).ok_or(Code::NotAccepted)?;
            step.remove("position");
            match place {
                AFTER_CHARACTER => Some(old.map_or(1, i64::saturating_abs)),
                FROM_END => Some(old.map_or(-1, |i| -i.saturating_abs().max(1))),
                _ => {
                    step.insert("position".into(), place.into());
                    None
                }
            }
        }
        ("index", Edit::Text(typed)) => {
            let number: i64 = typed.trim().parse().map_err(|_| Code::WholeNumber)?;
            let from_end = old.is_some_and(|i| i < 0);
            let least = i64::from(from_end);
            if number < least {
                return Err(Notice::new(Code::AtLeast, [&least.to_string()]));
            }
            Some(if from_end { -number } else { number })
        }
        _ => return Err(Code::NotAccepted.into()),
    };
    match index {
        Some(i) => step.insert("index".into(), i.into()),
        None => step.remove("index"),
    };
    Ok(())
}

#[cfg(test)]
mod tests {
    use edict_engine::recipe::Recipe;
    use edict_engine::steps::step_type;

    use super::super::tests::recipe;
    use super::super::{apply, fields};
    use super::*;

    fn insert(settings: &str) -> Recipe {
        recipe(&format!("[[step]]\ntype = \"insert\"\ntext = \"-\"\n{settings}"))
    }

    fn pick(r: &mut Recipe, place: &str) {
        let entry = MENU.iter().position(|p| *p == place).unwrap();
        apply(r, 0, "position", Edit::Choice(entry)).unwrap();
    }

    /// The chosen entry, with the number or text shown next to it.
    fn shown(r: &Recipe) -> Vec<String> {
        let fields = fields(r, 0).into_iter().filter(|f| ["position", "index", "anchor"].contains(&f.key) && !f.hidden);
        fields.map(|f| if f.key == "position" { f.choices[f.current].to_owned() } else { f.value }).collect()
    }

    fn index(r: &Recipe) -> Option<i64> {
        index_of(&super::super::table(&r.steps[0]))
    }

    #[test]
    fn the_menu_has_every_position_of_the_engine() {
        let position = step_type("insert").unwrap().fields.iter().find(|f| f.key == "position").unwrap();
        assert!(position.choices.iter().all(|p| MENU.contains(p)));
    }

    #[test]
    fn a_recipe_shows_its_place_with_a_positive_number() {
        for (settings, expected) in [
            ("", vec!["end"]),
            ("position = \"start\"", vec!["start"]),
            ("index = 0", vec!["after_character", "0"]),
            ("position = \"start\"\nindex = 3", vec!["after_character", "3"]),
            ("index = -2", vec!["from_end", "2"]),
            ("position = \"after_text\"\nanchor = \"IMG\"", vec!["after_text", "IMG"]),
            ("position = \"after_text\"\nanchor = \"IMG\"\nindex = 3", vec!["after_character", "3"]),
        ] {
            assert_eq!(shown(&insert(settings)), expected, "{settings}");
        }
    }

    #[test]
    fn switching_the_way_of_counting_keeps_the_number() {
        let mut r = insert("");
        pick(&mut r, AFTER_CHARACTER);
        assert_eq!(index(&r), Some(1));
        apply(&mut r, 0, "index", Edit::Text("4".into())).unwrap();
        pick(&mut r, FROM_END);
        assert_eq!((index(&r), shown(&r)), (Some(-4), vec!["from_end".into(), "4".into()]));
        pick(&mut r, AFTER_CHARACTER);
        assert_eq!(index(&r), Some(4));
        apply(&mut r, 0, "index", Edit::Text("0".into())).unwrap();
        pick(&mut r, FROM_END);
        assert_eq!(index(&r), Some(-1), "there is no character 0 from the end");
        pick(&mut r, "start");
        assert_eq!((index(&r), shown(&r)), (None, vec!["start".to_owned()]));
        pick(&mut r, FROM_END);
        assert_eq!(index(&r), Some(-1));
    }

    #[test]
    fn a_counted_place_leaves_no_other_place_in_the_recipe() {
        let mut r = insert("position = \"after_text\"\nanchor = \"IMG\"");
        pick(&mut r, AFTER_CHARACTER);
        let text = edict_engine::recipe::save("", &r).unwrap();
        assert!(text.contains("index = 1") && !text.contains("position"), "{text}");
        pick(&mut r, "before_text");
        assert_eq!(shown(&r), ["before_text", "IMG"], "the text is still there");
    }

    #[test]
    fn numbers_that_are_no_place_are_refused() {
        let mut r = insert("index = 3");
        let refused = |r: &mut Recipe, typed: &str| apply(r, 0, "index", Edit::Text(typed.into())).unwrap_err();
        assert_eq!(refused(&mut r, "-1"), Notice::new(Code::AtLeast, ["0"]));
        assert_eq!(refused(&mut r, ""), Code::WholeNumber.into());
        assert_eq!(refused(&mut r, "1x"), Code::WholeNumber.into());
        assert_eq!(index(&r), Some(3));
        pick(&mut r, FROM_END);
        assert_eq!(refused(&mut r, "0"), Notice::new(Code::AtLeast, ["1"]));
        assert_eq!(index(&r), Some(-3));
    }
}
