use serde::{Deserialize, Serialize};

use super::fields::{Field, unset};
use super::{EvalCtx, Label, NameParts, Step, StepError, yes};

/// Empties the name and keeps the extension (and any folders), so the
/// following steps can build a new name from scratch: `IMG_0042.jpg`
/// becomes `.jpg`, then for example an insert step adds `{n:03}`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Clear {
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub when: Option<String>,
    /// The named block of steps this one belongs to; steps next to each
    /// other with the same name form a group in the editor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

impl Default for Clear {
    fn default() -> Self {
        unset()
    }
}

impl Clear {
    pub(super) const FIELDS: &[Field] = &[];
}

impl Step for Clear {
    fn apply(&self, _ctx: &EvalCtx<'_>, parts: &mut NameParts) -> Result<(), StepError> {
        parts.stem.clear();
        Ok(())
    }

    fn summary(&self, _label: Label<'_>) -> String {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::steps::testing::run;

    #[test]
    fn clears_the_name_and_keeps_the_extension() {
        assert_eq!(run(&Clear::default(), "/r/IMG_0042.jpg").unwrap(), ".jpg");
        assert_eq!(run(&Clear::default(), "/r/sub/a.tar.gz").unwrap(), "sub/.tar.gz");
        assert_eq!(run(&Clear::default(), "/r/README").unwrap(), "");
    }
}
