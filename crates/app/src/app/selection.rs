//! Acting on the selected rows together, and conditions for "files like these".

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use super::Ctx;
use crate::cond_edit::Row;
use crate::{Conditions, Selection, Strings};

/// Up to this many files, values read from the files (camera, artist) are
/// tried too; above it only names, which cost nothing.
const META_LIMIT: usize = 2000;

impl Ctx {
    /// The selected files in the order the list shows them.
    fn selected_in_order(&self) -> Vec<PathBuf> {
        let sel: HashSet<PathBuf> = self.model.selection().into_iter().collect();
        self.model.visible_sources().into_iter().filter(|p| sel.contains(p)).collect()
    }

    /// Conditions that hold for the selected files and no others.
    fn likes(&self) -> Vec<Row> {
        let sel: HashSet<PathBuf> = self.model.selection().into_iter().collect();
        let Some(preview) = self.model.latest() else { return Vec::new() };
        if sel.len() < 2 {
            return Vec::new();
        }
        let (mut inside, mut others): (Vec<&Path>, Vec<&Path>) = (Vec::new(), Vec::new());
        for r in &preview.plan.rows {
            if sel.contains(&r.source) { inside.push(&r.source) } else { others.push(&r.source) }
        }
        let tz = jiff::tz::TimeZone::system();
        let read = |path: &Path, token: &str| -> Option<String> {
            use edict_engine::value::Value;
            let root = path.parent().map(Path::to_path_buf).unwrap_or_default();
            let item = edict_engine::Item::new(path.to_path_buf(), root, edict_engine::ItemKind::File);
            let fs = edict_engine::fs::RealFs;
            let tokens = edict_engine::tokens::ItemTokens::new(&item, &fs).with_meta(Some(&*self.worker.meta));
            match tokens.resolve(token, None, &tz) {
                Value::Missing => None,
                v => Some(v.to_string()),
            }
        };
        let small = preview.plan.rows.len() <= META_LIMIT;
        crate::likes::likes(&inside, &others, small.then_some(&read as crate::likes::Read<'_>))
    }

    /// Shows how many rows are selected and what sets them apart.
    pub(super) fn refresh_selection(&self) {
        let Some(ui) = self.ui() else { return };
        let sel = self.model.selection();
        let all_out = !sel.is_empty() && {
            let st = self.st.borrow();
            sel.iter().all(|p| st.excluded.contains(p))
        };
        // A hint must not outlive its button: rows are rebuilt on changes.
        ui.global::<crate::Tip>().set_text(SharedString::new());
        let selection = ui.global::<Selection>();
        selection.set_count(sel.len() as i32);
        selection.set_all_out(all_out);
        let likes = self.likes();
        let strings = ui.global::<Strings>();
        let texts: Vec<SharedString> = likes
            .iter()
            .map(|r| {
                let token = strings.invoke_token_label(r.token.as_str().into());
                let op = strings.invoke_choice_label_for("cond.op".into(), r.op.into());
                SharedString::from(format!("{token} {op} “{}”", r.value))
            })
            .collect();
        let conditions = ui.global::<Conditions>();
        conditions.set_selected(sel.len() as i32);
        conditions.set_likes(ModelRc::new(VecModel::from(texts)));
        self.st.borrow_mut().likes = likes;
    }

    /// One of the selection bar's actions.
    pub(super) fn selection_act(&self, what: &str) {
        let Some(ui) = self.ui() else { return };
        let sel = self.selected_in_order();
        if sel.is_empty() {
            return;
        }
        match what {
            "exclude" | "include" | "only" => {
                {
                    let mut st = self.st.borrow_mut();
                    match what {
                        "exclude" => st.excluded.extend(sel.iter().cloned()),
                        "include" => sel.iter().for_each(|p| {
                            st.excluded.remove(p);
                        }),
                        _ => {
                            let keep: HashSet<&PathBuf> = sel.iter().collect();
                            let all = self
                                .model
                                .latest()
                                .map(|p| p.plan.rows.iter().map(|r| r.source.clone()).collect::<Vec<_>>());
                            st.excluded = all.unwrap_or_default().into_iter().filter(|p| !keep.contains(p)).collect();
                        }
                    }
                }
                self.checkpoint();
                self.changed(false);
            }
            "drop" => ui.invoke_remove_selected(),
            "inspect" => {
                self.set_mode(1);
                {
                    let mut st = self.st.borrow_mut();
                    for p in sel.iter().skip(1).take(crate::workbench::MAX_PINS) {
                        if !st.wb.pins.contains(p) {
                            st.wb.toggle_pin(p);
                        }
                    }
                }
                self.wb_show(sel[0].clone());
                self.wb_focus_changed();
            }
            "clear" => self.model.clear_selection(),
            _ => {}
        }
        self.refresh_selection();
    }

    /// Opens a file with its application, or shows it in its folder. Says
    /// so when that fails; nothing in the list changes either way.
    pub(super) fn open_file(&self, path: Option<PathBuf>, reveal: bool) {
        let (Some(ui), Some(path)) = (self.ui(), path) else { return };
        if !crate::opener::launch(&path, reveal) {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            self.toast(ui.global::<Strings>().invoke_open_failed(name.into(), reveal), false);
        }
    }

    /// The file of the list's row `row`; of the first selected row for -1.
    pub(super) fn row_file(&self, row: i32) -> Option<PathBuf> {
        match usize::try_from(row) {
            Ok(row) => self.model.source(row),
            Err(_) => self.selected_in_order().into_iter().next(),
        }
    }

    /// The offered condition `index`, for this step or the recipe's filter.
    pub(super) fn like_row(&self, index: i32) -> Option<Row> {
        self.st.borrow().likes.get(usize::try_from(index).ok()?).cloned()
    }
}
