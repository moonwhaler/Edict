//! Rename by example: gathers what is known about the example file, asks
//! `example::propose` for recipes, and keeps only those that really give
//! the wanted name when run. Reading the files' values can take a while, so
//! the work is done beside the UI thread; only the last question is answered.

use std::sync::atomic::AtomicBool;

use edict_engine::metadata::MetaSource;
use edict_engine::steps::{Batch, DATE_FORMATS, StepConfig};
use edict_engine::text::nfc;
use edict_engine::tokens::ItemTokens;
use edict_engine::value::Value;

use super::*;
use crate::example::{self, Facts, Note, Proposal, Shape};

/// Files around the example that a proposal is run on, to check it and to
/// show samples.
const WINDOW: usize = 60;

/// Proposals run on the whole window at most.
const FULL_RUNS: usize = 40;

/// Proposals shown at most: more than a glance can compare helps nobody.
const SHOWN: usize = 6;

/// A checked proposal: its steps and its counters.
type Checked = (Vec<StepConfig>, Vec<edict_engine::counter::CounterDef>);

/// The panel's state: the question last asked and what was answered.
#[derive(Default)]
pub(super) struct Panel {
    request: Latest,
    /// The name last typed, to ask again when the second example changes.
    wanted: String,
    /// The proposals on show; empty while a question is open.
    checked: Vec<Checked>,
    /// The file whose name was just typed in the list, while it is offered as
    /// the example.
    offered: Option<PathBuf>,
}

impl Panel {
    /// Drops the open question and the proposals. Returns the flag of the
    /// next question.
    fn restart(&mut self) -> Arc<AtomicBool> {
        self.checked.clear();
        self.request.ask()
    }
}

/// A file of the list and the name wanted for it.
pub(super) struct Wanted {
    /// Its place in the question's files.
    pub(super) at: usize,
    pub(super) name: String,
}

/// Which recipes give the example (and the second one) its name?
pub(super) struct Question {
    pub(super) files: Vec<PathBuf>,
    /// The place in the list of the first of `files`.
    pub(super) base: usize,
    pub(super) first: Wanted,
    pub(super) second: Option<Wanted>,
    pub(super) meta: Arc<dyn MetaSource>,
}

/// Another file under a proposal: its names and the new one's pieces, each
/// with its mark.
struct Sample {
    old: String,
    new: String,
    pieces: Vec<(String, i32)>,
}

pub(super) struct Offer {
    shape: Shape,
    notes: Vec<Note>,
    /// Files that get no name.
    failed: usize,
    /// Files that get a name another file gets too.
    pub(super) same: usize,
    /// Words of the old name that are kept as typed (see [`Proposal`]).
    missed: usize,
    /// The new names of the question's files.
    pub(super) names: Vec<Option<String>>,
    samples: Vec<Sample>,
    checked: Checked,
}

impl Offer {
    /// The better offer has the lower rank: names that clash are of no use,
    /// a name for few files hardly any, and one that keeps words of the old
    /// name as typed gives them to every file.
    fn rank(&self) -> (bool, bool, usize, bool) {
        (self.same > 0, self.failed * 2 >= self.names.len(), self.missed, self.failed > 0)
    }
}

pub(super) struct Answer {
    base: usize,
    pub(super) offers: Vec<Offer>,
}

/// Stem and extension, as the engine splits them.
fn split_path(p: &Path) -> (String, String) {
    let (stem, ext) = edict_engine::model::split_name(&file_name(p), item_at(p).kind);
    (stem, ext.unwrap_or_default())
}

fn facts(q: &Question, at: usize) -> Facts {
    let (path, meta) = (&q.files[at], &*q.meta);
    let item = item_at(path);
    let fs = edict_engine::fs::RealFs;
    let tz = jiff::tz::TimeZone::system();
    let tokens = ItemTokens::new(&item, &fs).with_meta(Some(meta));
    let mut dates = Vec::new();
    for token in ["best.date", "modified"] {
        if let Value::DateTime(z) = tokens.resolve(token, None, &tz) {
            for f in DATE_FORMATS {
                dates.push((token.to_owned(), (*f).to_owned(), z.strftime(f).to_string()));
            }
        }
    }
    // Text values only: names are handled apart, numbers and dates too.
    let values = token_chips(path, meta)
        .into_iter()
        .filter(|c| c.kind == "text" && !c.value.is_empty())
        .filter(|c| !matches!(c.name.as_str(), "name" | "stem" | "ext" | "kind") && !c.name.starts_with("orig."))
        .map(|c| (c.name.to_string(), nfc(&c.value).into_owned()))
        .collect();
    let composed = |p: &Path| {
        let (stem, ext) = split_path(p);
        (nfc(&stem).into_owned(), nfc(&ext).into_owned())
    };
    let (stem, ext) = composed(path);
    let siblings = q.files.iter().enumerate().filter(|(i, _)| *i != at).map(|(_, p)| composed(p).0).collect();
    Facts { stem, ext, index: q.base + at, siblings, values, dates }
}

/// The recipe of a proposal for a part of the list that starts at `base`:
/// its numbers go on as they do in the whole list.
fn from_place(proposal: &Proposal, base: usize) -> Recipe {
    let mut recipe = proposal.recipe.clone();
    for c in &mut recipe.counters {
        c.start += base as i64 * c.step;
    }
    for s in &mut recipe.steps {
        if let StepConfig::Number(n) = s {
            n.start += base as i64 * n.increment;
        }
    }
    recipe
}

/// What a proposal does to one file.
fn sample(path: &Path, new: &str) -> Sample {
    let old = file_name(path);
    // Where the old name is kept whole, what was added around it is marked;
    // a name built anew is shown plain (marking chance letters in common
    // only confuses).
    let (stem, _) = split_path(path);
    let pieces = match new.find(stem.as_str()).filter(|_| stem.chars().count() >= 2) {
        Some(at) => {
            let (before, rest) = new.split_at(at);
            let (kept, after) = rest.split_at(stem.len());
            // The extension is not news either.
            let (added, ext) = match after.rfind('.') {
                Some(dot) if old.ends_with(&after[dot..]) => after.split_at(dot),
                _ => (after, ""),
            };
            vec![(before, 3), (kept, 0), (added, 3), (ext, 0)]
        }
        None => vec![(new, 0)],
    };
    let pieces = pieces.into_iter().filter(|(t, _)| !t.is_empty()).map(|(t, mark)| (t.to_owned(), mark)).collect();
    Sample { old, new: new.to_owned(), pieces }
}

/// How many files get a name that another file of their folder gets too (in
/// any case: many systems see no difference).
fn same_names(files: &[PathBuf], names: &[Option<String>]) -> usize {
    let mut counts: HashMap<(Option<&Path>, String), usize> = HashMap::new();
    for (file, name) in files.iter().zip(names) {
        if let Some(name) = name {
            *counts.entry((file.parent(), name.to_lowercase())).or_default() += 1;
        }
    }
    counts.into_values().filter(|n| *n > 1).sum()
}

/// The recipes that answer `q`, best first. `None` once `cancel` is set.
pub(super) fn answer(q: &Question, cancel: &AtomicBool) -> Option<Answer> {
    let batch = Batch { meta: Some(q.meta.clone()), ..Default::default() };
    let items: Vec<edict_engine::Item> = q.files.iter().map(|p| item_at(p)).collect();
    // The names for the files from `from` on, up to `to`.
    let run = |proposal: &Proposal, from: usize, to: usize| -> Option<Vec<Option<String>>> {
        let recipe = from_place(proposal, q.base + from);
        let done = edict_engine::pipeline::evaluate_cancellable(&items[from..to], &recipe, &batch, cancel)?;
        Some(done.candidates.into_iter().map(|c| c.target.ok().map(|t| file_name(&t))).collect())
    };
    let examples = || std::iter::once(&q.first).chain(&q.second);
    // Read from the first example; with a second one that none of these
    // explains, read from that one too.
    let candidates: Vec<Proposal> = examples().flat_map(|e| example::propose(&facts(q, e.at), &nfc(&e.name))).collect();
    let mut offers: Vec<Offer> = Vec::new();
    let mut runs = 0;
    for proposal in candidates {
        // Only what really gives the wanted name (both, with a second
        // example) is offered. The examples alone are cheap to run, and most
        // readings that don't fit fall out there.
        let mut fits = true;
        for e in examples() {
            let name = run(&proposal, e.at, e.at + 1)?.swap_remove(0);
            fits = fits && name.is_some_and(|name| nfc(&name) == nfc(&e.name));
        }
        if !fits {
            continue;
        }
        let names = run(&proposal, 0, items.len())?;
        runs += 1;
        // The same names as an earlier proposal add nothing.
        if offers.iter().all(|o| o.names != names) {
            offers.push(Offer {
                shape: proposal.shape,
                notes: proposal.notes,
                failed: names.iter().filter(|n| n.is_none()).count(),
                same: same_names(&q.files, &names),
                missed: proposal.missed,
                samples: (q.files.iter().zip(&names).enumerate())
                    .filter(|(i, _)| *i != q.first.at)
                    .filter_map(|(_, (path, new))| Some(sample(path, new.as_ref()?)))
                    .take(3)
                    .collect(),
                names,
                checked: (proposal.recipe.steps, proposal.recipe.counters),
            });
        }
        if runs == FULL_RUNS {
            break;
        }
    }
    // Of equal rank, the likelier reading stays first.
    offers.sort_by_key(Offer::rank);
    offers.truncate(SHOWN);
    Some(Answer { base: q.base, offers })
}

impl Ctx {
    /// The example file (the selected one, else the first), its place in
    /// the list, and the list.
    fn example_file(&self) -> Option<(PathBuf, usize, Arc<Preview>)> {
        let preview = self.model.latest()?;
        let rows = &preview.plan.rows;
        let index = self.focus_path().and_then(|p| rows.iter().position(|r| r.source == p)).unwrap_or(0);
        let path = rows.get(index)?.source.clone();
        Some((path, index, preview))
    }

    /// A second file to check against: the next one, else the one before.
    fn second_file(preview: &Preview, index: usize) -> Option<(PathBuf, usize)> {
        let at = if index + 1 < preview.plan.rows.len() { index + 1 } else { index.checked_sub(1)? };
        Some((preview.plan.rows[at].source.clone(), at))
    }

    /// A name was typed by hand in the list: asks whether the others should be
    /// named like it. Beside steps it is an exception, not an example.
    pub(super) fn offer_as_example(&self, path: PathBuf, name: &str) {
        let Some(ui) = self.ui() else { return };
        let files = self.model.latest().map_or(0, |p| p.plan.rows.len());
        if files < 2 || name.is_empty() || name == file_name(&path) || !self.st.borrow().recipe.steps.is_empty() {
            return;
        }
        self.st.borrow_mut().example.offered = Some(path);
        self.toast_with(ui.global::<Strings>().invoke_follow_example(), ToastAction::FollowExample);
    }

    /// Opens the panel with the name typed in the list as the example.
    pub(super) fn follow_example(&self) {
        let Some(ui) = self.ui() else { return };
        ui.set_toast(SharedString::new());
        let Some(path) = self.st.borrow_mut().example.offered.take() else { return };
        let name = self.st.borrow().typed_names().get(&path).cloned();
        let (Some(name), Some(row)) = (name, self.model.row_of(&path)) else { return };
        self.press_row(row, false, false);
        self.example_reset();
        let panel = ui.global::<Example>();
        panel.set_wanted(name.as_str().into());
        panel.set_open(true);
        self.example_changed(&name);
    }

    /// Opens the panel's state for the current example file.
    pub(super) fn example_reset(&self) {
        let Some(ui) = self.ui() else { return };
        let panel = ui.global::<Example>();
        let file = self.example_file();
        let second = file.as_ref().and_then(|(_, i, preview)| Self::second_file(preview, *i));
        let second = second.map(|(p, _)| file_name(&p)).unwrap_or_default();
        let original = SharedString::from(file.map(|(p, _, _)| file_name(&p)).unwrap_or_default());
        panel.set_original(original.clone());
        panel.set_wanted(original);
        panel.set_second_original(second.as_str().into());
        panel.set_second_wanted(second.into());
        panel.set_second_edited(false);
        panel.set_tried(false);
        panel.set_proposals(ModelRc::default());
        let mut st = self.st.borrow_mut();
        st.example.restart();
        st.example.wanted.clear();
    }

    /// What the panel asks for; `None` while the example keeps its name.
    pub(super) fn example_question(&self) -> Option<Question> {
        let ui = self.ui()?;
        let panel = ui.global::<Example>();
        let (path, index, preview) = self.example_file()?;
        let base = index.saturating_sub(WINDOW / 2);
        // A name that differs from the present one; the extension may be left out.
        let example = |path: &Path, index: usize, typed: &str| {
            let name = example::full_name(typed, &split_path(path).1);
            (!name.is_empty() && nfc(&name) != nfc(&file_name(path))).then(|| Wanted { at: index - base, name })
        };
        let first = example(&path, index, &self.st.borrow().example.wanted)?;
        // The name the user corrected for the second file, if they did.
        let second = Self::second_file(&preview, index)
            .filter(|_| panel.get_second_edited())
            .and_then(|(p, at)| example(&p, at, &panel.get_second_wanted()));
        Some(Question {
            files: preview.plan.rows.iter().skip(base).take(WINDOW).map(|r| r.source.clone()).collect(),
            base,
            first,
            second,
            meta: self.worker.meta.clone(),
        })
    }

    /// The wanted name changed.
    pub(super) fn example_changed(&self, wanted: &str) {
        wanted.trim().clone_into(&mut self.st.borrow_mut().example.wanted);
        self.example_ask();
    }

    /// Asks for proposals; an older question is dropped.
    pub(super) fn example_ask(&self) {
        let question = self.example_question();
        let called_off = self.st.borrow_mut().example.restart();
        let Some(question) = question else {
            let Some(ui) = self.ui() else { return };
            let panel = ui.global::<Example>();
            panel.set_tried(false);
            panel.set_proposals(ModelRc::default());
            if !panel.get_second_edited() {
                panel.set_second_wanted(panel.get_second_original());
            }
            return;
        };
        self.latest(
            called_off,
            move |called_off| answer(&question, called_off),
            |c, answer| {
                if let Some(answer) = answer {
                    c.example_show(answer);
                }
            },
        );
    }

    /// Shows the answer to the last question.
    pub(super) fn example_show(&self, answer: Answer) {
        let Some(ui) = self.ui() else { return };
        let panel = ui.global::<Example>();
        let strings = ui.global::<Strings>();
        // The second file shows what the first proposal gives it, until the
        // user corrects it.
        if !panel.get_second_edited() {
            let guess = self.example_file().and_then(|(_, index, preview)| {
                let (_, at) = Self::second_file(&preview, index)?;
                answer.offers.first()?.names.get(at.checked_sub(answer.base)?)?.clone()
            });
            panel.set_second_wanted(guess.map_or_else(|| panel.get_second_original(), Into::into));
        }
        let (cards, checked): (Vec<_>, Vec<_>) =
            answer.offers.into_iter().map(|o| (card(&strings, &o), o.checked)).unzip();
        panel.set_tried(true);
        panel.set_proposals(list(cards));
        self.st.borrow_mut().example.checked = checked;
    }

    /// Makes a proposal the recipe (its steps replace the present ones).
    pub(super) fn example_use(&self, i: usize) {
        let Some(ui) = self.ui() else { return };
        let example = self.example_file().map(|(path, ..)| path);
        {
            let mut st = self.st.borrow_mut();
            let Some((steps, counters)) = st.example.checked.get(i).cloned() else { return };
            st.recipe.steps = steps;
            if !counters.is_empty() {
                st.recipe.counters = counters;
            }
            st.selected_step = 0;
            // The steps give the example its name now.
            if let Some(path) = example {
                st.set_name(path, None);
            }
            st.example.restart();
        }
        ui.global::<Example>().set_open(false);
        self.edited(Change::Recipe);
        self.toast_with(ui.global::<Strings>().invoke_example_applied(), ToastAction::UndoEdit);
    }
}

fn card(strings: &Strings<'_>, o: &Offer) -> crate::ExampleProposal {
    // What each number of the typed name stands for; the steps themselves
    // show once the proposal is used.
    let lines =
        (o.notes.iter()).map(|n| strings.invoke_example_note(n.kind.into(), n.text.as_str().into(), n.start as i32));
    let of = o.names.len() as i32;
    let same = (o.same > 0).then(|| strings.invoke_example_same(o.same as i32, of));
    let unfit = (o.failed > 0).then(|| strings.invoke_example_unfit(o.failed as i32, of));
    let samples = o.samples.iter().map(|s| {
        let parts = s.pieces.iter().map(|(text, kind)| DiffPart { text: text.into(), kind: *kind });
        crate::ExampleSample { original: s.old.as_str().into(), target: s.new.as_str().into(), parts: list(parts) }
    });
    crate::ExampleProposal {
        shape: match o.shape {
            Shape::Steps => "steps",
            Shape::Template => "template",
            Shape::FixedNumbers => "fixed",
        }
        .into(),
        lines: list(lines),
        warnings: list(same.into_iter().chain(unfit)),
        samples: list(samples),
    }
}
