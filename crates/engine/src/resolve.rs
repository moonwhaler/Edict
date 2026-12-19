//! Groups a plan's problems by cause, so a front end can offer one fix for
//! all files that share it.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use crate::plan::{Plan, RowStatus};
use crate::problem::Problem;

/// Why a group of rows can't be renamed: problem kinds that share a remedy,
/// told apart by what the remedy needs to know.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Cause {
    /// Several files get the same new name, or the name is taken on disk.
    Clash,
    /// A forbidden character, a reserved name, or a trailing dot or space.
    UnsafeName,
    NameTooLong,
    PathTooLong,
    /// A step needed a value the file doesn't have.
    Missing {
        token: String,
        step: Option<usize>,
    },
    EmptyName,
    /// Folders can't take part in this move or copy.
    Folder,
    NotEnoughSpace,
    /// The file is gone or can't be read.
    Gone,
    /// A step failed for another reason. Values from the file are left out of
    /// the message (`"…" is not a number`), so files that fail alike share it.
    Step {
        message: String,
        step: Option<usize>,
    },
    /// Another file of the same group has a problem.
    Group,
    /// Nothing but leaving the file out helps.
    Other,
}

impl Cause {
    pub fn of(p: &Problem) -> Cause {
        match p {
            Problem::DuplicateTarget { .. } | Problem::TargetExists => Cause::Clash,
            Problem::InvalidChar { .. } | Problem::ReservedName { .. } | Problem::TrailingDotOrSpace => {
                Cause::UnsafeName
            }
            Problem::NameTooLong { .. } => Cause::NameTooLong,
            Problem::PathTooLong { .. } => Cause::PathTooLong,
            Problem::MissingValue { token, step } => Cause::Missing { token: token.clone(), step: *step },
            Problem::EmptyName => Cause::EmptyName,
            Problem::DirMove | Problem::OtherDevice | Problem::CopyFolder => Cause::Folder,
            Problem::NotEnoughSpace { .. } => Cause::NotEnoughSpace,
            Problem::SourceMissing | Problem::Io { .. } => Cause::Gone,
            Problem::Step { message, step } => Cause::Step { message: without_value(message), step: *step },
            Problem::GroupProblem => Cause::Group,
            Problem::NotUnicode | Problem::EscapesRoot | Problem::ParentIsFile | Problem::SameAsSource => Cause::Other,
        }
    }
}

/// `message` with `…` for what is between its first and last quote. File names
/// may contain quotes themselves.
fn without_value(message: &str) -> String {
    match (message.find('"'), message.rfind('"')) {
        (Some(a), Some(b)) if a < b => format!("{}…{}", &message[..=a], &message[b..]),
        _ => message.to_owned(),
    }
}

/// The rows (indexes into `Plan::rows`) that share one cause.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub cause: Cause,
    pub rows: Vec<usize>,
}

/// Every cause in the plan with its rows, the cause with most rows first.
/// A row with several problems appears in each of their groups.
pub fn groups(plan: &Plan) -> Vec<Group> {
    let mut out: Vec<Group> = Vec::new();
    let mut index: HashMap<Cause, usize> = HashMap::new();
    for (i, row) in plan.rows.iter().enumerate() {
        let RowStatus::Problems { problems } = &row.status else { continue };
        for p in problems {
            match index.entry(Cause::of(p)) {
                Entry::Occupied(at) => {
                    let rows = &mut out[*at.get()].rows;
                    if rows.last() != Some(&i) {
                        rows.push(i);
                    }
                }
                Entry::Vacant(at) => {
                    out.push(Group { cause: at.key().clone(), rows: vec![i] });
                    at.insert(out.len() - 1);
                }
            }
        }
    }
    // Stable: equal sizes keep the order the problems appear in the list.
    out.sort_by_key(|g| std::cmp::Reverse(g.rows.len()));
    out
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::plan::Row;

    fn row(problems: Vec<Problem>) -> Row {
        let status = if problems.is_empty() { RowStatus::Ok } else { RowStatus::Problems { problems } };
        Row { source: PathBuf::from("a"), target: None, final_path: None, status }
    }

    #[test]
    fn rows_are_grouped_by_cause_largest_first() {
        let missing = |t: &str| Problem::MissingValue { token: t.into(), step: Some(0) };
        let plan = Plan {
            rows: vec![
                row(vec![Problem::TargetExists]),
                row(vec![missing("artist")]),
                row(vec![]),
                row(vec![missing("artist"), Problem::InvalidChar { ch: ':' }, Problem::TrailingDotOrSpace]),
                row(vec![missing("album")]),
            ],
            ops: Vec::new(),
        };
        let g = groups(&plan);
        assert_eq!(g[0], Group { cause: Cause::Missing { token: "artist".into(), step: Some(0) }, rows: vec![1, 3] });
        let unsafe_names = g.iter().find(|g| g.cause == Cause::UnsafeName).unwrap();
        assert_eq!(unsafe_names.rows, [3], "two problems of one cause count the row once");
        assert_eq!(g.len(), 4);
    }

    #[test]
    fn step_errors_are_one_group_whatever_the_value() {
        let step = |message: &str, step| Problem::Step { message: message.into(), step: Some(step) };
        let plan = Plan {
            rows: vec![
                row(vec![step("cannot pad \"IMG\": not a number", 0)]),
                row(vec![step("cannot pad \"a \"b\" c\": not a number", 0)]),
                row(vec![step("cannot pad \"IMG\": not a number", 1)]),
                row(vec![step("roman: \"IMG\" is not a number", 0)]),
            ],
            ops: Vec::new(),
        };
        let g = groups(&plan);
        assert_eq!(g.len(), 3, "{g:?}");
        assert_eq!(g[0].rows, [0, 1]);
        assert_eq!(g[0].cause, Cause::Step { message: "cannot pad \"…\": not a number".into(), step: Some(0) });
    }

    #[test]
    fn many_causes_are_grouped_quickly() {
        let problem = |i: usize| Problem::MissingValue { token: format!("t{i}"), step: None };
        let plan = Plan { rows: (0..100_000).map(|i| row(vec![problem(i)])).collect(), ops: Vec::new() };
        let start = std::time::Instant::now();
        assert_eq!(groups(&plan).len(), 100_000);
        assert!(start.elapsed() < std::time::Duration::from_secs(5), "{:?}", start.elapsed());
    }

    #[test]
    fn every_problem_kind_has_a_cause() {
        // Compiles only while the match in Cause::of is exhaustive; this
        // checks the pairs a remedy relies on.
        assert_eq!(Cause::of(&Problem::DuplicateTarget { first: 0, others: 1 }), Cause::Clash);
        assert_eq!(Cause::of(&Problem::CopyFolder), Cause::Folder);
        assert_eq!(Cause::of(&Problem::Io { message: "x".into() }), Cause::Gone);
        assert_eq!(Cause::of(&Problem::SameAsSource), Cause::Other);
    }
}
