//! Where an Insert step puts its text, picked in an example's name.

use edict_engine::NameParts;
use edict_engine::steps::{Insert, Position, StepConfig};
use unicode_segmentation::UnicodeSegmentation;

use crate::marks::reads_leftwards;

/// An example's name to pick a place in. Places are counted in letters, 0 is
/// in front of the first one.
#[derive(Debug, PartialEq, Eq)]
pub struct Places {
    pub letters: Vec<String>,
    /// The first and the last place the step can put its text.
    pub first: usize,
    pub last: usize,
    /// Where the text goes; `None` when it goes nowhere in this name.
    pub at: Option<usize>,
}

/// The places in `name`, which is what `step` gets. `None` for other steps, for
/// a name without the part the step edits, and where letters can't be shown one
/// by one because they are read from right to left.
pub fn places(step: &StepConfig, name: &NameParts) -> Option<Places> {
    let StepConfig::Insert(step) = step else { return None };
    let [before, text, after] = step.scope.split(name);
    if text.is_empty() || [&before, &text, &after].into_iter().any(|t| reads_leftwards(t)) {
        return None;
    }
    let first = before.graphemes(true).count();
    let last = first + text.graphemes(true).count();
    let letters = [&before, &text, &after].into_iter().flat_map(|t| t.graphemes(true)).map(str::to_owned).collect();
    Some(Places { letters, first, last, at: step.place_in(&text).map(|at| first + at) })
}

/// Puts the text of `step` after the first `at` of `len` letters. At either end
/// that means before or after every name; in between, a step that counts from
/// the end goes on doing so, and one moved by a key from the end starts to.
/// Returns whether this changes the step.
pub fn pick(step: &mut Insert, at: usize, len: usize, by_key: bool) -> bool {
    let from_end = step.index.map_or(by_key && step.position == Position::End, |i| i < 0);
    let (position, index) = match at {
        0 => (Position::Start, None),
        _ if at >= len => (Position::End, None),
        _ if from_end => (Position::End, Some(at as i64 - len as i64)),
        _ => (Position::End, Some(at as i64)),
    };
    let changes = (step.position, step.index) != (position, index);
    (step.position, step.index) = (position, index);
    changes
}

#[cfg(test)]
mod tests {
    use edict_engine::model::split_name;
    use edict_engine::{ItemKind, NameParts};

    use super::super::tests::recipe;
    use super::*;

    fn insert(settings: &str) -> StepConfig {
        recipe(&format!("[[step]]\ntype = \"insert\"\ntext = \"x\"\n{settings}")).steps.remove(0)
    }

    fn name(file: &str) -> NameParts {
        let (stem, ext) = split_name(file, ItemKind::File);
        NameParts { dir: vec!["Trip".into()], stem, ext, vars: Vec::new() }
    }

    fn range(settings: &str, file: &str) -> Option<(usize, usize, Option<usize>)> {
        places(&insert(settings), &name(file)).map(|p| (p.first, p.last, p.at))
    }

    #[test]
    fn places_are_in_the_part_the_step_edits() {
        assert_eq!(range("", "IMG_1.jpg"), Some((0, 5, Some(5))));
        assert_eq!(range("scope = \"ext\"\nindex = 1", "IMG_1.jpg"), Some((6, 9, Some(7))));
        assert_eq!(range("scope = \"name\"\nindex = -4", "IMG_1.jpg"), Some((0, 9, Some(5))));
        assert_eq!(range("scope = \"path\"\nposition = \"start\"", "IMG_1.jpg"), Some((0, 10, Some(0))));
        assert_eq!(range("scope = \"ext\"", "README"), None);
        assert_eq!(places(&recipe("[[step]]\ntype = \"clean\"\n").steps[0], &name("a.txt")), None);
    }

    #[test]
    fn a_letter_is_what_people_see_as_one() {
        let letters = |file: &str| places(&insert(""), &name(file)).unwrap().letters;
        assert_eq!(letters("cafe\u{301}.x"), ["c", "a", "f", "e\u{301}", ".", "x"]);
        assert_eq!(letters("千と👨‍👩‍👧‍👦👍🏽"), ["千", "と", "👨‍👩‍👧‍👦", "👍🏽"]);
        assert_eq!(letters("Мой й"), ["М", "о", "й", " ", "й"]);
        assert_eq!(range("", "חופשה 1.jpg"), None);
    }

    #[test]
    fn a_picked_place_is_written_the_way_the_step_counts() {
        let picked = |settings: &str, at: usize| {
            let StepConfig::Insert(mut step) = insert(settings) else { unreachable!() };
            let changed = pick(&mut step, at, 5, false);
            (step.position, step.index, changed)
        };
        assert_eq!(picked("", 3), (Position::End, Some(3), true));
        assert_eq!(picked("", 0), (Position::Start, None, true));
        assert_eq!(picked("", 5), (Position::End, None, false));
        assert_eq!(picked("index = 2", 2), (Position::End, Some(2), false));
        assert_eq!(picked("index = -1", 3), (Position::End, Some(-2), true));
        assert_eq!(picked("index = -1", 5), (Position::End, None, true));
        assert_eq!(picked("index = -1", 0), (Position::Start, None, true));
    }
}
