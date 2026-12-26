use serde::Serialize;

use crate::fault::{Fault, IoFault};

/// Why a row cannot be renamed. Any problem blocks the run unless a conflict
/// policy removes or fixes the row first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Problem {
    #[error("name is not valid Unicode")]
    NotUnicode,
    #[error("name is empty")]
    EmptyName,
    #[error("name contains the character {ch:?}")]
    InvalidChar { ch: char },
    #[error("\"{name}\" is a reserved name on Windows")]
    ReservedName { name: String },
    #[error("name ends with a dot or a space")]
    TrailingDotOrSpace,
    #[error("name is too long ({len} > {max})")]
    NameTooLong { len: usize, max: usize },
    #[error("path is too long ({len} > {max})")]
    PathTooLong { len: usize, max: usize },
    #[error("target leaves the folder it belongs to")]
    EscapesRoot,
    #[error("folders can only be renamed in place")]
    DirMove,
    /// `first` is the first row with this target, `others` how many rows
    /// besides this one have it.
    #[error("same target as {others} other item(s)")]
    DuplicateTarget { first: usize, others: usize },
    #[error("target already exists")]
    TargetExists,
    #[error("a parent of the target is a file")]
    ParentIsFile,
    #[error("target is on another drive or device")]
    OtherDevice,
    #[error("source no longer exists")]
    SourceMissing,
    #[error("{message}")]
    Io { message: IoFault },
    #[error("missing value: {token}")]
    MissingValue {
        token: String,
        /// The recipe step that needed the value (none for the file filter).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<usize>,
    },
    #[error("{message}")]
    Step {
        message: Fault,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<usize>,
    },
    #[error("another file of this group has a problem")]
    GroupProblem,
    #[error("folders can't be copied")]
    CopyFolder,
    #[error("the copy would have the same path as the original")]
    SameAsSource,
    #[error("not enough free space on the target drive ({needed} bytes needed, {available} free)")]
    NotEnoughSpace { needed: u64, available: u64 },
}

impl Problem {
    /// Problems a conflict policy (skip / suffix) may resolve.
    pub fn is_conflict(&self) -> bool {
        matches!(self, Problem::DuplicateTarget { .. } | Problem::TargetExists)
    }

    pub(crate) fn io(err: &std::io::Error) -> Self {
        Problem::Io { message: err.into() }
    }
}
