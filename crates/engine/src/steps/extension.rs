use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::fields::{Field, FieldKind, unset};
use super::{EvalCtx, Fault, Label, NameParts, Step, choice_value, yes};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtCase {
    Lower,
    Upper,
}

/// Changes the extension: map (`jpeg = "jpg"`), set, or change case.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Extension {
    /// Replace specific extensions (matched case-insensitively).
    #[serde(default)]
    pub map: BTreeMap<String, String>,
    /// Set every extension to this value; `""` removes it.
    #[serde(default)]
    pub set: Option<String>,
    #[serde(default)]
    pub case: Option<ExtCase>,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub when: Option<String>,
    /// The named block of steps this one belongs to; steps next to each
    /// other with the same name form a group in the editor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

impl Default for Extension {
    fn default() -> Self {
        unset()
    }
}

/// An extension as names hold it. Both `jpg` and `.jpg` are understood.
fn plain(ext: &str) -> &str {
    ext.trim().trim_start_matches('.')
}

impl Extension {
    pub(super) const FIELDS: &[Field] = &[
        Field::new("set", FieldKind::Text),
        Field::choice("case", &["lower", "upper"]),
        Field::new("map", FieldKind::Map),
    ];
}

impl Step for Extension {
    fn apply(&self, ctx: &EvalCtx<'_>, parts: &mut NameParts) -> Result<(), Fault> {
        if ctx.item().kind == crate::model::ItemKind::Dir {
            return Ok(());
        }
        let mut ext = parts.ext.clone().unwrap_or_default();
        if let Some(to) = self.map.iter().find(|(from, _)| plain(from).eq_ignore_ascii_case(&ext)).map(|(_, to)| to) {
            ext = plain(to).to_owned();
        }
        if let Some(set) = &self.set {
            ext = plain(set).to_owned();
        }
        match self.case {
            Some(ExtCase::Lower) => ext = ext.to_lowercase(),
            Some(ExtCase::Upper) => ext = ext.to_uppercase(),
            None => {}
        }
        parts.ext = (!ext.is_empty()).then_some(ext);
        Ok(())
    }

    fn summary(&self, label: Label<'_>) -> String {
        let mut parts: Vec<String> = self.map.iter().map(|(a, b)| format!(".{} → .{}", plain(a), plain(b))).collect();
        if let Some(set) = &self.set {
            parts.push(if plain(set).is_empty() { "−.ext".into() } else { format!(".{}", plain(set)) });
        }
        if let Some(case) = &self.case {
            parts.push(label("case", &choice_value(case)));
        }
        parts.join(" · ")
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::run;
    use super::*;

    #[test]
    fn map_set_case() {
        let e = Extension {
            map: BTreeMap::from([("jpeg".into(), "jpg".into())]),
            case: Some(ExtCase::Lower),
            enabled: true,
            ..Default::default()
        };
        assert_eq!(run(&e, "/r/a.JPEG").unwrap(), "a.jpg");
        assert_eq!(run(&e, "/r/a.PNG").unwrap(), "a.png");
        let e = Extension { set: Some(String::new()), enabled: true, ..Default::default() };
        assert_eq!(run(&e, "/r/a.txt").unwrap(), "a");
        let e = Extension { set: Some(".md".into()), enabled: true, ..Default::default() };
        assert_eq!(run(&e, "/r/readme").unwrap(), "readme.md");
        let map = BTreeMap::from([("png".into(), ".webp".into()), (".jpeg".into(), "jpg".into())]);
        let e = Extension { map, ..Default::default() };
        assert_eq!(run(&e, "/r/b.png").unwrap(), "b.webp");
        assert_eq!(run(&e, "/r/c.jpeg").unwrap(), "c.jpg");
    }
}
