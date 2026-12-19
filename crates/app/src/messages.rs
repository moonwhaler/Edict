//! The engine reports problems with a recipe's settings as English text
//! (the command line prints it as is). The app recognises those texts and
//! shows them in the user's language; one it doesn't know is shown as it is.

use std::cell::RefCell;

/// A recognised message: its id and the parts that vary.
#[derive(Debug, PartialEq, Eq)]
pub struct Known {
    pub code: &'static str,
    pub args: [String; 3],
}

const FIXED: &[(&str, &str)] = &[
    ("enter the text to swap around", "swap_text"),
    ("the length must be at least 1", "min_length"),
    ("contains a character that is not allowed in names", "bad_char"),
    ("use 1 for the first match, -1 for the last", "occurrence"),
    ("use 1 to 12 digits", "digits"),
    ("the increment can't be 0", "increment"),
    ("a date format can't contain { or }", "date_braces"),
    ("a date format needs at least one %-code, e.g. %Y-%m-%d", "date_code"),
    ("a folder name can't contain / or \\", "folder_chars"),
    ("enter the text that separates the parts", "separator"),
    ("name what to keep, like (?<title>.+)", "named_group"),
    ("unknown step type", "unknown_step"),
    ("unknown setting", "unknown_setting"),
    ("there is nothing to undo", "nothing_to_undo"),
    ("the file changed since the preview", "file_changed"),
    ("the copy was changed since it was made; it was kept", "copy_changed"),
    ("the original is gone; the copy was kept", "original_gone"),
    ("the copy changed before the move was finished; the original was kept", "move_copy_changed"),
    ("the original changed while it was being moved; both files were kept", "move_original_changed"),
];

/// The text between the first pair of double quotes.
fn quoted(s: &str) -> Option<&str> {
    let start = s.find('"')? + 1;
    Some(&s[start..start + s[start..].find('"')?])
}

fn position(s: &str) -> String {
    s.split_once("(at position ")
        .and_then(|(_, r)| r.split_once(')'))
        .map(|(n, _)| n.trim().to_owned())
        .unwrap_or_default()
}

/// Recognises an engine message.
pub fn classify(message: &str) -> Option<Known> {
    let known =
        |code, a: &str, b: &str, c: &str| Some(Known { code, args: [a.to_owned(), b.to_owned(), c.to_owned()] });
    if let Some((_, code)) = FIXED.iter().find(|(text, _)| *text == message) {
        return known(code, "", "", "");
    }
    for (prefix, code) in [
        ("unknown token ", "unknown_token"),
        ("unknown parameter ", "unknown_parameter"),
        ("unknown counter ", "unknown_counter"),
        ("unknown lookup table ", "unknown_table"),
        ("unknown field ", "unknown_field"),
        ("unreadable date ", "unreadable_date"),
    ] {
        if let Some(rest) = message.strip_prefix(prefix) {
            let name = quoted(rest)?;
            // "…; did you mean "x"?"
            let hint = rest.split_once("did you mean ").and_then(|(_, h)| quoted(h)).unwrap_or("");
            return known(code, name, &position(rest), hint);
        }
    }
    for (prefix, code) in [
        ("invalid regular expression: ", "bad_regex"),
        ("invalid date format: ", "bad_date_format"),
        ("missing value: ", "no_value"),
        ("counters can't be used here: ", "no_counters"),
        ("extracted parts can't be used here: ", "no_parts"),
    ] {
        if let Some(rest) = message.strip_prefix(prefix) {
            return known(code, rest.trim(), "", "");
        }
    }
    None
}

type Translate = Box<dyn Fn(&Known) -> String>;

thread_local! {
    /// Set by the app once the window exists: turns a known message into text.
    static TRANSLATE: RefCell<Option<Translate>> = const { RefCell::new(None) };
}

pub fn set_translator(f: Translate) {
    TRANSLATE.with(|t| *t.borrow_mut() = Some(f));
}

/// `message` in the user's language when it is a known one. Several
/// messages joined with "; " are handled one by one.
pub fn localize(message: &str) -> String {
    if message.is_empty() {
        return String::new();
    }
    let one = |m: &str| match classify(m) {
        Some(k) => TRANSLATE
            .with(|t| t.borrow().as_ref().map(|f| f(&k)))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| m.to_owned()),
        None => m.to_owned(),
    };
    // A whole message first: "did you mean" hints contain "; " themselves.
    if classify(message).is_some() {
        return one(message);
    }
    message.split("; ").map(one).collect::<Vec<_>>().join("; ")
}

#[cfg(test)]
mod tests {
    use edict_engine::recipe::parse;

    use super::*;
    use crate::recipe_edit;

    /// The error the editor shows for `key` of a one-step recipe.
    fn error(step: &str, key: &str) -> String {
        let r = parse(&format!("schema = 1\nname = \"t\"\n[[step]]\n{step}")).unwrap().recipe;
        recipe_edit::fields(&r, 0).into_iter().find(|f| f.key == key).map(|f| f.error).unwrap_or_default()
    }

    #[test]
    fn the_engines_messages_are_recognised() {
        let cases = [
            ("type = \"swap\"\nseparator = \"\"", "separator", "swap_text"),
            ("type = \"shorten\"\nmax = 0", "max", "min_length"),
            ("type = \"pad_numbers\"\ndigits = 0", "digits", "digits"),
            ("type = \"number\"\nincrement = 0", "increment", "increment"),
            ("type = \"replace\"\nfind = \"(\"\nreplace = \"\"\nregex = true", "find", "bad_regex"),
            ("type = \"extract\"\nwhat = \"pattern\"\npattern = \"x\"", "pattern", "named_group"),
            ("type = \"extract\"\nwhat = \"before\"\nseparator = \"\"", "separator", "separator"),
            ("type = \"date\"\nformat = \"plain\"", "custom_format", "date_code"),
            ("type = \"clear\"\nwhen = \"modified > '1.7.2024'\"", "when", "unreadable_date"),
            ("type = \"number\"\nwhen = \"n > 1\"", "when", "no_counters"),
            ("type = \"number\"\nwhen = \"exists(part.x)\"", "when", "no_parts"),
        ];
        for (step, key, code) in cases {
            let message = error(step, key);
            assert_eq!(classify(&message).map(|k| k.code), Some(code), "{step}: {message:?}");
        }
        let unknown = error("type = \"set\"\ntext = \"{stme}\"", "text");
        let k = classify(&unknown).unwrap_or_else(|| panic!("{unknown}"));
        assert_eq!(
            (k.code, k.args[0].as_str(), k.args[1].as_str(), k.args[2].as_str()),
            ("unknown_token", "stme", "2", "stem")
        );
    }

    #[test]
    fn unknown_text_passes_through() {
        assert_eq!(classify("something new"), None);
        assert_eq!(localize("something new"), "something new");
        assert_eq!(localize(""), "");
        set_translator(Box::new(|k| format!("<{}:{}>", k.code, k.args[0])));
        assert_eq!(localize("use 1 to 12 digits; missing value: artist; other"), "<digits:>; <no_value:artist>; other");
        TRANSLATE.with(|t| *t.borrow_mut() = None);
    }
}
