//! What can be wrong with a recipe, a template or a file, as codes with their
//! arguments. `Display` gives the English text of the command line; a front
//! end can word each one itself.

use std::fmt;
use std::io;

use serde::{Serialize, Serializer};

use crate::recipe::SCHEMA;

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, thiserror::Error)]
pub enum Fault {
    // Settings of steps.
    #[error("enter the text to swap around")]
    NoSwapText,
    #[error("enter the text that separates the parts")]
    NoSeparator,
    #[error("enter the text to look for in the name")]
    NoAnchor,
    #[error("the length must be at least 1")]
    LengthZero,
    #[error("use 1 to 12 digits")]
    Digits,
    #[error("the increment can't be 0")]
    IncrementZero,
    #[error("use 1 for the first match, -1 for the last")]
    OccurrenceZero,
    #[error("contains a character that is not allowed in names")]
    CharNotAllowed,
    #[error("a folder name can't contain / or \\")]
    SlashInFolder,
    #[error("\"/\" only creates folders with scope = \"path\"")]
    SlashOutsidePath,
    #[error("a date format can't contain {{ or }}")]
    DateFormatBraces,
    #[error("a date format needs at least one %-code, e.g. %Y-%m-%d")]
    DateFormatPlain,
    #[error("invalid date format: {0}")]
    DateFormat(String),
    #[error("invalid regular expression: {0}")]
    Regex(String),
    #[error("name what to keep, like (?<title>.+)")]
    NoNamedGroup,
    #[error("the search pattern has no group {0} (write $$ for a dollar sign)")]
    UnknownGroup(String),
    #[error("\"{0}\" is the same for every file; use \"folder\" or a value like {{parent}}")]
    ConstantReset(String),

    // Settings of the recipe.
    #[error("use letters, digits and _ only")]
    NotAnIdentifier,
    #[error("\"{0}\" is defined twice")]
    DefinedTwice(String),
    #[error("the default counter is defined twice")]
    DefaultCounterTwice,
    #[error("must be a number")]
    DefaultNotANumber,
    #[error("must not be 0")]
    Zero,
    #[error("a lookup table needs a name")]
    UnnamedTable,
    #[error("save the recipe before using a lookup file (its path is relative to the recipe)")]
    UnsavedRecipe,
    #[error("{path}: {why}")]
    File { path: String, why: IoFault },
    #[error("{path}: {why}")]
    Csv { path: String, why: String },
    #[error("{path}: line {line} needs two columns")]
    OneColumn { path: String, line: usize },
    #[error("unknown sort key \"{0}\"")]
    UnknownSortKey(String),
    #[error("invalid pattern \"{pattern}\": {why}")]
    Glob { pattern: String, why: String },
    #[error("only {{$parameters}} can be used in the destination")]
    ValueInDestination,
    #[error("{0}")]
    Destination(IoFault),
    #[error("written for format {0}, this version supports {SCHEMA}")]
    NewerFormat(u32),
    #[error("unknown setting")]
    UnknownSetting,
    #[error("unknown step type \"{0}\"")]
    UnknownStep(String),
    /// The recipe as a whole can't be read.
    #[error("{0}")]
    NotARecipe(String),

    // What templates and conditions refer to.
    /// `meant` is the closest value there is.
    #[error("unknown token \"{name}\"")]
    UnknownToken { name: String, meant: Option<String> },
    #[error("unknown parameter \"${0}\"")]
    UnknownParam(String),
    #[error("unknown counter \"n.{0}\"")]
    UnknownCounter(String),
    #[error("unknown lookup table \"{0}\"")]
    UnknownTable(String),
    #[error("unknown field \"{0}\"")]
    UnknownField(String),
    #[error("unknown filter \"{0}\"")]
    UnknownFilter(String),
    #[error("{name} expects {signature}")]
    FilterArguments { name: &'static str, signature: &'static str },
    #[error("counters can't be used here: numbers are given after filtering")]
    CounterInFilter,
    #[error("counters can't be used here: this decides which number a file gets")]
    CounterInNumbering,
    #[error("extracted parts can't be used here: this is checked before the steps run")]
    PartBeforeSteps,
    #[error(transparent)]
    Syntax(#[from] Syntax),
    /// The condition of a step can't be read.
    #[error("condition: {0}")]
    Condition(Box<Fault>),

    // Values of a file.
    #[error("missing value: {0}")]
    Missing(String),
    #[error("cannot pad \"{0}\": not a number")]
    CannotPad(String),
    #[error("\"{0}\" is not a number")]
    NotANumber(String),
    #[error("\"{0}\" does not start with a number")]
    NoLeadingNumber(String),
    #[error("\"{0}\" is not a date")]
    NotADate(String),
    #[error("unreadable date \"{0}\", write it like 2024-07-31")]
    UnreadableDate(String),
    #[error(":auto only applies to counters")]
    AutoWithoutCounter,
    #[error("no number for this file")]
    NoNumber,
    #[error("{filter}: {fault}")]
    Filter { filter: String, fault: Box<Fault> },
}

/// Why a template or a condition can't be read.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, thiserror::Error)]
pub enum Syntax {
    #[error("unclosed {{ (write {{{{ for a literal {{)")]
    Unclosed,
    #[error("unmatched }} (write }}}} for a literal }})")]
    Unmatched,
    #[error("{{ inside an expression")]
    Nested,
    #[error("unterminated text")]
    OpenText,
    #[error("empty expression")]
    Empty,
    #[error("empty condition")]
    EmptyCondition,
    #[error("unexpected text")]
    Unexpected,
    #[error("unexpected text (expected and, or, or the end)")]
    UnexpectedInCondition,
    #[error("unexpected character {0:?}")]
    UnexpectedChar(char),
    #[error("expected {0}")]
    Expected(Expected),
    #[error("expected a value before \"{0}\"")]
    ValueBefore(String),
    #[error("expected ?? (fallback)")]
    SingleQuestionMark,
    #[error("use == to compare")]
    SingleEquals,
    #[error("use not or != (a single ! is not allowed)")]
    SingleExclamation,
    #[error("invalid number")]
    Number,
    #[error("number too large")]
    NumberTooLarge,
    #[error("width too large (max 64)")]
    WidthTooLarge,
    #[error("empty format after :")]
    EmptyFormat,
    #[error("unknown format \"{0}\" (use digits like 02, auto, or a date format like %Y-%m-%d)")]
    UnknownFormat(String),
    #[error("counters are written {{n}} or {{n.name}}")]
    CounterName,
    #[error("arguments are 'text' or numbers")]
    Argument,
    #[error("a list needs \"in\" before it")]
    ListWithoutIn,
    #[error("a list can only follow in")]
    ListAsValue,
    #[error("in expects a list, e.g. ext in ['jpg', 'png']")]
    InWithoutList,
    #[error("only values can be compared")]
    NotComparable,
}

/// What a template or a condition lacks at some place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, thiserror::Error)]
pub enum Expected {
    #[error("a token, $parameter, text or number")]
    Value,
    #[error("a name after .")]
    Name,
    #[error("a parameter name after $")]
    Parameter,
    #[error("a filter name after |")]
    Filter,
    #[error("a token name")]
    Token,
    #[error("an argument")]
    Argument,
    #[error(")")]
    ArgumentsEnd,
    #[error(", or )")]
    NextArgument,
    #[error(".. in slice, e.g. [0..8]")]
    SliceRange,
    #[error("] to close the slice")]
    SliceEnd,
    #[error(") to close (")]
    GroupEnd,
    #[error(") after the token name")]
    ExistsEnd,
    #[error(", or ] in the list")]
    NextInList,
}

impl From<Expected> for Fault {
    fn from(what: Expected) -> Self {
        Syntax::Expected(what).into()
    }
}

impl Fault {
    pub(crate) fn regex(error: &regex::Error) -> Self {
        Self::Regex(error.to_string())
    }

    /// The fault with `…` for a value of the file, so that files that fail
    /// alike share it.
    pub fn without_value(&self) -> Self {
        let any = || "…".to_owned();
        match self {
            Self::CannotPad(_) => Self::CannotPad(any()),
            Self::NotANumber(_) => Self::NotANumber(any()),
            Self::NoLeadingNumber(_) => Self::NoLeadingNumber(any()),
            Self::NotADate(_) => Self::NotADate(any()),
            Self::UnreadableDate(_) => Self::UnreadableDate(any()),
            Self::Filter { filter, fault } => {
                Self::Filter { filter: filter.clone(), fault: Box::new(fault.without_value()) }
            }
            other => other.clone(),
        }
    }
}

/// A fault and where in the text of a setting it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub fault: Fault,
    /// The position of the character, counted from 1.
    pub at: Option<usize>,
}

impl From<Fault> for Message {
    fn from(fault: Fault) -> Self {
        Self { fault, at: None }
    }
}

impl fmt::Display for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.fault)?;
        if let Some(at) = self.at {
            write!(f, " (at position {at})")?;
        }
        if let Fault::UnknownToken { meant: Some(meant), .. } = &self.fault {
            write!(f, "; did you mean \"{meant}\"?")?;
        }
        Ok(())
    }
}

/// Why Edict itself refuses to touch a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, thiserror::Error)]
pub enum Refusal {
    #[error("the file changed since the preview")]
    Changed,
    /// Another file has the name the run gave.
    #[error("the file was replaced since the rename")]
    Replaced,
    #[error("can't move across drives here (the target is on another drive or mount)")]
    OtherDrive,
    #[error("the copy is incomplete")]
    CopyIncomplete,
    #[error("the copy differs from the original")]
    CopyDiffers,
    #[error("the copy was changed since it was made; it was kept")]
    CopyChanged,
    #[error("the original is gone; the copy was kept")]
    OriginalGone,
    #[error("the original changed while it was being moved; both files were kept")]
    MoveOriginalChanged,
    #[error("the copy changed before the move was finished; the original was kept")]
    MoveCopyChanged,
    #[error("only files and links can be copied")]
    NotCopyable,
    #[error("not a regular file")]
    NotAFile,
    #[error("another rename run is in progress")]
    RunInProgress,
}

impl Refusal {
    /// The refusal `error` was made from.
    pub fn of(error: &io::Error) -> Option<Self> {
        error.get_ref()?.downcast_ref().copied()
    }
}

impl From<Refusal> for io::Error {
    fn from(refusal: Refusal) -> Self {
        let kind = match refusal {
            Refusal::OtherDrive => io::ErrorKind::CrossesDevices,
            Refusal::NotCopyable => io::ErrorKind::Unsupported,
            Refusal::NotAFile => io::ErrorKind::InvalidInput,
            Refusal::RunInProgress => io::ErrorKind::WouldBlock,
            _ => io::ErrorKind::InvalidData,
        };
        io::Error::new(kind, refusal)
    }
}

/// An I/O error that can be kept, compared and worded.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, thiserror::Error)]
#[error("{text}")]
pub struct IoFault {
    pub kind: io::ErrorKind,
    pub refusal: Option<Refusal>,
    pub text: String,
}

impl From<&io::Error> for IoFault {
    fn from(error: &io::Error) -> Self {
        Self { kind: error.kind(), refusal: Refusal::of(error), text: error.to_string() }
    }
}

/// Serialised as the English text.
macro_rules! serialize_text {
    ($($type:ty),*) => {$(
        impl Serialize for $type {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.collect_str(self)
            }
        }
    )*};
}

serialize_text!(Fault, Message, IoFault);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_tells_where_and_what_was_meant() {
        let fault = Fault::UnknownToken { name: "stme".into(), meant: Some("stem".into()) };
        let message = Message { fault, at: Some(2) };
        let text = "unknown token \"stme\" (at position 2); did you mean \"stem\"?";
        assert_eq!(message.to_string(), text);
        assert_eq!(serde_json::to_value(&message).unwrap(), text);
        assert_eq!(Message::from(Fault::Zero).to_string(), "must not be 0");
        assert_eq!(Fault::from(Syntax::Unclosed).to_string(), "unclosed { (write {{ for a literal {)");
        assert_eq!(Fault::from(Expected::SliceEnd).to_string(), "expected ] to close the slice");
    }

    #[test]
    fn a_refusal_is_found_in_its_error() {
        let error = io::Error::from(Refusal::Replaced);
        assert_eq!(Refusal::of(&error), Some(Refusal::Replaced));
        assert_eq!(IoFault::from(&error).to_string(), "the file was replaced since the rename");
        assert_eq!(Refusal::of(&io::Error::from(io::ErrorKind::NotFound)), None);
    }

    #[test]
    fn values_of_the_file_are_left_out() {
        let inner = Box::new(Fault::NotANumber("a \"b\"".into()));
        let fault = Fault::Filter { filter: "roman".into(), fault: inner };
        assert_eq!(fault.without_value().to_string(), "roman: \"…\" is not a number");
        let unknown = Fault::UnknownFilter("x".into());
        assert_eq!(unknown.without_value(), unknown);
    }
}
