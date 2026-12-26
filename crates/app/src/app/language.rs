//! The languages the app speaks, and choosing one.

use super::*;

/// Codes of the bundled translations (folders in `i18n`) with the languages'
/// own names, in the order Settings lists them after the system's language.
pub(super) const LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"),
    ("de", "Deutsch"),
    ("es", "Español"),
    ("fr", "Français"),
    ("hr", "Hrvatski"),
    ("it", "Italiano"),
    ("ja", "日本語"),
    ("pl", "Polski"),
    ("pt", "Português"),
    ("ru", "Русский"),
];

/// Where the entry for `code` is in Settings; 0 is the system's language.
fn index_of(code: &str) -> i32 {
    LANGUAGES.iter().position(|(c, _)| *c == code).map_or(0, |i| i as i32 + 1)
}

/// The code saved for an entry in Settings; empty for the system's language.
pub(super) fn code_at(index: i32) -> &'static str {
    let entry = usize::try_from(index).ok().and_then(|i| i.checked_sub(1));
    entry.and_then(|i| LANGUAGES.get(i)).map_or("", |(code, _)| code)
}

/// Fills the list in Settings and marks the chosen language.
pub(super) fn show(ui: &AppWindow, code: &str) {
    let system = ui.global::<Strings>().invoke_system_language();
    let names = LANGUAGES.iter().map(|(_, name)| (*name).into());
    ui.set_languages(ModelRc::new(VecModel::from_iter(std::iter::once(system).chain(names))));
    ui.set_language(index_of(code));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The texts of a `.po` file: each message's original (singular) text and
    /// its translations, one per plural form.
    fn messages(po: &str) -> Vec<(String, Vec<String>)> {
        let mut all: Vec<(String, Vec<String>)> = Vec::new();
        let mut in_plural = false;
        for line in po.lines().filter(|l| !l.starts_with('#')) {
            let Some((head, text)) = line.split_once('"') else { continue };
            let text = text.strip_suffix('"').unwrap();
            match head.trim_end() {
                "msgctxt" | "msgid_plural" => in_plural = true,
                "msgid" => {
                    all.push((text.to_owned(), Vec::new()));
                    in_plural = false;
                }
                "" if in_plural => {}
                "" => {
                    let (id, texts) = all.last_mut().unwrap();
                    texts.last_mut().unwrap_or(id).push_str(text);
                }
                _ => {
                    all.last_mut().unwrap().1.push(text.to_owned());
                    in_plural = false;
                }
            }
        }
        // The first entry is the file's header.
        all.split_off(1)
    }

    /// Texts that show square brackets, instead of marking a field with them.
    const BRACKETS: &[&str] = &["[tags]", "[square brackets]"];

    /// The places values go: `{}`, `{n}`, and the `[key]`s of a sentence.
    fn slots(text: &str, sentence: bool) -> Vec<String> {
        let text = text.replace("{{", "").replace("}}", "");
        let mut found = Vec::new();
        for (open, close) in [('{', '}'), ('[', ']')].into_iter().take(1 + usize::from(sentence)) {
            for part in text.split(open).skip(1) {
                let name = part.split(close).next().unwrap();
                // `{0}` is `{}` in another order.
                let name = name.trim_start_matches(|c: char| open == '{' && c.is_ascii_digit());
                found.push(format!("{open}{name}"));
            }
        }
        found.sort();
        found
    }

    #[test]
    fn every_language_has_every_text_with_its_values() {
        let i18n = Path::new(env!("CARGO_MANIFEST_DIR")).join("i18n");
        let template = messages(&std::fs::read_to_string(i18n.join("edict-app.pot")).unwrap());
        let mut folders: Vec<String> = std::fs::read_dir(&i18n)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| !n.ends_with(".pot"))
            .collect();
        folders.sort();
        let codes: Vec<&str> = LANGUAGES.iter().map(|(c, _)| *c).filter(|c| *c != "en").collect();
        assert_eq!(folders, codes);
        for code in codes {
            let po = messages(&std::fs::read_to_string(i18n.join(code).join("LC_MESSAGES/edict-app.po")).unwrap());
            assert_eq!(po.len(), template.len(), "{code}");
            for (original, texts) in po {
                let sentence = !BRACKETS.iter().any(|b| original.contains(b));
                for text in texts {
                    assert!(!text.is_empty(), "{code}: {original}");
                    assert_eq!(slots(&text, sentence), slots(&original, sentence), "{code}: {original}");
                }
            }
        }
    }
}
