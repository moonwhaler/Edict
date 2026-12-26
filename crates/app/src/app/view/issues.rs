//! Problems with the recipe as the user reads them: "Step 1, Custom name: …".

use edict_engine::Problem;
use edict_engine::fault::Fault;
use edict_engine::recipe::{Issue, Recipe};
use slint::SharedString;

use crate::messages::{Code, Notice};
use crate::preview::problem_code;
use crate::{Strings, recipe_edit};

/// Where a problem is and what it is, in one line.
pub(in crate::app) fn issue_line(strings: &Strings, recipe: &Recipe, issue: &Issue) -> SharedString {
    let text = Notice::from(&issue.message).text();
    let mut place = place(strings, recipe, &issue.path);
    // Only its name tells which setting is not known.
    if issue.message.fault == Fault::UnknownSetting
        && let Some((_, key)) = issue.path.rsplit_once('.')
    {
        place = format!("{place}, {key}");
    }
    if place.is_empty() { text.into() } else { format!("{place}: {text}").into() }
}

/// The part of the recipe that `path` ("step[0].pattern", "filter.when")
/// points to. A setting that belongs to none is called what the file calls it.
fn place(strings: &Strings, recipe: &Recipe, path: &str) -> String {
    let part = path.split_once('.').map_or(path, |(part, _)| part);
    let (part, index) = match part.split_once('[') {
        Some((part, index)) => (part, index.trim_end_matches(']').parse::<usize>().unwrap_or(0)),
        None => (part, 0),
    };
    let kind = recipe.steps.get(index).map_or("", recipe_edit::kind_of);
    let place = strings.invoke_place(part.into(), index as i32 + 1, kind.into());
    if place.is_empty() { part.to_owned() } else { place.into() }
}

/// What a step reports for one file.
pub(super) fn problem_texts(strings: &Strings, problems: &[Problem]) -> String {
    let texts = problems.iter().map(|p| match p {
        Problem::MissingValue { token, .. } => Notice::new(Code::NoValue, [token]).text(),
        _ => {
            let (kind, arg) = problem_code(p);
            strings.invoke_problem(kind, arg.into()).to_string()
        }
    });
    texts.collect::<Vec<_>>().join(" ")
}
