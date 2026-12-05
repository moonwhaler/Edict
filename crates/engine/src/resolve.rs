//! Groups a plan's problems by cause, so a front end can offer one fix for
//! all files that share it.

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
    /// A step failed for another reason.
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
            Problem::Step { message, step } => Cause::Step { message: message.clone(), step: *step },
            Problem::GroupProblem => Cause::Group,
            Problem::NotUnicode | Problem::EscapesRoot | Problem::ParentIsFile | Problem::SameAsSource => Cause::Other,
        }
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
    for (i, row) in plan.rows.iter().enumerate() {
        let RowStatus::Problems { problems } = &row.status else { continue };
        for p in problems {
            let cause = Cause::of(p);
            match out.iter_mut().find(|g| g.cause == cause) {
                Some(g) if g.rows.last() != Some(&i) => g.rows.push(i),
                Some(_) => {}
                None => out.push(Group { cause, rows: vec![i] }),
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
    fn every_problem_kind_has_a_cause() {
        // Compiles only while the match in Cause::of is exhaustive; this
        // checks the pairs a remedy relies on.
        assert_eq!(Cause::of(&Problem::DuplicateTarget { with: vec![1] }), Cause::Clash);
        assert_eq!(Cause::of(&Problem::CopyFolder), Cause::Folder);
        assert_eq!(Cause::of(&Problem::Io { message: "x".into() }), Cause::Gone);
        assert_eq!(Cause::of(&Problem::SameAsSource), Cause::Other);
    }
}
