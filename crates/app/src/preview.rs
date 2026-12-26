//! The preview table's model. It holds the latest plan and converts only the
//! rows the list actually shows (S1: 100k rows stay fluid).

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use edict_engine::Problem;
use edict_engine::plan::RowStatus;
use slint::{Model, ModelNotify, ModelTracker, SharedString};

use crate::PreviewRow;
use crate::messages::Notice;
use crate::worker::Preview;

/// Translation key and argument for a problem (see Strings.problem).
pub fn problem_code(p: &Problem) -> (i32, String) {
    match p {
        Problem::NotUnicode => (1, String::new()),
        Problem::EmptyName => (2, String::new()),
        Problem::InvalidChar { ch } => (3, ch.to_string()),
        Problem::ReservedName { name } => (4, name.clone()),
        Problem::TrailingDotOrSpace => (5, String::new()),
        Problem::NameTooLong { len, max } => (6, format!("{len}/{max}")),
        Problem::PathTooLong { len, max } => (7, format!("{len}/{max}")),
        Problem::EscapesRoot => (8, String::new()),
        Problem::DirMove => (9, String::new()),
        Problem::DuplicateTarget { others, .. } => (10, others.to_string()),
        Problem::TargetExists => (11, String::new()),
        Problem::ParentIsFile => (12, String::new()),
        Problem::OtherDevice => (13, String::new()),
        Problem::SourceMissing => (14, String::new()),
        Problem::Io { message } => (15, Notice::from(message).text()),
        Problem::MissingValue { token, .. } => (16, token.clone()),
        Problem::Step { message, .. } => (17, Notice::from(message).text()),
        Problem::GroupProblem => (18, String::new()),
        Problem::CopyFolder => (19, String::new()),
        Problem::SameAsSource => (20, String::new()),
        Problem::NotEnoughSpace { needed, available } => {
            (21, format!("{} / {}", human_size(*needed), human_size(*available)))
        }
    }
}

/// Bytes as a short human-readable size (1.4 GB).
pub fn human_size(b: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = b as f64;
    let mut u = 0;
    while v >= 1000.0 && u < UNITS.len() - 1 {
        v /= 1000.0;
        u += 1;
    }
    if u == 0 { format!("{b} B") } else { format!("{v:.1} {}", UNITS[u]) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Counts {
    pub all: usize,
    pub changes: usize,
    pub problems: usize,
    pub unchanged: usize,
}

#[derive(Default)]
pub struct PreviewModel {
    data: RefCell<Option<Arc<Preview>>>,
    visible: RefCell<Vec<usize>>,
    filter: Cell<i32>,
    multi_dir: Cell<bool>,
    selected: RefCell<HashSet<PathBuf>>,
    /// When set, only these files are listed (a problem group's files).
    only: RefCell<Option<HashSet<PathBuf>>>,
    notify: ModelNotify,
}

fn status_of(p: &Preview, i: usize) -> i32 {
    if p.excluded.get(i).copied().unwrap_or(false) {
        return 3;
    }
    match p.plan.rows[i].status {
        RowStatus::Unchanged => 0,
        RowStatus::Ok => 1,
        RowStatus::Problems { .. } => 2,
    }
}

fn file_name(p: &Path) -> String {
    p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// The folder the new path is in, as far as it says something: what of it is
/// known (the destination of a move or copy, or what it shares with the
/// file's folder now), and what is new. Both are empty for a file that stays.
fn new_folders(source: &Path, new: &Path, dest: Option<&Path>) -> (String, String) {
    let (Some(from), Some(to)) = (source.parent(), new.parent()) else { return Default::default() };
    let written = |p: &Path| p.join("").display().to_string();
    let new_part = |rel: &Path| if rel.as_os_str().is_empty() { String::new() } else { written(rel) };
    if let Some(dest) = dest
        && let Ok(rel) = to.strip_prefix(dest)
    {
        return (written(Path::new(&file_name(dest))), new_part(rel));
    }
    if let Ok(rel) = to.strip_prefix(from) {
        return (String::new(), new_part(rel));
    }
    let shared: PathBuf = from.components().zip(to.components()).map_while(|(a, b)| (a == b).then_some(a)).collect();
    let rel = to.strip_prefix(&shared).map_or_else(|_| written(to), new_part);
    (if shared.as_os_str().is_empty() { String::new() } else { written(&shared) }, rel)
}

/// Rows `i` of preview `a` and rows `k` of preview `b` are the same files.
fn same_files(a: Option<&Preview>, i: &[usize], b: Option<&Preview>, k: &[usize]) -> bool {
    let (Some(a), Some(b)) = (a, b) else { return false };
    i.len() == k.len()
        && i.iter().zip(k).all(|(&i, &k)| a.plan.rows[i].source.as_os_str() == b.plan.rows[k].source.as_os_str())
}

impl PreviewModel {
    pub fn set(&self, p: Arc<Preview>) {
        let first = p.plan.rows.first().and_then(|r| r.source.parent().map(Path::to_path_buf));
        self.multi_dir.set(p.plan.rows.iter().any(|r| r.source.parent() != first.as_deref()));
        let mut selected = self.selected.borrow_mut();
        if !selected.is_empty() {
            let listed: HashSet<&PathBuf> = p.plan.rows.iter().map(|r| &r.source).collect();
            selected.retain(|f| listed.contains(f));
        }
        drop(selected);
        let shown = self.data.replace(Some(p));
        self.show(shown);
    }

    /// Files were renamed: the selection and the listed group go with them.
    pub fn follow(&self, moved: &dyn Fn(&Path) -> PathBuf) {
        let follow = |files: &mut HashSet<PathBuf>| *files = files.iter().map(|f| moved(f)).collect();
        follow(&mut self.selected.borrow_mut());
        if let Some(only) = self.only.borrow_mut().as_mut() {
            follow(only);
        }
    }

    pub fn clear(&self) {
        self.selected.borrow_mut().clear();
        let shown = self.data.take();
        self.show(shown);
    }

    /// Lists only `files` (on top of the filter), or everything again.
    pub fn show_only(&self, files: Option<HashSet<PathBuf>>) {
        *self.only.borrow_mut() = files;
        self.show(self.latest());
    }

    pub fn set_filter(&self, f: i32) {
        self.filter.set(f);
        self.show(self.latest());
    }

    /// Lists the rows that pass the filter. The list so far is one of `shown`;
    /// while it has the same files, its rows are updated in place and a button
    /// in a row keeps the keyboard focus.
    fn show(&self, shown: Option<Arc<Preview>>) {
        let v: Vec<usize> = match self.data.borrow().as_ref() {
            None => Vec::new(),
            Some(p) => (0..p.plan.rows.len())
                .filter(|&i| self.only.borrow().as_ref().is_none_or(|o| o.contains(&p.plan.rows[i].source)))
                .filter(|&i| {
                    let s = status_of(p, i);
                    match self.filter.get() {
                        1 => s == 1,
                        2 => s == 2,
                        3 => s == 0 || s == 3,
                        _ => true,
                    }
                })
                .collect(),
        };
        let before = self.visible.replace(v);
        if same_files(shown.as_deref(), &before, self.latest().as_deref(), &self.visible.borrow()) {
            self.update_rows();
        } else {
            self.notify.reset();
        }
    }

    fn update_rows(&self) {
        for i in 0..self.row_count() {
            self.notify.row_changed(i);
        }
    }

    pub fn counts(&self) -> Counts {
        let Some(p) = self.data.borrow().clone() else { return Counts::default() };
        let mut c = Counts { all: p.plan.rows.len(), ..Default::default() };
        for i in 0..p.plan.rows.len() {
            match status_of(&p, i) {
                1 => c.changes += 1,
                2 => c.problems += 1,
                _ => c.unchanged += 1,
            }
        }
        c
    }

    pub fn latest(&self) -> Option<Arc<Preview>> {
        self.data.borrow().clone()
    }

    /// Source path of a visible row.
    pub fn source(&self, visible: usize) -> Option<PathBuf> {
        let data = self.data.borrow();
        let p = data.as_ref()?;
        let i = *self.visible.borrow().get(visible)?;
        Some(p.plan.rows[i].source.clone())
    }

    /// The visible row of a file.
    pub fn row_of(&self, source: &Path) -> Option<usize> {
        let data = self.data.borrow();
        let p = data.as_ref()?;
        self.visible.borrow().iter().position(|&i| p.plan.rows[i].source == source)
    }

    pub fn visible_sources(&self) -> Vec<PathBuf> {
        (0..self.visible.borrow().len()).filter_map(|i| self.source(i)).collect()
    }

    pub fn selection(&self) -> Vec<PathBuf> {
        self.selected.borrow().iter().cloned().collect()
    }

    /// Click handling: plain click selects one row, Ctrl toggles, Shift extends from `anchor`.
    pub fn press(&self, visible: usize, shift: bool, ctrl: bool, anchor: Option<usize>) {
        let Some(path) = self.source(visible) else { return };
        {
            let mut sel = self.selected.borrow_mut();
            if shift && let Some(a) = anchor {
                let (lo, hi) = if a <= visible { (a, visible) } else { (visible, a) };
                if !ctrl {
                    sel.clear();
                }
                drop(sel);
                let paths: Vec<PathBuf> = (lo..=hi).filter_map(|i| self.source(i)).collect();
                self.selected.borrow_mut().extend(paths);
            } else if ctrl {
                if !sel.remove(&path) {
                    sel.insert(path);
                }
            } else {
                sel.clear();
                sel.insert(path);
            }
        }
        self.update_rows();
    }

    pub fn select_all(&self) {
        let all = self.visible_sources();
        *self.selected.borrow_mut() = all.into_iter().collect();
        self.update_rows();
    }

    /// Unselects every row.
    pub fn clear_selection(&self) {
        self.selected.borrow_mut().clear();
        self.update_rows();
    }

    pub fn deselect(&self, paths: &[PathBuf]) {
        let mut sel = self.selected.borrow_mut();
        for p in paths {
            sel.remove(p);
        }
    }
}

impl Model for PreviewModel {
    type Data = PreviewRow;

    fn row_count(&self) -> usize {
        self.visible.borrow().len()
    }

    fn row_data(&self, row: usize) -> Option<PreviewRow> {
        let data = self.data.borrow();
        let p = data.as_ref()?;
        let i = *self.visible.borrow().get(row)?;
        let r = &p.plan.rows[i];
        let status = status_of(p, i);
        let (problem, problem_arg, problem_count) = match &r.status {
            RowStatus::Problems { problems } => {
                let (k, a) = problems.first().map(problem_code).unwrap_or((0, String::new()));
                (k, a, problems.len() as i32)
            }
            _ => (0, String::new(), 0),
        };
        let new_path = r.final_path.as_ref().or(r.target.as_ref());
        let (kept_folder, new_folder) =
            new_path.map(|t| new_folders(&r.source, t, p.dest.as_deref())).unwrap_or_default();
        let target_name = new_path.map(|t| file_name(t)).unwrap_or_default();
        let folder =
            if self.multi_dir.get() { r.source.parent().map(file_name).unwrap_or_default() } else { String::new() };
        Some(PreviewRow {
            original: SharedString::from(file_name(&r.source)),
            folder: folder.into(),
            target: format!("{kept_folder}{new_folder}{target_name}").into(),
            kept_folder: kept_folder.into(),
            new_folder: new_folder.into(),
            target_name: target_name.into(),
            status,
            problem,
            problem_arg: problem_arg.into(),
            problem_count,
            selected: self.selected.borrow().contains(&r.source),
            adjusted: p.adjusted.binary_search(&i).is_ok(),
            manual: p.manual.get(i).copied().unwrap_or(false),
            role: p.roles.get(i).copied().map_or(0, i32::from),
        })
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_new_folder_is_told_apart_from_the_known_one() {
        let sep = std::path::MAIN_SEPARATOR;
        let split = |new: &str, dest: Option<&str>| {
            let (kept, new) = new_folders(Path::new("/p/in/a.txt"), Path::new(new), dest.map(Path::new));
            (kept.replace(sep, "/"), new.replace(sep, "/"))
        };
        let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        assert_eq!(split("/p/in/b.txt", None), pair("", ""));
        assert_eq!(split("/p/in/2026/07/b.txt", None), pair("", "2026/07/"));
        assert_eq!(split("/p/out/b.txt", None), pair("/p/", "out/"));
        assert_eq!(split("/p/b.txt", None), pair("/p/", ""));
        assert_eq!(split("/backup/b.txt", Some("/backup")), pair("backup/", ""));
        assert_eq!(split("/backup/2026/b.txt", Some("/backup")), pair("backup/", "2026/"));
    }
}
