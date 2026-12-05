//! "412 of 449": how many of the loaded files have each value, counted in
//! the background when the details panel opens. Reading goes through the
//! shared metadata cache, so a later preview finds the values already read.

use edict_engine::metadata::{Family, MetaSource};
use edict_meta::MediaKind;

use super::*;

/// Files counted at most; a larger batch is sampled from its start.
const LIMIT: usize = 5000;

pub(super) type Counted = (u64, HashMap<&'static str, usize>, usize);

/// Counts, for the first `LIMIT` of `paths`, the files that have each
/// metadata value. `None` once `cancel` is set.
pub(super) fn count(
    paths: &[PathBuf],
    meta: &dyn MetaSource,
    cancel: &std::sync::atomic::AtomicBool,
) -> Option<(HashMap<&'static str, usize>, usize)> {
    let mut have: HashMap<&'static str, usize> = HashMap::new();
    let sample = &paths[..paths.len().min(LIMIT)];
    for path in sample {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let family = match edict_meta::media_kind(path) {
            Some(MediaKind::Audio) => Family::Audio,
            Some(MediaKind::Image) => Family::Image,
            Some(MediaKind::Video) => Family::Video,
            Some(MediaKind::Document) => Family::Document,
            None => continue,
        };
        if let Some(record) = meta.read(path, family) {
            for key in record.keys() {
                *have.entry(key).or_default() += 1;
            }
        }
    }
    Some((have, sample.len()))
}

impl Ctx {
    /// Starts counting for the files in the list; an older count is dropped.
    pub(super) fn start_value_counts(&self) {
        let paths: Vec<PathBuf> =
            self.model.latest().map(|p| p.plan.rows.iter().map(|r| r.source.clone()).collect()).unwrap_or_default();
        let (serial, cancel) = {
            let mut st = self.st.borrow_mut();
            st.count_cancel.store(true, Ordering::Relaxed);
            st.count_cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
            st.count_serial += 1;
            (st.count_serial, st.count_cancel.clone())
        };
        let meta = self.worker.meta.clone();
        std::thread::spawn(move || {
            let Some((have, total)) = count(&paths, &*meta, &cancel) else { return };
            let _ = slint::invoke_from_event_loop(move || {
                COUNT_SINK.with(|sink| {
                    if let Some(f) = sink.borrow().as_ref() {
                        f((serial, have, total));
                    }
                });
            });
        });
    }

    /// Shows a finished count on the values the panel lists.
    pub(super) fn show_value_counts(&self, (serial, have, total): Counted) {
        let Some(ui) = self.ui() else { return };
        {
            let mut st = self.st.borrow_mut();
            if serial != st.count_serial {
                return;
            }
            st.counts = Some((have, total));
        }
        self.apply_value_counts(&ui);
    }

    /// Writes the last count into the listed values (they change with the
    /// selected file; the counts don't).
    pub(super) fn apply_value_counts(&self, ui: &AppWindow) {
        let st = self.st.borrow();
        let Some((have, total)) = st.counts.as_ref() else { return };
        let values = ui.global::<crate::Details>().get_values();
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

thread_local! {
    pub(super) static COUNT_SINK: Sink<Counted> = const { RefCell::new(None) };
}
