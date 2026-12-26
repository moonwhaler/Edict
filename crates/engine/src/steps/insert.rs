use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use super::fields::{Field, FieldKind};
use super::guided::compiled;
use super::{
    CheckCtx, EvalCtx, Fault, FieldIssue, Label, NameParts, Scope, Step, check_template, choice_value, edit_scope, yes,
};
use crate::template::Template;
use crate::text;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Position {
    Start,
    #[default]
    End,
    /// Before the first occurrence of the anchor.
    BeforeText,
    /// After the first occurrence of the anchor.
    AfterText,
}

/// Inserts text (a template) at the start, the end, a character index, or
/// next to a text in the name.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Insert {
    pub text: String,
    #[serde(default)]
    pub position: Position,
    /// Character index; negative counts from the end. Overrides `position`.
    #[serde(default)]
    pub index: Option<i64>,
    /// The text `before_text` and `after_text` look for. A name without it
    /// stays as it is.
    #[serde(default)]
    pub anchor: String,
    #[serde(default)]
    pub scope: Scope,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub when: Option<String>,
    /// The named block of steps this one belongs to; steps next to each
    /// other with the same name form a group in the editor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(skip)]
    compiled: OnceLock<Result<Template, Fault>>,
}

impl Insert {
    pub(super) const FIELDS: &[Field] = &[
        Field::new("text", FieldKind::Template).required(),
        Field::choice("position", &["start", "end", "after_text", "before_text"]),
        Field::new("index", FieldKind::Number { min: i64::MIN, max: i64::MAX }),
        Field::new("anchor", FieldKind::Text).only_if(&[("position", &["after_text", "before_text"])]),
        Field::choice("scope", Scope::CHOICES),
    ];

    /// Before which user-perceived character of `text` the insertion goes;
    /// `None` when the anchor is not there.
    pub fn place_in(&self, text: &str) -> Option<usize> {
        let len = text::grapheme_len(text);
        match (self.index, self.position) {
            (Some(index), _) => Some(text::position(len, index)),
            (None, Position::Start) => Some(0),
            (None, Position::End) => Some(len),
            (None, Position::BeforeText) => text::find(text, &self.anchor).map(|found| found.start),
            (None, Position::AfterText) => text::find(text, &self.anchor).map(|found| found.end),
        }
    }
}

impl Step for Insert {
    fn apply(&self, ctx: &EvalCtx<'_>, parts: &mut NameParts) -> Result<(), Fault> {
        let ins = ctx.render(compiled(&self.compiled, || self.text.clone())?, parts)?;
        edit_scope(parts, ctx.item(), self.scope, |t| {
            let Some(at) = self.place_in(t) else { return Ok(t.to_owned()) };
            let head = text::slice(t, None, Some(at as i64));
            let tail = text::slice(t, Some(at as i64), None);
            Ok(format!("{head}{ins}{tail}"))
        })
    }

    fn check(&self, ctx: &CheckCtx<'_>) -> Vec<FieldIssue> {
        let mut out = check_template("text", &self.text, ctx);
        let by_anchor = self.index.is_none() && matches!(self.position, Position::BeforeText | Position::AfterText);
        if by_anchor && self.anchor.is_empty() {
            out.push(FieldIssue::new("anchor", Fault::NoAnchor));
        }
        out
    }

    fn templates(&self) -> Vec<String> {
        vec![self.text.clone()]
    }

    fn summary(&self, label: Label<'_>) -> String {
        let position = choice_value(&self.position);
        let place = match (self.index, self.position) {
            (Some(i), _) if i < 0 => label("from_end", &i.unsigned_abs().to_string()),
            (Some(i), _) => label("after_character", &i.to_string()),
            (None, Position::Start | Position::End) => label("position", &position),
            (None, Position::BeforeText | Position::AfterText) => label(&position, &self.anchor),
        };
        format!("+ “{}” · {place}", self.text)
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{ctx, run};
    use super::*;

    fn ins(text: &str, position: Position, index: Option<i64>) -> Insert {
        Insert {
            text: text.into(),
            position,
            index,
            anchor: String::new(),
            scope: Scope::Stem,
            enabled: true,
            when: None,
            group: None,
            compiled: OnceLock::new(),
        }
    }

    #[test]
    fn positions() {
        assert_eq!(run(&ins("x_", Position::Start, None), "/r/ab.txt").unwrap(), "x_ab.txt");
        assert_eq!(run(&ins("_x", Position::End, None), "/r/ab.txt").unwrap(), "ab_x.txt");
        assert_eq!(run(&ins("-", Position::End, Some(1)), "/r/ab.txt").unwrap(), "a-b.txt");
        assert_eq!(run(&ins("-", Position::End, Some(-1)), "/r/abc.txt").unwrap(), "ab-c.txt");
        assert_eq!(run(&ins("{ext|upper} ", Position::Start, None), "/r/a.txt").unwrap(), "TXT a.txt");
    }

    fn near(position: Position, anchor: &str) -> Insert {
        Insert { anchor: anchor.into(), ..ins("-", position, None) }
    }

    #[test]
    fn an_index_counts_what_people_see_as_characters() {
        let at = |index: i64, path: &str| run(&ins("-", Position::End, Some(index)), path).unwrap();
        assert_eq!(at(0, "/r/abcd.txt"), "-abcd.txt");
        assert_eq!(at(3, "/r/abcd.txt"), "abc-d.txt");
        assert_eq!(at(-2, "/r/abcd.txt"), "ab-cd.txt");
        assert_eq!(at(1, "/r/👨‍👩‍👧🇪🇺a.txt"), "👨‍👩‍👧-🇪🇺a.txt");
        assert_eq!(at(1, "/r/e\u{301}a.txt"), "e\u{301}-a.txt");
        assert_eq!(at(9, "/r/ab.txt"), "ab-.txt");
        assert_eq!(at(-9, "/r/ab.txt"), "-ab.txt");
        assert_eq!(at(i64::MAX, "/r/ab.txt"), "ab-.txt");
        assert_eq!(at(i64::MIN, "/r/ab.txt"), "-ab.txt");
    }

    #[test]
    fn next_to_the_first_occurrence_of_a_text() {
        let after = |anchor: &str, path: &str| run(&near(Position::AfterText, anchor), path).unwrap();
        let before = |anchor: &str, path: &str| run(&near(Position::BeforeText, anchor), path).unwrap();
        assert_eq!(after("IMG", "/r/my IMG_IMG.jpg"), "my IMG-_IMG.jpg");
        assert_eq!(before("IMG", "/r/my IMG_IMG.jpg"), "my -IMG_IMG.jpg");
        assert_eq!(after("IMG", "/r/img_1.jpg"), "img_1.jpg", "exact letters");
        assert_eq!(after("a longer text", "/r/a.jpg"), "a.jpg");
        assert_eq!(after("👧", "/r/👨‍👩‍👧 👧.jpg"), "👨‍👩‍👧 👧-.jpg", "not inside another emoji");
    }

    #[test]
    fn accents_match_however_they_are_stored() {
        for (anchor, name) in [("é", "Cafe\u{301} e"), ("e\u{301}", "Café e"), ("é", "Café e")] {
            let (head, tail) = name.split_at(name.len() - 2);
            let path = format!("/r/{name}.jpg");
            assert_eq!(run(&near(Position::AfterText, anchor), &path).unwrap(), format!("{head}-{tail}.jpg"));
        }
        assert_eq!(run(&near(Position::AfterText, "e"), "/r/Cafe\u{301}.jpg").unwrap(), "Cafe\u{301}.jpg", "é is no e");
    }

    #[test]
    fn a_place_is_looked_for_in_the_scope() {
        let within = |scope: Scope, step: Insert, path: &str| run(&Insert { scope, ..step }, path).unwrap();
        assert_eq!(within(Scope::Ext, ins("x", Position::End, Some(1)), "/r/a.jpg"), "a.jxpg");
        assert_eq!(within(Scope::Ext, near(Position::BeforeText, "a"), "/r/a.jpg"), "a.jpg");
        assert_eq!(within(Scope::Path, near(Position::AfterText, "trip/"), "/r/trip/a.jpg"), "trip/-a.jpg");
        assert_eq!(within(Scope::Path, near(Position::AfterText, "x"), "/r/trip/a.jpg"), "trip/a.jpg");
    }

    #[test]
    fn a_missing_anchor_is_a_fault_only_where_it_matters() {
        for position in [Position::BeforeText, Position::AfterText] {
            assert_eq!(near(position, "").place_in("ab"), None);
            assert_eq!(near(position, "").check(&ctx()), [FieldIssue::new("anchor", Fault::NoAnchor)]);
            assert_eq!(near(position, "a").check(&ctx()), []);
            assert_eq!(ins("-", position, Some(1)).check(&ctx()), []);
        }
        assert_eq!(near(Position::End, "").check(&ctx()), []);
    }

    #[test]
    fn the_index_overrides_the_position() {
        let step: Insert =
            toml::from_str("text = \"-\"\nposition = \"after_text\"\nanchor = \"a\"\nindex = 0").unwrap();
        assert_eq!(step.place_in("abc"), Some(0));
        assert_eq!(Insert { index: None, ..step }.place_in("abc"), Some(1));
    }

    #[test]
    fn the_summary_names_the_place() {
        let label = |key: &str, value: &str| format!("{key} {value}");
        let summary = |step: Insert| step.summary(&label);
        assert_eq!(summary(ins("-", Position::Start, None)), "+ “-” · position start");
        assert_eq!(summary(ins("-", Position::End, Some(3))), "+ “-” · after_character 3");
        assert_eq!(summary(ins("-", Position::End, Some(-2))), "+ “-” · from_end 2");
        assert_eq!(summary(near(Position::AfterText, "IMG")), "+ “-” · after_text IMG");
    }
}
