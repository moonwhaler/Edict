//! The editor's fields, and how they are laid out.

use edict_engine::template::{Condition, Part, Template};

use crate::messages::Notice;

/// How a field is edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text = 0,
    Switch = 1,
    Choice = 2,
    Number = 3,
    Template = 4,
    /// A folder path with a picker button.
    Folder = 5,
    /// A condition (`when`), coloured and checked like a template.
    Condition = 6,
}

/// One field as shown in the editor.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldView {
    pub key: &'static str,
    pub kind: Kind,
    pub value: String,
    pub checked: bool,
    pub choices: Vec<&'static str>,
    pub current: usize,
    pub spans: Vec<(String, i32)>,
    /// What is wrong with the value.
    pub errors: Vec<Notice>,
    /// Not relevant for the current settings (e.g. the custom date format
    /// while a preset is chosen).
    pub hidden: bool,
}

/// One piece of a step's sentence: plain words, or a field edited in place.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub text: String,
    pub field: Option<FieldView>,
    /// Punctuation written directly after a field; it stays glued to it.
    pub tail: String,
}

/// How a step's fields are laid out: a sentence with inline controls, fields
/// that need a line of their own, and the rarely used rest.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Form {
    pub sentence: Vec<Piece>,
    pub blocks: Vec<FieldView>,
    pub more: Vec<FieldView>,
}

/// Lays out `fields` along `text`, a sentence that names fields as `[key]`
/// (for example "Add a number [position], separated by [separator].").
///
/// Templates, folders and conditions take a line of their own below the
/// sentence. Fields the sentence doesn't name go to `more`; hidden fields
/// are left out. Without a sentence, or when it names a field the step
/// doesn't have, every field gets its own line.
pub fn form(text: &str, fields: Vec<FieldView>) -> Form {
    let visible = |fields: Vec<FieldView>| fields.into_iter().filter(|f| !f.hidden).collect::<Vec<_>>();
    let stacked = |fields: Vec<FieldView>| Form { sentence: Vec::new(), blocks: visible(fields), more: Vec::new() };
    if text.trim().is_empty() {
        return stacked(fields);
    }
    let mut out = Form::default();
    let mut used: Vec<&str> = Vec::new();
    let mut rest = text;
    let words = |s: &str, out: &mut Form| {
        for w in s.split_whitespace() {
            out.sentence.push(Piece { text: w.to_owned(), field: None, tail: String::new() });
        }
    };
    while let Some(open) = rest.find('[') {
        let Some(len) = rest[open..].find(']') else { break };
        let key = &rest[open + 1..open + len];
        let Some(field) = fields.iter().find(|f| f.key == key) else { return stacked(fields) };
        words(&rest[..open], &mut out);
        rest = &rest[open + len + 1..];
        // Punctuation right after the field belongs to it.
        let glued = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let tail = if rest[..glued].contains('[') { "" } else { &rest[..glued] };
        used.push(field.key);
        if field.hidden {
            if let (Some(last), false) = (out.sentence.last_mut(), tail.is_empty()) {
                last.tail.push_str(tail);
            }
        } else if matches!(field.kind, Kind::Template | Kind::Folder | Kind::Condition) {
            out.blocks.push(field.clone());
        } else {
            out.sentence.push(Piece { text: String::new(), field: Some(field.clone()), tail: tail.to_owned() });
        }
        rest = &rest[tail.len()..];
    }
    words(rest, &mut out);
    out.more = visible(fields).into_iter().filter(|f| !used.contains(&f.key)).collect();
    out
}

/// Literal (0), expression (1) and error (2) spans of a template, using the
/// engine's parser.
pub fn spans(pattern: &str) -> Vec<(String, i32)> {
    let mut out = Vec::new();
    let mut push = |text: &str, kind: i32| {
        if !text.is_empty() {
            out.push((text.to_owned(), kind));
        }
    };
    match Template::parse(pattern) {
        Ok(t) => {
            let mut pos = 0;
            for part in &t.parts {
                if let Part::Expr(e) = part {
                    push(&pattern[pos..e.span.start], 0);
                    push(&pattern[e.span.clone()], 1);
                    pos = e.span.end;
                }
            }
            push(&pattern[pos..], 0);
        }
        Err(e) => {
            let (a, b) = (e.span.start.min(pattern.len()), e.span.end.min(pattern.len()));
            let (a, b) = (floor_boundary(pattern, a), floor_boundary(pattern, b));
            push(&pattern[..a], 0);
            push(&pattern[a..b], 2);
            push(&pattern[b..], 0);
        }
    }
    out
}

/// Spans of a condition: all literal, or the error range marked.
pub fn cond_spans(src: &str) -> Vec<(String, i32)> {
    if src.trim().is_empty() {
        return Vec::new();
    }
    match Condition::parse(src) {
        Ok(_) => vec![(src.to_owned(), 1)],
        Err(e) => {
            let (mut a, b) =
                (floor_boundary(src, e.span.start.min(src.len())), floor_boundary(src, e.span.end.min(src.len())));
            // An error at the very end (something missing) marks the last character.
            if a >= src.len() {
                a = src.char_indices().next_back().map_or(0, |(i, _)| i);
            }
            let b = if b <= a { src.len() } else { b };
            [(src[..a].to_owned(), 0), (src[a..b].to_owned(), 2), (src[b..].to_owned(), 0)]
                .into_iter()
                .filter(|(t, _)| !t.is_empty())
                .collect()
        }
    }
}

fn floor_boundary(s: &str, mut i: usize) -> usize {
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Where a list offers `value` (an empty value it doesn't offer means its
/// first entry). Any other value (written by hand) has no place and shows as is.
pub(super) fn place_in(choices: &[&str], value: &str) -> usize {
    choices.iter().position(|c| *c == value).unwrap_or(if value.is_empty() { 0 } else { usize::MAX })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(key: &'static str, kind: Kind, hidden: bool) -> FieldView {
        FieldView {
            key,
            kind,
            value: String::new(),
            checked: false,
            choices: Vec::new(),
            current: 0,
            spans: Vec::new(),
            errors: Vec::new(),
            hidden,
        }
    }

    #[test]
    fn a_sentence_places_fields_inline_and_keeps_the_rest_for_more() {
        let fields = vec![
            view("position", Kind::Choice, false),
            view("separator", Kind::Choice, false),
            view("start", Kind::Number, false),
            view("when", Kind::Condition, false),
        ];
        let f = form("Add a number [position], separated by [separator].", fields);
        let shown: Vec<String> = f
            .sentence
            .iter()
            .map(|p| match &p.field {
                Some(v) => format!("<{}>{}", v.key, p.tail),
                None => p.text.clone(),
            })
            .collect();
        assert_eq!(shown, ["Add", "a", "number", "<position>,", "separated", "by", "<separator>."]);
        assert!(f.blocks.is_empty());
        assert_eq!(f.more.iter().map(|v| v.key).collect::<Vec<_>>(), ["start", "when"]);
    }

    #[test]
    fn templates_get_their_own_line_and_hidden_fields_vanish() {
        let fields = vec![
            view("text", Kind::Template, false),
            view("format", Kind::Choice, false),
            view("custom_format", Kind::Text, true),
        ];
        let f = form("Write [text] as [format] [custom_format].", fields);
        assert_eq!(f.blocks.iter().map(|v| v.key).collect::<Vec<_>>(), ["text"]);
        let last = f.sentence.last().unwrap();
        assert_eq!((last.field.as_ref().map(|v| v.key), last.tail.as_str()), (Some("format"), "."));
        assert!(f.more.is_empty());
    }

    #[test]
    fn an_unknown_field_or_no_sentence_stacks_every_field() {
        let fields = || vec![view("find", Kind::Text, false), view("gone", Kind::Text, true)];
        for text in ["", "Find [nope]."] {
            let f = form(text, fields());
            assert!(f.sentence.is_empty(), "{text}");
            assert_eq!(f.blocks.iter().map(|v| v.key).collect::<Vec<_>>(), ["find"], "{text}");
        }
    }
}
