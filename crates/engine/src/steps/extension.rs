use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{EvalCtx, NameParts, Step, StepError, yes};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtCase {
    Lower,
    Upper,
}

/// Changes the extension: map (`jpeg = "jpg"`), set, or change case.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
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

impl Step for Extension {
    fn apply(&self, ctx: &EvalCtx<'_>, parts: &mut NameParts) -> Result<(), StepError> {
        if ctx.item().kind == crate::model::ItemKind::Dir {
            return Ok(());
        }
        let mut ext = parts.ext.clone().unwrap_or_default();
        if let Some(to) = self.map.iter().find(|(from, _)| from.eq_ignore_ascii_case(&ext)).map(|(_, to)| to) {
            ext = to.clone();
        }
        if let Some(set) = &self.set {
            ext = set.trim_start_matches('.').to_owned();
        }
        match self.case {
            Some(ExtCase::Lower) => ext = ext.to_lowercase(),
            Some(ExtCase::Upper) => ext = ext.to_uppercase(),
            None => {}
        }
        parts.ext = (!ext.is_empty()).then_some(ext);
        Ok(())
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
    }
}
