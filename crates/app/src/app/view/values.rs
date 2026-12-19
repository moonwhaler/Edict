//! The values of the file the user looks at (`TokenSearch`, `Details`).

use std::path::{Path, PathBuf};

use edict_engine::fs::RealFs;
use edict_engine::metadata::{Family, MetaSource};
use edict_engine::tokens::{ItemTokens, TOKENS, TokenInfo};
use edict_engine::value::{Value, ValueKind};
use edict_engine::{Item, ItemKind};
use slint::ComponentHandle;

use super::{conditions, list};
use crate::app::Ctx;
use crate::{Details, FileValue, TokenChip, TokenSearch};

/// The insert picker's groups, in order.
const TOKEN_GROUPS: &[&str] = &["file", "dates", "numbering", "music", "photo", "video", "document", "checksum"];

fn token_group(t: &TokenInfo) -> &'static str {
    if t.kind == ValueKind::DateTime {
        return "dates";
    }
    match t.family {
        Family::File => "file",
        Family::Audio => "music",
        Family::Image | Family::Xmp | Family::Media => "photo",
        Family::Video => "video",
        Family::Document => "document",
        Family::Hash(_) => "checksum",
    }
}

/// The file or folder at `path` on its own, below the folder it is in.
pub(in crate::app) fn item_at(path: &Path) -> Item {
    let kind = if path.is_dir() { ItemKind::Dir } else { ItemKind::File };
    Item::new(path.to_path_buf(), path.parent().map(Path::to_path_buf).unwrap_or_default(), kind)
}

/// Every token for the insert picker, grouped, with its value for one file.
/// Hash values stay empty (computing one reads the whole file).
pub(in crate::app) fn token_chips(path: &Path, meta: &dyn MetaSource) -> Vec<TokenChip> {
    let item = item_at(path);
    let tokens = ItemTokens::new(&item, &RealFs).with_meta(Some(meta));
    let tz = jiff::tz::TimeZone::system();
    let kind_name = |k: ValueKind| match k {
        ValueKind::DateTime => "date",
        ValueKind::Int | ValueKind::Float => "number",
        ValueKind::Str => "text",
    };
    let mut chips: Vec<TokenChip> = TOKENS
        .iter()
        .filter(|t| !matches!(t.name, "dir" | "path" | "depth" | "kind"))
        .map(|t| {
            let value = if matches!(t.family, Family::Hash(_)) {
                String::new()
            } else {
                match tokens.resolve(t.name, None, &tz) {
                    Value::Missing => String::new(),
                    Value::DateTime(z) => z.strftime("%Y-%m-%d %H:%M").to_string(),
                    v => v.to_string(),
                }
            };
            TokenChip {
                name: t.name.into(),
                value: value.into(),
                group: token_group(t).into(),
                kind: kind_name(t.kind).into(),
            }
        })
        .collect();
    chips.push(TokenChip { name: "n".into(), value: "1".into(), group: "numbering".into(), kind: "number".into() });
    chips.sort_by_key(|c| TOKEN_GROUPS.iter().position(|g| *g == c.group.as_str()).unwrap_or(usize::MAX));
    chips
}

impl Ctx {
    /// The file the result line and the Workbench follow: the Workbench's
    /// example, or the Simple selection (else the first row).
    pub(in crate::app) fn focus_path(&self) -> Option<PathBuf> {
        let st = self.st.borrow();
        let wb = if st.mode == 1 { st.wb.focus.clone() } else { None };
        drop(st);
        wb.or_else(|| self.model.selection().into_iter().next()).or_else(|| self.model.source(0))
    }

    /// Traces the focused file again after the selection changed.
    pub(in crate::app) fn request_trace(&self) {
        if let Some(path) = self.focus_path() {
            self.worker.trace(self.st.borrow().generation(), path);
        }
    }

    /// Reads the values of the selected row (or the first one).
    pub(in crate::app) fn refresh_tokens(&self) {
        let asked = self.st.borrow_mut().tokens_request.ask();
        let Some(path) = self.focus_path() else {
            self.show_tokens(None, Vec::new());
            return;
        };
        let meta = self.worker.meta.clone();
        self.latest(
            asked,
            move |_| {
                let chips = token_chips(&path, &*meta);
                (path, chips)
            },
            |c, (path, chips)| {
                c.show_tokens(Some(&path), chips);
                c.refresh_workbench();
            },
        );
    }

    /// The token chips and the details panel.
    fn show_tokens(&self, file: Option<&Path>, chips: Vec<TokenChip>) {
        let Some(ui) = self.ui() else { return };
        conditions::note_hints(&chips);
        // The details panel: the values this file really has.
        let details = ui.global::<Details>();
        details.set_file(
            file.and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default().into(),
        );
        let values = chips.iter().filter(|c| !c.value.is_empty() && c.name != "n").map(|c| FileValue {
            name: c.name.clone(),
            value: c.value.clone(),
            group: c.group.clone(),
            have: 0,
            total: 0,
        });
        details.set_values(list(values));
        self.apply_value_counts(&ui);
        ui.global::<TokenSearch>().set_tokens(list(chips));
    }
}
