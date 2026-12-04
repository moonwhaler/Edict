//! Counters: declared in the recipe, referenced as `{n}` or `{n.<name>}`.
//!
//! Numbers are assigned over the ordered batch before steps run. Items removed
//! by filters get no number; unchanged and problem rows do; a row skipped by a
//! conflict fix keeps its number, so a fix never renumbers other rows.

use std::collections::HashMap;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::template::Template;
use crate::text;
use crate::value::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Style {
    #[default]
    Decimal,
    Alpha,
    AlphaUpper,
    Roman,
    RomanUpper,
}

/// Padding: a fixed width (`pad = 3`) or the width of the largest value (`pad = "auto"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Pad {
    #[default]
    None,
    Width(usize),
    Auto,
}

impl Serialize for Pad {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Pad::None => s.serialize_u64(0),
            Pad::Width(w) => s.serialize_u64(*w as u64),
            Pad::Auto => s.serialize_str("auto"),
        }
    }
}

impl<'de> Deserialize<'de> for Pad {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            N(u64),
            S(String),
        }
        match Raw::deserialize(d)? {
            Raw::N(0) => Ok(Pad::None),
            Raw::N(n) if n <= 64 => Ok(Pad::Width(n as usize)),
            Raw::N(_) => Err(serde::de::Error::custom("pad must be at most 64")),
            Raw::S(s) if s == "auto" => Ok(Pad::Auto),
            Raw::S(s) => Err(serde::de::Error::custom(format!("pad must be a number or \"auto\", not \"{s}\""))),
        }
    }
}

fn one() -> i64 {
    1
}

fn batch() -> String {
    "batch".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CounterDef {
    /// Omitted: the default counter `{n}`. Otherwise `{n.<name>}`.
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default = "one")]
    pub start: i64,
    #[serde(default = "one")]
    pub step: i64,
    #[serde(default)]
    pub pad: Pad,
    #[serde(default)]
    pub style: Style,
    /// `"batch"`, `"folder"`, or a template: a separate sequence for every
    /// distinct value (e.g. `"{modified:%Y-%m-%d}"` numbers each day from start).
    #[serde(default = "batch")]
    pub reset_on: String,
}

impl Default for CounterDef {
    fn default() -> Self {
        Self { name: None, start: 1, step: 1, pad: Pad::None, style: Style::Decimal, reset_on: batch() }
    }
}

/// How the sequence of one counter is split.
pub enum Reset {
    Batch,
    Folder,
    Template(Box<Template>),
}

impl CounterDef {
    pub fn reset(&self) -> Result<Reset, crate::template::TemplateError> {
        Ok(match self.reset_on.as_str() {
            "batch" | "" => Reset::Batch,
            "folder" => Reset::Folder,
            other => Reset::Template(Box::new(Template::parse(other)?)),
        })
    }

    pub fn render(&self, n: i64) -> Value {
        match self.style {
            Style::Decimal => Value::Int(n),
            Style::Alpha => Value::Str(text::alpha(n)),
            Style::AlphaUpper => Value::Str(text::alpha(n).to_uppercase()),
            Style::Roman => Value::Str(text::roman(n)),
            Style::RomanUpper => Value::Str(text::roman(n).to_uppercase()),
        }
    }
}

/// Assigns numbers given each item's reset key, in batch order.
pub fn assign(def: &CounterDef, keys: &[String]) -> Vec<i64> {
    let mut next: HashMap<&str, i64> = HashMap::new();
    keys.iter()
        .map(|k| {
            let slot = next.entry(k.as_str()).or_insert(def.start);
            let v = *slot;
            *slot = slot.saturating_add(def.step);
            v
        })
        .collect()
}

pub fn digits(n: i64) -> usize {
    n.unsigned_abs().to_string().len() + usize::from(n < 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequences_per_key() {
        let def = CounterDef { start: 10, step: 5, ..Default::default() };
        let keys: Vec<String> = ["a", "a", "b", "a", "b"].iter().map(|s| (*s).to_owned()).collect();
        assert_eq!(assign(&def, &keys), vec![10, 15, 10, 20, 15]);
    }

    #[test]
    fn pad_parses() {
        #[derive(Deserialize)]
        struct W {
            pad: Pad,
        }
        assert_eq!(toml::from_str::<W>("pad = 3").unwrap().pad, Pad::Width(3));
        assert_eq!(toml::from_str::<W>("pad = \"auto\"").unwrap().pad, Pad::Auto);
        assert!(toml::from_str::<W>("pad = \"x\"").is_err());
    }
}
