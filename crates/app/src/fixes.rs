//! What can be done about each cause of problems. A fix is plain data: the
//! panel lists the offers, and applying one edits the recipe here or a
//! setting or the selection in the app.

use edict_engine::recipe::Recipe;
use edict_engine::resolve::Cause;

use crate::recipe_edit::{self, Edit};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fix {
    /// Conflict policy "add (2), (3)": touches only clashing names.
    Suffix,
    /// Add a value that differs between the clashing files to every name.
    /// `token` names it; `written` is how it goes into the template.
    TellApart {
        token: String,
        written: String,
    },
    /// A "Make names safe" step at the end (or the disabled one turned on).
    MakeSafe,
    /// Stop checking names against the rules of other systems.
    PortableOff,
    /// "Add file info": use a fixed text when the value is missing.
    InfoText {
        step: usize,
    },
    /// "Add file info": leave the name alone when the value is missing.
    InfoSkip {
        step: usize,
    },
    /// Date steps: fall back to the file's own date.
    DateFallback {
        step: usize,
    },
    /// Any other step: only run it for files that have the value.
    SkipWithout {
        step: usize,
        token: String,
    },
    /// Files whose name came out empty keep their original name.
    KeepOriginal,
    /// Leave the group's files out of this rename.
    Exclude,
    /// Take the group's files off the list.
    Drop,
    Rescan,
    /// Not a change: shows the step that failed.
    GoToStep {
        step: usize,
    },
}

impl Fix {
    /// Stable id for labels and tests.
    pub fn id(&self) -> &'static str {
        match self {
            Fix::Suffix => "suffix",
            Fix::TellApart { .. } => "tell_apart",
            Fix::MakeSafe => "make_safe",
            Fix::PortableOff => "portable_off",
            Fix::InfoText { .. } => "info_text",
            Fix::InfoSkip { .. } => "info_skip",
            Fix::DateFallback { .. } => "date_fallback",
            Fix::SkipWithout { .. } => "skip_without",
            Fix::KeepOriginal => "keep_original",
            Fix::Exclude => "exclude",
            Fix::Drop => "drop",
            Fix::Rescan => "rescan",
            Fix::GoToStep { .. } => "go_to_step",
        }
    }

    /// Navigation only: no undo step, no toast.
    pub fn navigates(&self) -> bool {
        matches!(self, Fix::GoToStep { .. })
    }
}

fn field(recipe: &Recipe, step: usize, key: &str) -> Option<recipe_edit::FieldView> {
    recipe_edit::fields(recipe, step).into_iter().find(|f| f.key == key)
}

/// A token name a condition can test with `exists(…)`.
fn plain_token(t: &str) -> bool {
    !t.is_empty() && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
}

/// The last step already makes every name safe.
fn ends_safe(recipe: &Recipe) -> bool {
    let Some(last) = recipe.steps.len().checked_sub(1) else { return false };
    recipe_edit::kind_of(&recipe.steps[last]) == "sanitize"
        && recipe.steps[last].enabled()
        && field(recipe, last, "when").is_none_or(|f| f.value.trim().is_empty())
}

/// The fixes for `cause`, best first. Every cause but "another file of the
/// group has a problem" gets at least one.
///
/// `apart`: for clashing names, a value that tells the files apart (token
/// and how to write it), when one was found.
pub fn offers(
    cause: &Cause,
    recipe: &Recipe,
    portable: bool,
    policy: i32,
    apart: Option<(String, String)>,
) -> Vec<Fix> {
    let mut out = Vec::new();
    match cause {
        Cause::Clash => {
            if policy != 2 {
                out.push(Fix::Suffix);
            }
            if let Some((token, written)) = apart {
                out.push(Fix::TellApart { token, written });
            }
            out.push(Fix::Exclude);
        }
        Cause::UnsafeName | Cause::NameTooLong => {
            if !ends_safe(recipe) {
                out.push(Fix::MakeSafe);
            }
            if portable && *cause == Cause::UnsafeName {
                out.push(Fix::PortableOff);
            }
            out.push(Fix::Exclude);
        }
        Cause::Missing { token, step: Some(step) } if *step < recipe.steps.len() => {
            match recipe_edit::kind_of(&recipe.steps[*step]) {
                "info" => out.extend([Fix::InfoText { step: *step }, Fix::InfoSkip { step: *step }]),
                "date" | "folders" if field(recipe, *step, "fallback").is_some_and(|f| !f.checked) => {
                    out.push(Fix::DateFallback { step: *step });
                }
                _ if plain_token(token) => {
                    out.extend([Fix::SkipWithout { step: *step, token: token.clone() }, Fix::GoToStep { step: *step }]);
                }
                _ => out.push(Fix::GoToStep { step: *step }),
            }
            out.push(Fix::Exclude);
        }
        Cause::EmptyName => out.extend([Fix::KeepOriginal, Fix::Exclude]),
        Cause::Gone => out.extend([Fix::Rescan, Fix::Drop]),
        Cause::Step { step: Some(step), .. } if *step < recipe.steps.len() => {
            out.extend([Fix::GoToStep { step: *step }, Fix::Exclude]);
        }
        Cause::Group => {}
        Cause::Missing { .. }
        | Cause::Step { .. }
        | Cause::PathTooLong
        | Cause::Folder
        | Cause::NotEnoughSpace
        | Cause::Other => out.push(Fix::Exclude),
    }
    out
}

/// Applies a fix that changes the recipe. Returns the step to show, or
/// `None` when the fix is not about the recipe (or could not be applied).
pub fn apply_to_recipe(fix: &Fix, recipe: &mut Recipe) -> Option<usize> {
    let set =
        |recipe: &mut Recipe, step: usize, key: &str, edit: Edit| recipe_edit::apply(recipe, step, key, edit).ok();
    match fix {
        Fix::MakeSafe => {
            // A step that is there but switched off is turned on, not doubled.
            let off = (0..recipe.steps.len())
                .rev()
                .find(|&i| recipe_edit::kind_of(&recipe.steps[i]) == "sanitize" && !recipe.steps[i].enabled());
            if let Some(i) = off {
                recipe_edit::set_enabled(recipe, i, true);
                return Some(i);
            }
            recipe.steps.push(recipe_edit::new_step("sanitize")?);
            Some(recipe.steps.len() - 1)
        }
        Fix::InfoText { step } => {
            set(recipe, *step, "if_missing", Edit::Choice(2))?;
            set(recipe, *step, "missing_text", Edit::Text("Unknown".into()))?;
            Some(*step)
        }
        Fix::InfoSkip { step } => set(recipe, *step, "if_missing", Edit::Choice(1)).map(|()| *step),
        Fix::DateFallback { step } => set(recipe, *step, "fallback", Edit::Switch(true)).map(|()| *step),
        Fix::SkipWithout { step, token } => {
            // Added to a condition the step already has, never replacing it.
            let before = field(recipe, *step, "when").map(|f| f.value).unwrap_or_default();
            let when = match before.trim() {
                "" => format!("exists({token})"),
                w => format!("({w}) and exists({token})"),
            };
            set(recipe, *step, "when", Edit::Text(when)).map(|()| *step)
        }
        Fix::TellApart { written, .. } => {
            recipe.steps.push(recipe_edit::new_step("insert")?);
            let i = recipe.steps.len() - 1;
            set(recipe, i, "text", Edit::Text(format!(" {{{written}}}")))?;
            Some(i)
        }
        Fix::KeepOriginal => {
            recipe.steps.push(recipe_edit::new_step("set")?);
            let i = recipe.steps.len() - 1;
            set(recipe, i, "text", Edit::Text("{orig.stem}".into()))?;
            set(recipe, i, "when", Edit::Text("stem == ''".into()))?;
            Some(i)
        }
        Fix::Suffix | Fix::PortableOff | Fix::Exclude | Fix::Drop | Fix::Rescan | Fix::GoToStep { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use edict_engine::recipe::parse;

    use super::*;

    fn recipe(steps: &str) -> Recipe {
        parse(&format!("schema = 1\nname = \"t\"\n{steps}")).unwrap().recipe
    }

    fn ids(fixes: &[Fix]) -> Vec<&'static str> {
        fixes.iter().map(Fix::id).collect()
    }

    #[test]
    fn every_cause_but_group_has_a_fix() {
        let r = recipe("[[step]]\ntype = \"case\"\nmode = \"title\"\n");
        let causes = [
            Cause::Clash,
            Cause::UnsafeName,
            Cause::NameTooLong,
            Cause::PathTooLong,
            Cause::Missing { token: "audio.artist".into(), step: Some(0) },
            Cause::Missing { token: "x".into(), step: None },
            Cause::EmptyName,
            Cause::Folder,
            Cause::NotEnoughSpace,
            Cause::Gone,
            Cause::Step { message: "m".into(), step: Some(0) },
            Cause::Step { message: "m".into(), step: Some(9) },
            Cause::Other,
        ];
        for c in causes {
            assert!(!offers(&c, &r, true, 0, None).is_empty(), "{c:?}");
        }
        assert!(offers(&Cause::Group, &r, true, 0, None).is_empty());
    }

    #[test]
    fn offers_follow_the_recipe_and_settings() {
        let r = recipe("[[step]]\ntype = \"info\"\n[[step]]\ntype = \"date\"\nsource = \"taken\"\nfallback = false\n");
        let missing = |step| Cause::Missing { token: "artist".into(), step: Some(step) };
        assert_eq!(ids(&offers(&missing(0), &r, false, 0, None)), ["info_text", "info_skip", "exclude"]);
        assert_eq!(ids(&offers(&missing(1), &r, false, 0, None)), ["date_fallback", "exclude"]);
        assert_eq!(ids(&offers(&Cause::Clash, &r, false, 0, None)), ["suffix", "exclude"]);
        assert_eq!(ids(&offers(&Cause::Clash, &r, false, 2, None)), ["exclude"], "the policy is already on");
        let apart = Some(("parent".to_owned(), "parent".to_owned()));
        assert_eq!(ids(&offers(&Cause::Clash, &r, false, 0, apart)), ["suffix", "tell_apart", "exclude"]);
        assert_eq!(ids(&offers(&Cause::UnsafeName, &r, true, 0, None)), ["make_safe", "portable_off", "exclude"]);
        let safe = recipe("[[step]]\ntype = \"sanitize\"\n");
        assert_eq!(ids(&offers(&Cause::UnsafeName, &safe, false, 0, None)), ["exclude"], "already the last step");
    }

    #[test]
    fn fixes_edit_the_recipe() {
        let text = |r: &Recipe| edict_engine::recipe::save("", r).unwrap();
        // A switched-off safe step is turned on instead of adding a second.
        let mut r =
            recipe("[[step]]\ntype = \"sanitize\"\nenabled = false\n[[step]]\ntype = \"case\"\nmode = \"title\"\n");
        assert_eq!(apply_to_recipe(&Fix::MakeSafe, &mut r), Some(0));
        assert!(r.steps[0].enabled() && r.steps.len() == 2);

        let mut r = recipe("[[step]]\ntype = \"info\"\n");
        assert_eq!(apply_to_recipe(&Fix::InfoText { step: 0 }, &mut r), Some(0));
        assert!(text(&r).contains("if_missing = \"text\"") && text(&r).contains("missing_text = \"Unknown\""));

        // An existing condition is kept.
        let mut r = recipe("[[step]]\ntype = \"insert\"\ntext = \"{audio.disc}-\"\nwhen = \"ext == 'flac'\"\n");
        let fix = Fix::SkipWithout { step: 0, token: "audio.disc".into() };
        assert_eq!(apply_to_recipe(&fix, &mut r), Some(0));
        assert!(text(&r).contains("when = \"(ext == 'flac') and exists(audio.disc)\""), "{}", text(&r));

        let mut r = recipe("[[step]]\ntype = \"clear\"\n");
        let fix = Fix::TellApart { token: "best.date".into(), written: "best.date:%Y-%m-%d %H.%M.%S".into() };
        assert_eq!(apply_to_recipe(&fix, &mut r.clone()), Some(1));
        assert_eq!(apply_to_recipe(&Fix::KeepOriginal, &mut r), Some(1));
        assert!(text(&r).contains("{orig.stem}"));
        assert_eq!(apply_to_recipe(&Fix::Exclude, &mut r), None);
    }
}
