//! Acting on the selected rows together, and conditions for "files like these".

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use edict_engine::metadata::MetaSource;
use slint::{ComponentHandle, SharedString};

use super::{Ctx, file_name, item_at, list};
use crate::cond_edit::Row;
use crate::worker::Preview;
use crate::{Conditions, Selection, Strings};

/// Up to this many files, values read from the files (camera, artist) are
/// tried too; above it only names, which cost nothing.
const META_LIMIT: usize = 2000;

/// Conditions that hold for the files in `sel` and no others. Stops reading
/// the files once `called_off` is set.
fn likes(preview: &Preview, sel: &HashSet<PathBuf>, meta: &dyn MetaSource, called_off: &AtomicBool) -> Vec<Row> {
    let (mut inside, mut others): (Vec<&Path>, Vec<&Path>) = (Vec::new(), Vec::new());
    for r in &preview.plan.rows {
        if sel.contains(&r.source) { inside.push(&r.source) } else { others.push(&r.source) }
    }
    let tz = jiff::tz::TimeZone::system();
    let read = |path: &Path, token: &str| -> Option<String> {
        use edict_engine::value::Value;
        if called_off.load(Ordering::Relaxed) {
            return None;
        }
        let item = item_at(path);
        let fs = edict_engine::fs::RealFs;
        let tokens = edict_engine::tokens::ItemTokens::new(&item, &fs).with_meta(Some(meta));
        match tokens.resolve(token, None, &tz) {
            Value::Missing => None,
            v => Some(v.to_string()),
        }
    };
    let small = preview.plan.rows.len() <= META_LIMIT;
    crate::likes::likes(&inside, &others, small.then_some(&read as crate::likes::Read<'_>))
}

impl Ctx {
    /// The selected files in the order of the list, also those its filter hides.
    fn selected_in_order(&self) -> Vec<PathBuf> {
        let Some(preview) = self.model.latest() else { return Vec::new() };
        let sel: HashSet<PathBuf> = self.model.selection().into_iter().collect();
        preview.plan.rows.iter().map(|r| &r.source).filter(|p| sel.contains(*p)).cloned().collect()
    }

    /// Shows how many rows are selected and what sets them apart.
    pub(super) fn refresh_selection(&self) {
        let Some(ui) = self.ui() else { return };
        let sel = self.model.selection();
        let all_out = !sel.is_empty() && {
            let st = self.st.borrow();
            sel.iter().all(|p| st.is_excluded(p))
        };
        // A hint must not outlive its button, which can go with a change.
        ui.global::<crate::Tip>().set_text(SharedString::new());
        let selection = ui.global::<Selection>();
        selection.set_count(sel.len() as i32);
        selection.set_all_out(all_out);
        ui.global::<Conditions>().set_selected(sel.len() as i32);
        let asked = self.st.borrow_mut().likes_request.ask();
        match self.model.latest().filter(|_| sel.len() > 1) {
            Some(preview) => {
                let sel: HashSet<PathBuf> = sel.into_iter().collect();
                let meta = self.worker.meta.clone();
                self.latest(
                    asked,
                    move |called_off| likes(&preview, &sel, &*meta, called_off),
                    |c, likes| c.show_likes(likes),
                );
            }
            None => self.show_likes(Vec::new()),
        }
    }

    fn show_likes(&self, likes: Vec<Row>) {
        let Some(ui) = self.ui() else { return };
        let strings = ui.global::<Strings>();
        let texts = likes.iter().map(|r| {
            let token = strings.invoke_token_label(r.token.as_str().into());
            let op = strings.invoke_choice_label_for("cond.op".into(), r.op.into());
            SharedString::from(format!("{token} {op} “{}”", r.value))
        });
        ui.global::<Conditions>().set_likes(list(texts));
        self.st.borrow_mut().likes = likes;
    }

    /// A click on a row: alone, or with Shift or Ctrl to select more.
    pub(super) fn press_row(&self, row: usize, shift: bool, ctrl: bool) {
        let anchor = self.st.borrow().anchor;
        self.model.press(row, shift, ctrl, anchor);
        {
            let mut st = self.st.borrow_mut();
            st.cursor = Some(row);
            if !shift || anchor.is_none() {
                st.anchor = Some(row);
            }
        }
        self.refresh_tokens();
        self.request_trace();
        self.refresh_selection();
    }

    /// Moves the selection `by` rows (Shift: extends it) and returns the row
    /// it got to, -1 without files.
    pub(super) fn step_row(&self, by: i32, extend: bool) -> i32 {
        let sources = self.model.visible_sources();
        if sources.is_empty() {
            return -1;
        }
        let selected: HashSet<PathBuf> = self.model.selection().into_iter().collect();
        let cursor = self.st.borrow().cursor.filter(|&i| sources.get(i).is_some_and(|p| selected.contains(p)));
        let from = cursor.or_else(|| sources.iter().position(|p| selected.contains(p)));
        let to = (from.map_or(-1, |i| i as i32) + by).clamp(0, sources.len() as i32 - 1);
        self.press_row(to as usize, extend, false);
        to
    }

    /// One of the selection bar's actions.
    pub(super) fn selection_act(&self, what: &str) {
        let sel = self.selected_in_order();
        if sel.is_empty() {
            return;
        }
        match what {
            "exclude" | "include" | "only" => {
                {
                    let mut st = self.st.borrow_mut();
                    match what {
                        "exclude" => st.exclude(sel),
                        "include" => st.include(&sel),
                        _ => {
                            let rows = self.model.latest();
                            st.exclude(rows.iter().flat_map(|p| &p.plan.rows).map(|r| r.source.clone()));
                            st.include(&sel);
                        }
                    }
                }
                self.checkpoint();
                self.changed(false);
            }
            "drop" => {
                self.st.borrow_mut().remove(&sel);
                self.model.deselect(&sel);
                self.checkpoint();
                self.changed(false);
            }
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
            }
            "clear" => self.model.clear_selection(),
            _ => {}
        }
        self.refresh_selection();
    }

    /// Opens a file with its application, or shows it in its folder. Says
    /// so when that fails; nothing in the list changes either way.
    pub(super) fn open_file(&self, path: Option<PathBuf>, reveal: bool) {
        let Some(path) = path else { return };
        let name = file_name(&path);
        self.background(
            move || crate::opener::launch(&path, reveal),
            move |c, opened| {
                if let Some(ui) = c.ui().filter(|_| !opened) {
                    c.toast(ui.global::<Strings>().invoke_open_failed(name.into(), reveal), false);
                }
            },
        );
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
