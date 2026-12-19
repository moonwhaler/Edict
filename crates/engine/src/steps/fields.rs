//! What the settings of the step types look like, for editors. Each step lists
//! its own settings in `FIELDS`; [`STEP_TYPES`](super::STEP_TYPES) holds them all.

use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::StepConfig;

/// What a setting takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    Text,
    /// Text with `{values}`.
    Template,
    Condition,
    /// A strftime pattern.
    DateFormat,
    Switch,
    /// A whole number from `min` to `max`.
    Number {
        min: i64,
        max: i64,
    },
    /// A whole number other than 0.
    NonZero,
    /// One of the field's `choices`.
    Choice,
    /// Any number of the field's `choices`.
    List,
    /// Pairs of texts.
    Map,
}

/// One setting of a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Field {
    pub key: &'static str,
    pub kind: FieldKind,
    /// All values of a choice or list. For the other kinds, values worth
    /// offering; some are words the kind itself does not include, such as
    /// `"auto"` for a number. Numbers are written as digits.
    pub choices: &'static [&'static str],
    /// A step without this setting does not load.
    pub required: bool,
    /// The setting only matters while each of these other settings has one
    /// of the values.
    pub only_if: &'static [(&'static str, &'static [&'static str])],
}

impl Field {
    pub(super) const fn new(key: &'static str, kind: FieldKind) -> Self {
        Self { key, kind, choices: &[], required: false, only_if: &[] }
    }

    pub(super) const fn choice(key: &'static str, choices: &'static [&'static str]) -> Self {
        Self::new(key, FieldKind::Choice).offers(choices)
    }

    pub(super) const fn offers(self, choices: &'static [&'static str]) -> Self {
        Self { choices, ..self }
    }

    pub(super) const fn required(self) -> Self {
        Self { required: true, ..self }
    }

    pub(super) const fn only_if(self, only_if: &'static [(&'static str, &'static [&'static str])]) -> Self {
        Self { only_if, ..self }
    }

    /// Whether the setting matters in `step`, a step with all its settings.
    pub fn matters(&self, step: &toml::Table) -> bool {
        self.only_if
            .iter()
            .all(|(key, values)| step.get(*key).and_then(toml::Value::as_str).is_some_and(|v| values.contains(&v)))
    }
}

/// The settings every step type has besides its own.
pub const COMMON_FIELDS: &[Field] = &[
    Field::new("enabled", FieldKind::Switch),
    Field::new("when", FieldKind::Condition),
    Field::new("group", FieldKind::Text),
];

/// A step type and its own settings, in the order an editor shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepType {
    /// The `type` in a recipe.
    pub name: &'static str,
    pub fields: &'static [Field],
}

impl StepType {
    /// A step with the default of every setting. A required setting has
    /// none: it starts empty or with its first choice.
    pub fn new_step(&self) -> StepConfig {
        let required = self.fields.iter().filter(|f| f.required);
        let mut table: toml::Table =
            required.map(|f| (f.key.to_owned(), f.choices.first().copied().unwrap_or_default().into())).collect();
        table.insert("type".into(), self.name.into());
        StepConfig::deserialize(table).expect("the other settings have defaults")
    }

    /// The default of each setting that has one.
    pub fn defaults(&self) -> toml::Table {
        let mut table = toml::Table::try_from(self.new_step()).expect("a step is a table");
        table.retain(|key, _| key != "type" && !self.fields.iter().any(|f| f.required && f.key == key));
        table
    }
}

/// A step without required settings, as it loads when nothing is set.
pub(super) fn unset<T: DeserializeOwned>() -> T {
    toml::Table::new().try_into().expect("every setting has a default")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use toml::Value;

    use super::super::testing::ctx;
    use super::super::{STEP_TYPES, StepConfig, step_type};
    use super::*;

    /// The step with one setting changed.
    fn with(t: &StepType, key: &str, value: impl Into<Value>) -> Result<StepConfig, String> {
        let mut table = toml::Table::try_from(t.new_step()).unwrap();
        table.insert(key.into(), value.into());
        StepConfig::deserialize(table).map_err(|e| e.to_string())
    }

    /// Whether the step takes the value: it loads and its check is content.
    fn takes(t: &StepType, key: &str, value: impl Into<Value>) -> bool {
        with(t, key, value).is_ok_and(|s| s.as_step().unwrap().check(&ctx()).iter().all(|i| i.field != key))
    }

    fn fields() -> impl Iterator<Item = (&'static StepType, &'static Field)> {
        STEP_TYPES.iter().flat_map(|t| t.fields.iter().chain(COMMON_FIELDS).map(move |f| (t, f)))
    }

    #[test]
    fn the_described_settings_are_those_a_step_has() {
        for t in STEP_TYPES {
            // JSON also writes settings without a value.
            let step = serde_json::to_value(with(t, "group", "g").unwrap()).unwrap();
            let keys: Vec<&str> =
                step.as_object().unwrap().keys().map(String::as_str).filter(|k| *k != "type").collect();
            let described: Vec<&str> = t.fields.iter().chain(COMMON_FIELDS).map(|f| f.key).collect();
            assert_eq!(described.len(), keys.len(), "{}: {described:?}, {keys:?}", t.name);
            assert_eq!(BTreeSet::from_iter(described), BTreeSet::from_iter(keys), "{}", t.name);
            assert_eq!(t.new_step().step_type(), step_type(t.name));
        }
    }

    #[test]
    fn required_settings_and_defaults_are_those_of_the_step() {
        for (t, f) in fields() {
            let mut table = toml::Table::try_from(t.new_step()).unwrap();
            table.remove(f.key);
            assert_eq!(StepConfig::deserialize(table).is_err(), f.required, "{}.{}", t.name, f.key);
            let Some(default) = t.defaults().remove(f.key) else { continue };
            let fits = match f.kind {
                FieldKind::Switch => default.is_bool(),
                FieldKind::Number { .. } | FieldKind::NonZero => {
                    default.is_integer() || default.as_str().is_some_and(|d| f.choices.contains(&d))
                }
                FieldKind::List => default.is_array(),
                FieldKind::Map => default.is_table(),
                FieldKind::Choice => default.as_str().is_some_and(|d| f.choices.contains(&d)),
                _ => default.is_str(),
            };
            assert!(fits, "{}.{}: {default}", t.name, f.key);
        }
    }

    #[test]
    fn a_step_takes_each_choice_and_no_other() {
        for (t, f) in fields() {
            let value = |v: &str| match f.kind {
                FieldKind::List => Value::from(vec![v]),
                FieldKind::Number { .. } => v.parse::<i64>().map_or(v.into(), Value::from),
                _ => v.into(),
            };
            for choice in f.choices {
                assert!(takes(t, f.key, value(choice)), "{}.{} = {choice}", t.name, f.key);
            }
            if !matches!(f.kind, FieldKind::Choice | FieldKind::List) {
                continue;
            }
            assert!(!takes(t, f.key, value("?")), "{}.{}", t.name, f.key);
            // The error for an unknown value lists those there are.
            if let Err(e) = with(t, f.key, value("?")) {
                let known: BTreeSet<&str> = e.lines().next().unwrap().split('`').skip(3).step_by(2).collect();
                assert_eq!(known, f.choices.iter().copied().collect(), "{}.{}: {e}", t.name, f.key);
            }
        }
    }

    #[test]
    fn a_step_takes_values_of_the_described_kind() {
        for (t, f) in fields() {
            let takes = |v: Value| takes(t, f.key, v);
            let ok = match f.kind {
                FieldKind::Text => with(t, f.key, "x").is_ok(),
                FieldKind::Template => takes("{stem}".into()) && !takes("{nope}".into()),
                FieldKind::Condition => with(t, f.key, "ext == 'jpg'").is_ok(),
                FieldKind::DateFormat => takes("%Y".into()) && !takes("year".into()),
                FieldKind::Switch => takes(true.into()) && takes(false.into()),
                FieldKind::Number { min, max } => {
                    let outside = [min.checked_sub(1), max.checked_add(1)];
                    takes(min.into()) && takes(max.into()) && !outside.into_iter().flatten().any(|n| takes(n.into()))
                }
                FieldKind::NonZero => takes((-1).into()) && takes(1.into()) && !takes(0.into()),
                FieldKind::Choice | FieldKind::List => !f.choices.is_empty(),
                FieldKind::Map => takes(toml::Table::from_iter([("a".to_owned(), "b".into())]).into()),
            };
            assert!(ok, "{}.{}", t.name, f.key);
        }
    }

    #[test]
    fn settings_matter_for_the_values_they_name() {
        for (t, f) in fields() {
            for (key, values) in f.only_if {
                let other = t.fields.iter().find(|o| o.key == *key).unwrap();
                assert!(values.iter().all(|v| other.choices.contains(v)), "{}.{}", t.name, f.key);
            }
        }
        let matters = |name: &str, key: &str, set: &[(&str, &str)]| {
            let t = step_type(name).unwrap();
            let mut step = t.defaults();
            step.extend(set.iter().map(|(k, v)| ((*k).to_owned(), (*v).into())));
            t.fields.iter().find(|f| f.key == key).unwrap().matters(&step)
        };
        assert!(matters("folders", "fallback", &[]));
        assert!(!matters("folders", "fallback", &[("source", "modified")]));
        assert!(!matters("folders", "fallback", &[("by", "camera")]));
        assert!(matters("extract", "pattern", &[("what", "pattern")]) && !matters("extract", "pattern", &[]));
    }

    #[test]
    fn a_step_built_in_code_has_the_defaults_of_a_recipe() {
        use super::super::{Extension, Remove};
        assert!(Remove::default().enabled && Extension::default().enabled);
    }
}
