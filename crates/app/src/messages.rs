//! What went wrong, for the user. The engine reports faults as codes with
//! arguments; here each one becomes a [`Notice`], whose text in the user's
//! language is `Strings.issue` in the UI. Only what the system, a pattern or a
//! recipe file's syntax reports in its own words is shown as it is.

use std::cell::RefCell;
use std::io::{self, ErrorKind};

use edict_engine::fault::{Fault, IoFault, Message, Refusal, Syntax};
use edict_engine::recipe::RecipeError;
use edict_engine::recover::UndoError;

/// Defines the codes with their names in the UI.
macro_rules! codes {
    ($($code:ident = $id:literal,)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Code {
            $($code,)*
        }

        impl Code {
            #[cfg(test)]
            const ALL: &[Code] = &[$(Code::$code,)*];

            pub fn id(self) -> &'static str {
                match self {
                    $(Code::$code => $id,)*
                }
            }
        }
    };
}

codes! {
    // Settings of steps and of the recipe.
    SwapText = "swap_text",
    Separator = "separator",
    Anchor = "anchor",
    MinLength = "min_length",
    Digits = "digits",
    Increment = "increment",
    Occurrence = "occurrence",
    BadChar = "bad_char",
    FolderChars = "folder_chars",
    SlashOutsidePath = "slash_outside_path",
    DateBraces = "date_braces",
    DatePlain = "date_plain",
    BadDateFormat = "bad_date_format",
    BadRegex = "bad_regex",
    NamedGroup = "named_group",
    UnknownGroup = "unknown_group",
    ConstantReset = "constant_reset",
    Identifier = "identifier",
    Twice = "twice",
    CounterTwice = "counter_twice",
    WholeNumber = "whole_number",
    NotZero = "not_zero",
    PadRange = "pad_range",
    AtLeast = "at_least",
    AtMost = "at_most",
    NotOneOf = "not_one_of",
    WritePairs = "write_pairs",
    NotAccepted = "not_accepted",
    TableName = "table_name",
    UnsavedRecipe = "unsaved_recipe",
    NoFile = "no_file",
    UnreadableFile = "unreadable_file",
    NotUtf8 = "not_utf8",
    OneColumn = "one_column",
    UnknownSort = "unknown_sort",
    BadGlob = "bad_glob",
    ValueInDestination = "value_in_destination",
    NewerFormat = "newer_format",
    UnknownSetting = "unknown_setting",
    UnknownStep = "unknown_step",

    // Values, and how they are written.
    UnknownToken = "unknown_token",
    UnknownParameter = "unknown_parameter",
    UnknownCounter = "unknown_counter",
    UnknownTable = "unknown_table",
    UnknownField = "unknown_field",
    UnknownFilter = "unknown_filter",
    FilterArguments = "filter_arguments",
    NoCounters = "no_counters",
    NoParts = "no_parts",
    Unclosed = "unclosed",
    Unmatched = "unmatched",
    Nested = "nested",
    OpenText = "open_text",
    EmptyValue = "empty_value",
    EmptyCondition = "empty_condition",
    Unexpected = "unexpected",
    Incomplete = "incomplete",
    UseEquals = "use_equals",
    UseNot = "use_not",
    NumberTooLarge = "number_too_large",
    UnknownFormat = "unknown_format",
    CounterName = "counter_name",
    BadArgument = "bad_argument",
    InNeedsList = "in_needs_list",
    NotComparable = "not_comparable",

    // Values of a file.
    NoValue = "no_value",
    CannotPad = "cannot_pad",
    NotANumber = "not_a_number",
    NoLeadingNumber = "no_leading_number",
    NotADate = "not_a_date",
    UnreadableDate = "unreadable_date",
    AutoWithoutCounter = "auto_without_counter",
    NoNumber = "no_number",

    // Files and runs.
    FileChanged = "file_changed",
    FileReplaced = "file_replaced",
    OtherDrive = "other_drive",
    CopyIncomplete = "copy_incomplete",
    CopyDiffers = "copy_differs",
    CopyChanged = "copy_changed",
    OriginalGone = "original_gone",
    MoveOriginalChanged = "move_original_changed",
    MoveCopyChanged = "move_copy_changed",
    NotCopyable = "not_copyable",
    NotAFile = "not_a_file",
    RunInProgress = "run_in_progress",
    Gone = "gone",
    NotAllowed = "not_allowed",
    NameTaken = "name_taken",
    DriveFull = "drive_full",
    ReadOnly = "read_only",
    InUse = "in_use",
    InterruptedFirst = "interrupted_first",
    NotInterrupted = "not_interrupted",
    NothingToUndo = "nothing_to_undo",
    AlreadyUndone = "already_undone",

    // Words of the system or of a library.
    AsReported = "as_reported",
}

/// Something to tell the user, not yet in a language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub code: Code,
    pub args: [String; 2],
    /// Where in the typed text it is, counted from 1.
    pub at: Option<usize>,
}

impl Notice {
    pub fn new<const N: usize>(code: Code, given: [&str; N]) -> Self {
        let mut args = [String::new(), String::new()];
        for (arg, text) in args.iter_mut().zip(given) {
            text.clone_into(arg);
        }
        Self { code, args, at: None }
    }

    /// In the user's language; the code while there is no window.
    pub fn text(&self) -> String {
        TRANSLATE
            .with(|t| t.borrow().as_ref().map(|f| f(self)))
            .unwrap_or_else(|| format!("{:?} {:?}", self.code, self.args))
    }
}

/// Several notices about one setting, as one text.
pub fn texts(notices: &[Notice]) -> String {
    notices.iter().map(Notice::text).collect::<Vec<_>>().join(" ")
}

type Translate = Box<dyn Fn(&Notice) -> String>;

thread_local! {
    /// Set by the app once the window exists.
    static TRANSLATE: RefCell<Option<Translate>> = const { RefCell::new(None) };
}

pub fn set_translator(f: Translate) {
    TRANSLATE.with(|t| *t.borrow_mut() = Some(f));
}

impl From<Code> for Notice {
    fn from(code: Code) -> Self {
        Self::new(code, [])
    }
}

impl From<&Message> for Notice {
    fn from(message: &Message) -> Self {
        let mut notice = Self::from(&message.fault);
        // The other faults name what they are about.
        if matches!(message.fault, Fault::Syntax(_)) {
            notice.at = message.at;
        }
        notice
    }
}

impl From<&Fault> for Notice {
    fn from(fault: &Fault) -> Self {
        let new = |code, arg: &str| Self::new(code, [arg]);
        match fault {
            Fault::NoSwapText => Code::SwapText.into(),
            Fault::NoSeparator => Code::Separator.into(),
            Fault::NoAnchor => Code::Anchor.into(),
            Fault::LengthZero => Code::MinLength.into(),
            Fault::Digits => Code::Digits.into(),
            Fault::IncrementZero => Code::Increment.into(),
            Fault::OccurrenceZero => Code::Occurrence.into(),
            Fault::CharNotAllowed => Code::BadChar.into(),
            Fault::SlashInFolder => Code::FolderChars.into(),
            Fault::SlashOutsidePath => Code::SlashOutsidePath.into(),
            Fault::DateFormatBraces => Code::DateBraces.into(),
            Fault::DateFormatPlain => Code::DatePlain.into(),
            Fault::DateFormat(why) => new(Code::BadDateFormat, why),
            Fault::Regex(why) => new(Code::BadRegex, why),
            Fault::NoNamedGroup => Code::NamedGroup.into(),
            Fault::UnknownGroup(group) => new(Code::UnknownGroup, group),
            Fault::ConstantReset(value) => new(Code::ConstantReset, value),
            Fault::NotAnIdentifier => Code::Identifier.into(),
            Fault::DefinedTwice(name) => new(Code::Twice, name),
            Fault::DefaultCounterTwice => Code::CounterTwice.into(),
            Fault::DefaultNotANumber => Code::WholeNumber.into(),
            Fault::Zero => Code::NotZero.into(),
            Fault::UnnamedTable => Code::TableName.into(),
            Fault::UnsavedRecipe => Code::UnsavedRecipe.into(),
            Fault::File { path, why } => match why.kind {
                ErrorKind::NotFound => new(Code::NoFile, path),
                ErrorKind::InvalidData => new(Code::NotUtf8, path),
                _ => Self::new(Code::UnreadableFile, [path, &why.text]),
            },
            Fault::Csv { path, why } => Self::new(Code::UnreadableFile, [path, why]),
            Fault::OneColumn { path, line } => Self::new(Code::OneColumn, [path, &line.to_string()]),
            Fault::UnknownSortKey(key) => new(Code::UnknownSort, key),
            Fault::Glob { pattern, why } => Self::new(Code::BadGlob, [pattern, why]),
            Fault::ValueInDestination => Code::ValueInDestination.into(),
            Fault::Destination(why) => why.into(),
            Fault::NewerFormat(_) => Code::NewerFormat.into(),
            Fault::UnknownSetting => Code::UnknownSetting.into(),
            Fault::UnknownStep(_) => Code::UnknownStep.into(),
            Fault::NotARecipe(why) => new(Code::AsReported, why),
            Fault::UnknownToken { name, meant } => {
                Self::new(Code::UnknownToken, [name, meant.as_deref().unwrap_or_default()])
            }
            Fault::UnknownParam(name) => new(Code::UnknownParameter, name),
            Fault::UnknownCounter(name) => new(Code::UnknownCounter, name),
            Fault::UnknownTable(name) => new(Code::UnknownTable, name),
            Fault::UnknownField(name) => new(Code::UnknownField, name),
            Fault::UnknownFilter(name) => new(Code::UnknownFilter, name),
            Fault::FilterArguments { signature, .. } => new(Code::FilterArguments, signature),
            Fault::CounterInFilter | Fault::CounterInNumbering => Code::NoCounters.into(),
            Fault::PartBeforeSteps => Code::NoParts.into(),
            Fault::Syntax(syntax) => syntax.into(),
            Fault::Condition(fault) | Fault::Filter { fault, .. } => (&**fault).into(),
            Fault::Missing(token) => new(Code::NoValue, token),
            Fault::CannotPad(value) => new(Code::CannotPad, value),
            Fault::NotANumber(value) => new(Code::NotANumber, value),
            Fault::NoLeadingNumber(value) => new(Code::NoLeadingNumber, value),
            Fault::NotADate(value) => new(Code::NotADate, value),
            Fault::UnreadableDate(value) => new(Code::UnreadableDate, value),
            Fault::AutoWithoutCounter => Code::AutoWithoutCounter.into(),
            Fault::NoNumber => Code::NoNumber.into(),
        }
    }
}

impl From<&Syntax> for Notice {
    fn from(syntax: &Syntax) -> Self {
        match syntax {
            Syntax::Unclosed => Code::Unclosed.into(),
            Syntax::Unmatched => Code::Unmatched.into(),
            Syntax::Nested => Code::Nested.into(),
            Syntax::OpenText => Code::OpenText.into(),
            Syntax::Empty => Code::EmptyValue.into(),
            Syntax::EmptyCondition => Code::EmptyCondition.into(),
            Syntax::Unexpected | Syntax::UnexpectedInCondition | Syntax::UnexpectedChar(_) => Code::Unexpected.into(),
            Syntax::Expected(_) | Syntax::ValueBefore(_) | Syntax::SingleQuestionMark | Syntax::EmptyFormat => {
                Code::Incomplete.into()
            }
            Syntax::SingleEquals => Code::UseEquals.into(),
            Syntax::SingleExclamation => Code::UseNot.into(),
            Syntax::Number | Syntax::NumberTooLarge | Syntax::WidthTooLarge => Code::NumberTooLarge.into(),
            Syntax::UnknownFormat(format) => Self::new(Code::UnknownFormat, [format]),
            Syntax::CounterName => Code::CounterName.into(),
            Syntax::Argument => Code::BadArgument.into(),
            Syntax::ListWithoutIn | Syntax::ListAsValue | Syntax::InWithoutList => Code::InNeedsList.into(),
            Syntax::NotComparable => Code::NotComparable.into(),
        }
    }
}

impl From<Refusal> for Notice {
    fn from(refusal: Refusal) -> Self {
        let code = match refusal {
            Refusal::Changed => Code::FileChanged,
            Refusal::Replaced => Code::FileReplaced,
            Refusal::OtherDrive => Code::OtherDrive,
            Refusal::CopyIncomplete => Code::CopyIncomplete,
            Refusal::CopyDiffers => Code::CopyDiffers,
            Refusal::CopyChanged => Code::CopyChanged,
            Refusal::OriginalGone => Code::OriginalGone,
            Refusal::MoveOriginalChanged => Code::MoveOriginalChanged,
            Refusal::MoveCopyChanged => Code::MoveCopyChanged,
            Refusal::NotCopyable => Code::NotCopyable,
            Refusal::NotAFile => Code::NotAFile,
            Refusal::RunInProgress => Code::RunInProgress,
        };
        code.into()
    }
}

impl From<&IoFault> for Notice {
    fn from(fault: &IoFault) -> Self {
        if let Some(refusal) = fault.refusal {
            return refusal.into();
        }
        match fault.kind {
            ErrorKind::NotFound => Code::Gone.into(),
            ErrorKind::PermissionDenied => Code::NotAllowed.into(),
            ErrorKind::AlreadyExists => Code::NameTaken.into(),
            ErrorKind::StorageFull | ErrorKind::QuotaExceeded => Code::DriveFull.into(),
            ErrorKind::ReadOnlyFilesystem => Code::ReadOnly.into(),
            ErrorKind::ResourceBusy | ErrorKind::ExecutableFileBusy => Code::InUse.into(),
            _ => Self::new(Code::AsReported, [&fault.text]),
        }
    }
}

impl From<&io::Error> for Notice {
    fn from(error: &io::Error) -> Self {
        (&IoFault::from(error)).into()
    }
}

impl From<io::Error> for Notice {
    fn from(error: io::Error) -> Self {
        (&error).into()
    }
}

impl From<UndoError> for Notice {
    fn from(error: UndoError) -> Self {
        match error {
            UndoError::Incomplete(_) => Code::InterruptedFirst.into(),
            UndoError::NothingToUndo(_) => Code::NothingToUndo.into(),
            UndoError::AlreadyUndone(_) => Code::AlreadyUndone.into(),
            UndoError::Io(error) => error.into(),
        }
    }
}

impl From<&RecipeError> for Notice {
    fn from(error: &RecipeError) -> Self {
        match error {
            RecipeError::File(why) => why.into(),
            RecipeError::TooNew { .. } => Code::NewerFormat.into(),
            RecipeError::Toml(_) | RecipeError::Invalid(_) => Self::new(Code::AsReported, [&error.to_string()]),
        }
    }
}

#[cfg(test)]
mod tests {
    use edict_engine::recipe::parse;
    use slint::ComponentHandle;

    use super::*;
    use crate::recipe_edit;

    /// The error the editor shows for `key` of a one-step recipe.
    fn error(step: &str, key: &str) -> Notice {
        let r = parse(&format!("schema = 1\nname = \"t\"\n[[step]]\n{step}")).unwrap().recipe;
        let field = recipe_edit::fields(&r, 0).into_iter().find(|f| f.key == key).unwrap();
        field.errors.into_iter().next().unwrap_or_else(|| panic!("{step}: no error"))
    }

    #[test]
    fn every_code_has_a_text() {
        i_slint_backend_testing::init_no_event_loop();
        let ui = crate::AppWindow::new().unwrap();
        let strings = ui.global::<crate::Strings>();
        for code in Code::ALL {
            let text = strings.invoke_issue(code.id().into(), "first".into(), "second".into());
            assert!(!text.is_empty(), "{code:?}");
        }
    }

    #[test]
    fn faults_of_settings_have_their_codes() {
        let cases = [
            ("type = \"swap\"\nseparator = \"\"", "separator", Code::SwapText),
            ("type = \"shorten\"\nmax = 0", "max", Code::MinLength),
            ("type = \"pad_numbers\"\ndigits = 0", "digits", Code::Digits),
            ("type = \"number\"\nincrement = 0", "increment", Code::Increment),
            ("type = \"number\"\nreset = \"x\"", "reset", Code::ConstantReset),
            ("type = \"replace\"\nfind = \"(\"\nreplace = \"\"\nregex = true", "find", Code::BadRegex),
            ("type = \"replace\"\nfind = \"a\"\nreplace = \"$2\"\nregex = true", "replace", Code::UnknownGroup),
            ("type = \"extract\"\nwhat = \"pattern\"\npattern = \"x\"", "pattern", Code::NamedGroup),
            ("type = \"extract\"\nwhat = \"before\"\nseparator = \"\"", "separator", Code::Separator),
            ("type = \"insert\"\ntext = \"-\"\nposition = \"after_text\"", "anchor", Code::Anchor),
            ("type = \"date\"\nformat = \"plain\"", "custom_format", Code::DatePlain),
            ("type = \"clear\"\nwhen = \"modified > '1.7.2024'\"", "when", Code::UnreadableDate),
            ("type = \"number\"\nwhen = \"n > 1\"", "when", Code::NoCounters),
            ("type = \"number\"\nwhen = \"exists(part.x)\"", "when", Code::NoParts),
            ("type = \"set\"\ntext = \"{stem|loud}\"", "text", Code::UnknownFilter),
            ("type = \"set\"\ntext = \"a{stem\"", "text", Code::Unclosed),
        ];
        for (step, key, code) in cases {
            assert_eq!(error(step, key).code, code, "{step}");
        }
        assert_eq!(error("type = \"set\"\ntext = \"a{stem\"", "text").at, Some(2));
        let unknown = error("type = \"set\"\ntext = \"{stme}\"", "text");
        assert_eq!(unknown, Notice::new(Code::UnknownToken, ["stme", "stem"]));
    }

    #[test]
    fn refused_settings_are_explained() {
        let refused = |step: &str, key: &str, typed: &str| {
            let mut r = parse(&format!("schema = 1\nname = \"t\"\n{step}")).unwrap().recipe;
            let typed = recipe_edit::Edit::Text(typed.into());
            let result = if step.is_empty() {
                recipe_edit::apply_option(&mut r, key, typed)
            } else {
                recipe_edit::apply(&mut r, 0, key, typed)
            };
            let notice = result.unwrap_err();
            (notice.code, notice.args[0].clone())
        };
        let step = |kind: &str| format!("[[step]]\ntype = \"{kind}\"\n");
        assert_eq!(refused("", "counter.start", "1x"), (Code::WholeNumber, String::new()));
        assert_eq!(refused("", "counter.step", "0"), (Code::NotZero, String::new()));
        assert_eq!(refused("", "counter.pad", "65"), (Code::PadRange, String::new()));
        assert_eq!(refused("", "lookup.map", "jpg"), (Code::WritePairs, "jpg".into()));
        assert_eq!(refused(&step("extension"), "map", "jpg"), (Code::WritePairs, "jpg".into()));
        assert_eq!(refused(&step("remove"), "first", "-1"), (Code::AtLeast, "0".into()));
        assert_eq!(refused(&step("remove"), "classes", "digits, dig"), (Code::NotOneOf, "dig".into()));
        let dir = tempfile::tempdir().unwrap();
        let csv = dir.path().join("a.csv");
        std::fs::write(&csv, b"caf\xe9,x\n").unwrap();
        let csv = csv.display().to_string();
        assert_eq!(refused("", "lookup.file", &csv), (Code::NotUtf8, csv));
    }

    #[test]
    fn errors_of_files_have_their_codes() {
        let code = |error: io::Error| Notice::from(error).code;
        assert_eq!(code(Refusal::Replaced.into()), Code::FileReplaced);
        assert_eq!(code(ErrorKind::PermissionDenied.into()), Code::NotAllowed);
        let other = Notice::from(io::Error::other("disk on fire"));
        assert_eq!(other, Notice::new(Code::AsReported, ["disk on fire"]));
        assert_eq!(Notice::from(UndoError::NothingToUndo("1".into())).code, Code::NothingToUndo);
        assert_eq!(Notice::from(&RecipeError::TooNew { found: 9 }).code, Code::NewerFormat);
    }
}
