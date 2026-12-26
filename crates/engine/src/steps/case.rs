use serde::{Deserialize, Serialize};

use super::fields::{Field, FieldKind};
use super::{EvalCtx, Fault, Label, NameParts, Scope, Step, choice_value, edit_scope, yes};
use crate::text;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaseMode {
    Lower,
    Upper,
    /// Every word capitalised.
    Title,
    /// First letter capitalised.
    Sentence,
}

/// Changes letter case.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Case {
    pub mode: CaseMode,
    #[serde(default)]
    pub scope: Scope,
    /// For `title` and `sentence`: letters already in capitals stay ("NASA").
    #[serde(default)]
    pub keep_capitals: bool,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub when: Option<String>,
    /// The named block of steps this one belongs to; steps next to each
    /// other with the same name form a group in the editor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

impl Case {
    pub(super) const FIELDS: &[Field] = &[
        Field::choice("mode", &["title", "sentence", "lower", "upper"]).required(),
        Field::choice("scope", Scope::CHOICES),
        Field::new("keep_capitals", FieldKind::Switch).only_if(&[("mode", &["title", "sentence"])]),
    ];
}

impl Step for Case {
    fn apply(&self, ctx: &EvalCtx<'_>, parts: &mut NameParts) -> Result<(), Fault> {
        edit_scope(parts, ctx.item(), self.scope, |t| {
            Ok(match self.mode {
                CaseMode::Lower => t.to_lowercase(),
                CaseMode::Upper => t.to_uppercase(),
                CaseMode::Title if self.keep_capitals => text::capitalize_words(t),
                CaseMode::Title => text::title_case(t),
                CaseMode::Sentence if self.keep_capitals => text::capitalize_first(t),
                CaseMode::Sentence => text::sentence_case(t),
            })
        })
    }

    fn summary(&self, label: Label<'_>) -> String {
        label("mode", &choice_value(&self.mode))
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::run;
    use super::*;

    fn case(mode: CaseMode, scope: Scope) -> Case {
        Case { mode, scope, keep_capitals: false, enabled: true, when: None, group: None }
    }

    #[test]
    fn modes() {
        assert_eq!(
            run(&case(CaseMode::Title, Scope::Stem), "/r/the WALL - part_two.MP3").unwrap(),
            "The Wall - Part_Two.MP3"
        );
        assert_eq!(run(&case(CaseMode::Lower, Scope::Ext), "/r/A.JPG").unwrap(), "A.jpg");
        assert_eq!(run(&case(CaseMode::Upper, Scope::Name), "/r/a.b").unwrap(), "A.B");
        assert_eq!(run(&case(CaseMode::Sentence, Scope::Stem), "/r/HELLO world.txt").unwrap(), "Hello world.txt");
        let kept = Case { keep_capitals: true, ..case(CaseMode::Title, Scope::Stem) };
        assert_eq!(run(&kept, "/r/the NASA report.txt").unwrap(), "The NASA Report.txt");
        let kept = Case { mode: CaseMode::Sentence, ..kept };
        assert_eq!(run(&kept, "/r/the NASA report.txt").unwrap(), "The NASA report.txt");
    }
}
