//! What tells clashing files apart: read from the files in the background,
//! offered as a fix once it is known.

use edict_engine::metadata::MetaSource;
use edict_engine::plan::RowStatus;
use edict_engine::problem::Problem;
use edict_engine::resolve::{self, Cause};
use edict_engine::tokens::ItemTokens;
use edict_engine::value::Value;

use super::*;

/// Larger groups are not searched.
const SEARCHED: usize = 5000;

impl Ctx {
    /// Looks for the value that tells the clashing files of `p` apart.
    pub(super) fn find_apart(&self, p: Arc<Preview>) {
        let asked = {
            let mut st = self.st.borrow_mut();
            st.apart = None;
            st.apart_request.ask()
        };
        let meta = self.worker.meta.clone();
        self.latest(
            asked,
            move |called_off| tell_apart(&p, &*meta, called_off),
            |c, apart| {
                if apart.is_some() {
                    c.st.borrow_mut().apart = apart;
                    c.refresh_problems();
                }
            },
        );
    }
}

/// A value that differs between the files of every clash, so adding it to the
/// names tells them apart: (token, how to write it). The cheapest meaningful
/// one wins; the original name always works for files of one folder.
fn tell_apart(p: &Preview, meta: &dyn MetaSource, called_off: &AtomicBool) -> Option<(String, String)> {
    let mut rows = resolve::groups(&p.plan).into_iter().find(|g| g.cause == Cause::Clash)?.rows;
    rows.retain(|&i| !p.excluded.get(i).copied().unwrap_or(false));
    if rows.is_empty() || rows.len() > SEARCHED {
        return None;
    }
    // Clash sets: a row and the rows it shares its new name with.
    let mut sets: HashMap<usize, Vec<&PathBuf>> = HashMap::new();
    for i in rows {
        let row = &p.plan.rows[i];
        let RowStatus::Problems { problems } = &row.status else { continue };
        let first = problems.iter().find_map(|q| match q {
            Problem::DuplicateTarget { first, .. } => Some(*first),
            _ => None,
        });
        sets.entry(first.unwrap_or(i)).or_default().push(&row.source);
    }
    let fs = edict_engine::fs::RealFs;
    let tz = jiff::tz::TimeZone::system();
    let candidates = [
        ("best.date", "best.date:%Y-%m-%d %H.%M.%S"),
        ("parent", "parent"),
        ("size", "size"),
        ("orig.stem", "orig.stem"),
    ];
    candidates.into_iter().find_map(|(token, written)| {
        let distinct = sets.values().all(|set| {
            let mut seen = HashSet::new();
            set.iter().all(|path| {
                if called_off.load(Ordering::Relaxed) {
                    return false;
                }
                let item = item_at(path);
                let tokens = ItemTokens::new(&item, &fs).with_meta(Some(meta));
                match tokens.resolve(token, None, &tz) {
                    Value::Missing => false,
                    Value::DateTime(z) => seen.insert(z.strftime("%Y-%m-%d %H.%M.%S").to_string()),
                    v => seen.insert(v.to_string()),
                }
            })
        });
        distinct.then(|| (token.to_owned(), written.to_owned()))
    })
}
