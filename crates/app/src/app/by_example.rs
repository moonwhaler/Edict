//! Rename by example: gathers what is known about the example file, asks
//! `example::propose` for recipes, and keeps only those that really give
//! the wanted name when run.

use edict_engine::tokens::ItemTokens;
use edict_engine::value::Value;

use super::*;
use crate::example::{self, Facts, Shape};

/// Files run through a proposal to check it and to show samples.
const CHECKED: usize = 3000;

/// Proposals shown at most: more than a glance can compare helps nobody.
const SHOWN: usize = 6;

/// A checked proposal: its steps and its counters.
pub(super) type Checked = (Vec<edict_engine::steps::StepConfig>, Vec<edict_engine::counter::CounterDef>);

impl Ctx {
    /// The example file (the selected one, else the first) and its place
    /// in the list.
    /// A second file to check against: the next one, else the one before.
    fn second_file(preview: &crate::worker::Preview, index: usize) -> Option<(PathBuf, usize)> {
        let at = if index + 1 < preview.plan.rows.len() { index + 1 } else { index.checked_sub(1)? };
        Some((preview.plan.rows[at].source.clone(), at))
    }

    fn example_file(&self) -> Option<(PathBuf, usize, Arc<crate::worker::Preview>)> {
        let preview = self.model.latest()?;
        let path = self
            .focus_path()
            .filter(|p| preview.plan.rows.iter().any(|r| &r.source == p))
            .or_else(|| preview.plan.rows.first().map(|r| r.source.clone()))?;
        let index = preview.plan.rows.iter().position(|r| r.source == path)?;
        Some((path, index, preview))
    }

    fn example_facts(&self, path: &Path, index: usize) -> Facts {
        let item = edict_engine::Item::new(
            path.to_path_buf(),
            path.parent().map(Path::to_path_buf).unwrap_or_default(),
            edict_engine::ItemKind::File,
        );
        let fs = edict_engine::fs::RealFs;
        let tz = jiff::tz::TimeZone::system();
        let tokens = ItemTokens::new(&item, &fs).with_meta(Some(&*self.worker.meta));
        let mut dates = Vec::new();
        for token in ["best.date", "modified"] {
            if let Value::DateTime(z) = tokens.resolve(token, None, &tz) {
                for f in example::DATE_FORMATS {
                    dates.push((token.to_owned(), (*f).to_owned(), z.strftime(f).to_string()));
                }
            }
        }
        // Text values only: names are handled apart, numbers and dates too.
        let values = token_chips(path, &*self.worker.meta)
            .into_iter()
            .filter(|c| c.kind == "text" && !c.value.is_empty())
            .filter(|c| !matches!(c.name.as_str(), "name" | "stem" | "ext" | "kind") && !c.name.starts_with("orig."))
            .map(|c| (c.name.to_string(), c.value.to_string()))
            .collect();
        Facts {
            stem: path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
            ext: path.extension().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
            index,
            values,
            dates,
        }
    }

    /// Opens the panel's state for the current example file.
    pub(super) fn example_reset(&self) {
        let Some(ui) = self.ui() else { return };
        let panel = ui.global::<crate::Example>();
        let file = self.example_file();
        let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let second = file.as_ref().and_then(|(_, i, preview)| Self::second_file(preview, *i)).map(|(p, _)| name(&p));
        panel.set_original(file.map(|(p, _, _)| name(&p)).unwrap_or_default().into());
        panel.set_second_original(second.clone().unwrap_or_default().into());
        panel.set_second_wanted(second.unwrap_or_default().into());
        panel.set_second_edited(false);
        panel.set_tried(false);
        panel.set_proposals(ModelRc::default());
        let mut st = self.st.borrow_mut();
        st.example.clear();
        st.example_wanted.clear();
    }

    /// The wanted name changed: propose, check, show.
    pub(super) fn example_changed(&self, wanted: &str) {
        let Some(ui) = self.ui() else { return };
        let panel = ui.global::<crate::Example>();
        let wanted = wanted.trim();
        self.st.borrow_mut().example_wanted = wanted.to_owned();
        let Some((path, index, preview)) = self.example_file() else { return };
        let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let current = name(&path);
        let second = Self::second_file(&preview, index);
        if wanted.is_empty() || wanted == current {
            panel.set_tried(false);
            panel.set_proposals(ModelRc::default());
            if !panel.get_second_edited() {
                panel.set_second_wanted(second.map(|(p, _)| name(&p)).unwrap_or_default().into());
            }
            self.st.borrow_mut().example.clear();
            return;
        }
        // The name the user corrected for the second file, if they did.
        let second_wanted = panel.get_second_wanted().trim().to_owned();
        let must = second
            .as_ref()
            .filter(|(p, _)| panel.get_second_edited() && !second_wanted.is_empty() && second_wanted != name(p))
            .map(|(_, at)| (*at, second_wanted.clone()));
        // The files a proposal is run on: the list as shown, up to a limit
        // that includes both examples.
        let far = second.as_ref().map_or(index, |(_, at)| index.max(*at));
        let take = (far + 1).clamp(60, CHECKED);
        if far >= take {
            return;
        }
        let items: Vec<edict_engine::Item> = preview
            .plan
            .rows
            .iter()
            .take(take)
            .map(|r| {
                let root = r.source.parent().map(Path::to_path_buf).unwrap_or_default();
                edict_engine::Item::new(r.source.clone(), root, edict_engine::ItemKind::File)
            })
            .collect();
        let batch = edict_engine::steps::Batch {
            meta: Some(self.worker.meta.clone() as Arc<dyn edict_engine::metadata::MetaSource>),
            ..Default::default()
        };
        let strings = ui.global::<Strings>();
        // Read from the first example; with a second one that none of these
        // explains, read from that one too.
        let mut candidates = example::propose(&self.example_facts(&path, index), wanted);
        if let (Some((at, text)), Some((p2, _))) = (&must, &second) {
            candidates.extend(example::propose(&self.example_facts(p2, *at), text));
        }
        // Each candidate is first run on the files up to the examples only:
        // cheap, and most that don't give the wanted names fall out there.
        let head = &items[..=far];
        let fits = |names: &[Option<String>]| {
            names.get(index).and_then(Option::as_deref) == Some(wanted)
                && must
                    .as_ref()
                    .is_none_or(|(at, text)| names.get(*at).and_then(Option::as_deref) == Some(text.as_str()))
        };
        let run = |recipe: &Recipe, items: &[edict_engine::Item]| -> Vec<Option<String>> {
            edict_engine::evaluate(items, recipe, &batch)
                .candidates
                .into_iter()
                .map(|c| c.target.ok().and_then(|t| t.file_name().map(|n| n.to_string_lossy().into_owned())))
                .collect()
        };
        // Long lists: fewer full runs, so typing stays fluid.
        let full_runs = if take > 500 { 12 } else { 40 };
        let mut ran = 0;
        // With how many files got no name, to put what fits all files first.
        let mut shown: Vec<(usize, crate::ExampleProposal, Checked)> = Vec::new();
        let mut seen: Vec<Vec<Option<String>>> = Vec::new();
        let mut second_guess: Option<String> = None;
        for proposal in candidates {
            let mut recipe = Recipe::new("example");
            recipe.steps = proposal.recipe.steps.clone();
            recipe.counters = proposal.recipe.counters.clone();
            // Only what really gives the wanted name (both, with a second
            // example) is offered.
            if ran >= full_runs || !fits(&run(&recipe, head)) {
                continue;
            }
            ran += 1;
            let names = run(&recipe, &items);
            // The same names as an earlier proposal add nothing.
            if seen.contains(&names) {
                continue;
            }
            seen.push(names.clone());
            let failed = names.iter().filter(|n| n.is_none()).count();
            let samples: Vec<crate::ExampleSample> = items
                .iter()
                .zip(&names)
                .filter(|(i, _)| i.path != path)
                .filter_map(|(i, n)| {
                    let (old, new) = (name(&i.path), n.as_ref()?);
                    // Where the old name is kept whole, what was added around
                    // it is marked; a name built anew is shown plain (marking
                    // chance letters in common only confuses).
                    let stem = i.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                    let pieces: Vec<(&str, i32)> = match new.find(stem.as_str()).filter(|_| stem.chars().count() >= 2) {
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
                        None => vec![(new.as_str(), 0)],
                    };
                    let parts: Vec<DiffPart> = pieces
                        .into_iter()
                        .filter(|(t, _)| !t.is_empty())
                        .map(|(text, kind)| DiffPart { text: text.into(), kind })
                        .collect();
                    Some(crate::ExampleSample {
                        original: old.into(),
                        target: new.as_str().into(),
                        parts: ModelRc::new(VecModel::from(parts)),
                    })
                })
                .take(3)
                .collect();
            // What each number of the typed name stands for; the steps
            // themselves show once the proposal is used.
            let mut lines: Vec<SharedString> = proposal
                .notes
                .iter()
                .map(|n| strings.invoke_example_note(n.kind.into(), n.text.as_str().into(), n.start as i32))
                .collect();
            if failed > 0 {
                lines.push(strings.invoke_example_unfit(failed as i32, names.len() as i32));
            }
            let card = crate::ExampleProposal {
                shape: match proposal.shape {
                    Shape::Steps => "steps",
                    Shape::Template => "template",
                    Shape::FixedNumbers => "fixed",
                }
                .into(),
                lines: ModelRc::new(VecModel::from(lines)),
                unfit: failed > 0,
                samples: ModelRc::new(VecModel::from(samples)),
            };
            // 0: every file gets a name; 1: some don't; 2: most don't.
            let bucket = if failed == 0 {
                0
            } else if failed * 2 < names.len() {
                1
            } else {
                2
            };
            if second_guess.is_none() || bucket == 0 && shown.iter().all(|(b, _, _)| *b > 0) {
                second_guess = second.as_ref().and_then(|(_, at)| names.get(*at).cloned().flatten()).or(second_guess);
            }
            shown.push((bucket, card, (proposal.recipe.steps, proposal.recipe.counters)));
        }
        // What names every file comes first; the order is otherwise kept.
        shown.sort_by_key(|(bucket, _, _)| *bucket);
        shown.truncate(SHOWN);
        let (shown, kept): (Vec<crate::ExampleProposal>, Vec<Checked>) =
            shown.into_iter().map(|(_, c, k)| (c, k)).unzip();
        // The second file shows what the first proposal gives it, until the
        // user corrects it.
        if !panel.get_second_edited() {
            let fallback = second.as_ref().map(|(p, _)| name(p)).unwrap_or_default();
            panel.set_second_wanted(second_guess.unwrap_or(fallback).into());
        }
        panel.set_tried(true);
        panel.set_proposals(ModelRc::new(VecModel::from(shown)));
        self.st.borrow_mut().example = kept;
    }

    /// The second example changed: the same question again, with it.
    pub(super) fn example_second_changed(&self) {
        let wanted = self.st.borrow().example_wanted.clone();
        self.example_changed(&wanted);
    }

    /// Makes a proposal the recipe (its steps replace the present ones).
    pub(super) fn example_use(&self, i: usize) {
        let Some(ui) = self.ui() else { return };
        {
            let mut st = self.st.borrow_mut();
            let Some((steps, counters)) = st.example.get(i).cloned() else { return };
            st.recipe.steps = steps;
            if !counters.is_empty() {
                st.recipe.counters = counters;
            }
            st.selected_step = 0;
            st.example.clear();
        }
        ui.global::<crate::Example>().set_open(false);
        self.recipe_changed();
        self.toast_edit(ui.global::<Strings>().invoke_example_applied());
    }
}
