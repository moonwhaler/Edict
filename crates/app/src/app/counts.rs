//! "412 of 449": how many of the loaded files have each value, counted in
//! the background when the details panel opens. Reading goes through the
//! shared metadata cache, so a later preview finds the values already read.

use edict_engine::metadata::{Family, MetaSource};
use edict_meta::MediaKind;

use super::*;

/// Files counted at most; a larger batch is sampled from its start.
const LIMIT: usize = 5000;

/// Counts, for the first `LIMIT` of `paths`, the files that have each
/// metadata value. `None` once `cancel` is set.
pub(super) fn count(
    paths: &[PathBuf],
    meta: &dyn MetaSource,
    cancel: &AtomicBool,
) -> Option<(HashMap<&'static str, usize>, usize)> {
    let mut have: HashMap<&'static str, usize> = HashMap::new();
    let sample = &paths[..paths.len().min(LIMIT)];
    for path in sample {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let families: &[Family] = match edict_meta::media_kind(path) {
            Some(MediaKind::Audio) => &[Family::Audio],
            Some(MediaKind::Image) => &[Family::Image, Family::Xmp],
            Some(MediaKind::Video) => &[Family::Video],
            Some(MediaKind::Document) => &[Family::Document],
            None => continue,
        };
        for record in families.iter().filter_map(|f| meta.read(path, *f).ok().flatten()) {
            for key in record.keys() {
                *have.entry(key).or_default() += 1;
            }
        }
    }
    Some((have, sample.len()))
}

impl Ctx {
    /// Counts for the files in the list and shows the result on the values the
    /// panel lists.
    pub(super) fn start_value_counts(&self) {
        let paths: Vec<PathBuf> =
            self.model.latest().map(|p| p.plan.rows.iter().map(|r| r.source.clone()).collect()).unwrap_or_default();
        let asked = self.st.borrow_mut().count_request.ask();
        let meta = self.worker.meta.clone();
        self.latest(
            asked,
            move |called_off| count(&paths, &*meta, called_off),
            |c, counts| {
                c.st.borrow_mut().counts = counts;
                if let Some(ui) = c.ui() {
                    c.apply_value_counts(&ui);
                }
            },
        );
    }

    /// Writes the last count into the listed values (they change with the
    /// selected file; the counts don't).
    pub(super) fn apply_value_counts(&self, ui: &AppWindow) {
        let st = self.st.borrow();
        let Some((have, total)) = st.counts.as_ref() else { return };
        let values = ui.global::<Details>().get_values();
        let Some(model) = values.as_any().downcast_ref::<VecModel<crate::FileValue>>() else { return };
        for i in 0..model.row_count() {
            let Some(mut v) = model.row_data(i) else { continue };
            // Only values read from the file's content are counted.
            let counted = edict_engine::tokens::find(&v.name).is_some_and(|t| t.family.slot_is_read());
            let (h, t) =
                if counted { (have.get(v.name.as_str()).copied().unwrap_or(0) as i32, *total as i32) } else { (0, 0) };
            if (v.have, v.total) != (h, t) {
                v.have = h;
                v.total = t;
                model.set_row_data(i, v);
            }
        }
    }
}
