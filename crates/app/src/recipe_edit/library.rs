//! The steps library: the menu new steps are picked from.

use edict_engine::steps::{StepConfig, StepType, step_type};

/// The steps library: (group, kind) in menu order.
pub const LIBRARY: &[(&str, &str)] = &[
    ("text", "replace"),
    ("text", "insert"),
    ("text", "remove"),
    ("text", "case"),
    ("text", "swap"),
    ("text", "shorten"),
    ("text", "set"),
    ("text", "extract"),
    ("numbers", "number"),
    ("numbers", "date"),
    ("numbers", "pad_numbers"),
    ("media", "info"),
    ("folders", "folders"),
    ("cleanup", "clean"),
    ("cleanup", "sanitize"),
    ("cleanup", "extension"),
    ("cleanup", "clear"),
    ("advanced", "template"),
];

/// Extra words people may search for, per step (English; the translated
/// titles and descriptions are searched too).
const LIBRARY_KEYWORDS: &[(&str, &str)] = &[
    ("replace", "find search substitute swap text regex underscore"),
    ("insert", "add prefix suffix append prepend text position place middle between before after character"),
    ("remove", "delete cut strip trim characters digits brackets spaces"),
    ("case", "upper lower title capital capitalise capitalize"),
    ("swap", "exchange reorder artist title around separator"),
    ("shorten", "truncate length limit cut long max characters"),
    ("set", "rename new name text fixed"),
    ("number", "counter count sequence index serial numbering enumerate"),
    ("date", "time day month year timestamp exif taken modified created"),
    ("pad_numbers", "zero leading zeros sort digits padding"),
    ("extract", "take apart split parse season episode s01e02 date number brackets pattern regex part"),
    ("info", "tag tags metadata artist album title track camera lens exif"),
    ("folders", "folder directory move sort organise organize subfolder year month"),
    ("clean", "tidy brackets underscores dots"),
    ("sanitize", "safe invalid forbidden characters windows portable ascii"),
    ("extension", "ext suffix jpeg jpg lower upper map"),
    ("clear", "empty blank erase name"),
    ("template", "custom advanced pattern tokens expression"),
];

/// The "Add file info" field that shows exactly this value, if there is one.
pub fn info_key(token: &str) -> Option<&'static str> {
    let wanted = format!("{{{token}}}");
    edict_engine::steps::INFO_FIELDS.iter().find(|(_, template)| *template == wanted).map(|(key, _)| *key)
}

/// Extra words a step is found by.
pub fn keywords(kind: &str) -> &'static str {
    LIBRARY_KEYWORDS.iter().find(|(k, _)| *k == kind).map_or("", |(_, w)| w)
}

/// Library entries matching every word of `query` (case-insensitive) in
/// the step's searchable text (`text_of(kind)`: translated title,
/// description and example) or its keywords. An empty query keeps all.
pub fn search_library(query: &str, text_of: &dyn Fn(&str, &str) -> String) -> Vec<(&'static str, &'static str)> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    LIBRARY
        .iter()
        .copied()
        .filter(|(group, kind)| {
            if words.is_empty() {
                return true;
            }
            let hay = format!("{kind} {} {}", keywords(kind), text_of(group, kind)).to_lowercase();
            words.iter().all(|w| hay.contains(w.as_str()))
        })
        .collect()
}

/// A new step of `kind` with useful settings.
pub fn new_step(kind: &str) -> Option<StepConfig> {
    let settings = match kind {
        "template" => "pattern = \"{stem}\"",
        "remove" => "trim = true\ncollapse_spaces = true",
        "extension" => "case = \"lower\"",
        _ => return step_type(kind).map(StepType::new_step),
    };
    toml::from_str(&format!("type = \"{kind}\"\n{settings}")).ok()
}

#[cfg(test)]
mod tests {
    use edict_engine::recipe::{parse, save};
    use edict_engine::steps::STEP_TYPES;

    use super::super::tests::recipe;
    use super::*;

    #[test]
    fn library_search_finds_steps_by_words() {
        let text = |_: &str, kind: &str| format!("title of {kind}");
        let kinds = |q: &str| search_library(q, &text).into_iter().map(|(_, k)| k).collect::<Vec<_>>();
        assert_eq!(kinds("").len(), LIBRARY.len());
        assert_eq!(kinds("counter"), ["number"]);
        assert!(kinds("Directory").contains(&"folders"));
        assert!(kinds("exif").contains(&"date") && kinds("exif").contains(&"info"));
        assert_eq!(kinds("zero leading"), ["pad_numbers"]);
        assert_eq!((kinds("position"), kinds("middle")), (vec!["insert"], vec!["insert"]));
        assert!(kinds("nothing-like-this").is_empty());
        assert_eq!(kinds("title of shorten"), ["shorten"], "translated text is searched too");
        for (_, k) in LIBRARY {
            assert!(LIBRARY_KEYWORDS.iter().any(|(kk, _)| kk == k), "{k} has keywords");
        }
    }

    #[test]
    fn the_library_has_every_step_type_once() {
        let sorted = |mut kinds: Vec<&'static str>| {
            kinds.sort_unstable();
            kinds
        };
        assert_eq!(
            sorted(LIBRARY.iter().map(|(_, k)| *k).collect()),
            sorted(STEP_TYPES.iter().map(|t| t.name).collect())
        );
    }

    #[test]
    fn new_steps_are_valid() {
        for (_, k) in LIBRARY {
            let mut r = recipe("");
            r.steps = vec![new_step(k).unwrap_or_else(|| panic!("{k}"))];
            let l = parse(&save("", &r).unwrap()).unwrap();
            assert_eq!(l.recipe.steps[0].step_type(), step_type(k));
            // A new "set" step has no text yet; everything else runs as added.
            if !matches!(*k, "set" | "replace" | "insert") {
                assert!(l.runnable(), "{k}: {:?}", l.issues);
            }
        }
    }
}
