//! The settings of the selected step and of the recipe, laid out as sentences
//! (`StepForm`, `OptionsForm`).

use edict_engine::pipeline::{Trace, TraceState};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use super::conditions::cond_rows;
use super::issues::problem_texts;
use super::{Keep, file_name, keep_rows, list, split_folder, sync};
use crate::app::{Ctx, State};
use crate::messages::texts;
use crate::recipe_edit::{self, FieldView, Form, Kind, Piece};
use crate::session::Checks;
use crate::{AppWindow, CondRow, Field, OptionSection, OptionsForm, Place, SentencePart, Span, StepForm, Strings};

impl Keep for Field {
    fn keep(&mut self, old: &Self) {
        let Some(kept) = old.cond.as_any().downcast_ref::<VecModel<CondRow>>() else { return };
        if kept.row_count() != self.cond.row_count() {
            return;
        }
        for (i, row) in self.cond.iter().enumerate() {
            if kept.row_data(i).as_ref() != Some(&row) {
                kept.set_row_data(i, row);
            }
        }
        self.cond = old.cond.clone();
    }
}

impl Keep for SharedString {}

impl Keep for SentencePart {
    fn keep(&mut self, old: &Self) {
        self.field.keep(&old.field);
    }
}

impl Keep for OptionSection {
    fn keep(&mut self, old: &Self) {
        keep_rows(&mut self.sentence, &old.sentence, same_part);
        keep_rows(&mut self.blocks, &old.blocks, same_field);
        keep_rows(&mut self.more, &old.more, same_field);
    }
}

fn same_field(a: &Field, b: &Field) -> bool {
    a.key == b.key && a.kind == b.kind
}

fn same_part(a: &SentencePart, b: &SentencePart) -> bool {
    a.is_field == b.is_field && same_field(&a.field, &b.field)
}

fn to_field(f: FieldView) -> Field {
    let (cond, cond_any, cond_simple) =
        if f.kind == Kind::Condition { cond_rows(&f.value) } else { (Vec::new(), false, false) };
    Field {
        cond: list(cond),
        cond_any,
        cond_simple,
        key: f.key.into(),
        kind: f.kind as i32,
        value: f.value.into(),
        checked: f.checked,
        choices: list(f.choices.iter().map(|c| SharedString::from(*c))),
        current: i32::try_from(f.current).unwrap_or(-1),
        spans: list(f.spans.into_iter().map(|(text, kind)| Span { text: text.into(), kind })),
        error: texts(&f.errors).into(),
    }
}

fn to_fields(views: Vec<FieldView>) -> Vec<Field> {
    views.into_iter().map(to_field).collect()
}

fn to_sentence(pieces: Vec<Piece>) -> Vec<SentencePart> {
    pieces
        .into_iter()
        .map(|p| SentencePart {
            text: p.text.into(),
            tail: p.tail.into(),
            is_field: p.field.is_some(),
            field: p.field.map(to_field).unwrap_or_default(),
        })
        .collect()
}

/// The problems of the fields in a sentence, which has no room for them:
/// "Start at: Enter a whole number."
fn sentence_errors(strings: &Strings, sentence: &[Piece]) -> ModelRc<SharedString> {
    list(
        sentence
            .iter()
            .filter_map(|p| p.field.as_ref())
            .filter(|f| !f.errors.is_empty())
            .map(|f| SharedString::from(format!("{}: {}", strings.invoke_field_label(f.key.into()), texts(&f.errors)))),
    )
}

/// The selected step's fields, laid out for the step editor.
pub(super) fn show_step(ui: &AppWindow, st: &State) {
    let strings = ui.global::<Strings>();
    let selected = usize::try_from(st.selected_step).ok().and_then(|i| Some((i, st.recipe.steps.get(i)?)));
    let form = selected.map_or_else(Form::default, |(i, step)| {
        let mut fields = recipe_edit::fields(&st.recipe, i);
        if let Some(typed) = &st.typed_format {
            recipe_edit::keep_custom_format(&mut fields, typed);
        }
        st.refused.show_in(st.selected_step, &mut fields);
        recipe_edit::form(&strings.invoke_sentence(recipe_edit::kind_of(step).into()), fields)
    });
    let shown = ui.global::<StepForm>();
    shown.set_errors(sentence_errors(&strings, &form.sentence));
    if let Some(m) = sync(&shown.get_sentence(), to_sentence(form.sentence), same_part) {
        shown.set_sentence(m);
    }
    if let Some(m) = sync(&shown.get_blocks(), to_fields(form.blocks), same_field) {
        shown.set_blocks(m);
    }
    if let Some(m) = sync(&shown.get_more(), to_fields(form.more), same_field) {
        shown.set_more(m);
    }
}

/// The sections of the recipe's settings, and the settings each one has.
const SECTIONS: [(&str, &[&str]); 4] = [
    ("files", &["filter.extensions", "filter.when", "companions.enabled"]),
    ("order", &["order.by", "counter.start", "counter.step", "counter.reset_on", "order.desc", "counter.pad"]),
    ("result", &["output.mode", "run.policy", "output.to", "output.verify", "run.portable"]),
    ("lookup", &["lookup.map", "lookup.file"]),
];

const POLICIES: [&str; 3] = ["fail", "skip", "suffix"];

/// How a run treats clashes and other systems' rules: settings of the app,
/// shown with the result because that is where they matter.
fn check_views(checks: Checks) -> [FieldView; 2] {
    let policy = checks.policy.clamp(0, 2) as usize;
    let portable = FieldView {
        key: "run.portable",
        kind: Kind::Switch,
        value: String::new(),
        checked: checks.portable,
        choices: Vec::new(),
        current: 0,
        spans: Vec::new(),
        errors: Vec::new(),
        hidden: false,
    };
    let policy = FieldView {
        key: "run.policy",
        kind: Kind::Choice,
        value: POLICIES[policy].into(),
        checked: false,
        choices: POLICIES.to_vec(),
        current: policy,
        ..portable.clone()
    };
    [policy, portable]
}

/// The recipe's settings in their sections, and a line that sums them up.
pub(super) fn show_options(ui: &AppWindow, st: &State) {
    let strings = ui.global::<Strings>();
    let mut views = recipe_edit::options(&st.recipe);
    views.extend(check_views(st.checks));
    st.refused.show_in(-1, &mut views);
    let value_of = |key: &str| views.iter().find(|f| f.key == key).map(|f| f.value.clone()).unwrap_or_default();
    // The destination only matters when files are moved or copied.
    let in_place = value_of("output.mode") == "rename";
    let sections = SECTIONS
        .into_iter()
        .map(|(id, keys)| {
            let fields: Vec<FieldView> = keys
                .iter()
                .filter_map(|k| views.iter().find(|f| f.key == *k).cloned())
                .map(|f| FieldView {
                    hidden: f.hidden || in_place && matches!(f.key, "output.to" | "output.verify"),
                    ..f
                })
                .collect();
            let form = recipe_edit::form(&strings.invoke_option_sentence(id.into()), fields);
            OptionSection {
                id: id.into(),
                errors: sentence_errors(&strings, &form.sentence),
                sentence: list(to_sentence(form.sentence)),
                blocks: list(to_fields(form.blocks)),
                more: list(to_fields(form.more)),
            }
        })
        .collect();
    let label = |k: &str, v: &str| strings.invoke_choice_label_for(k.into(), v.into()).to_string();
    let files = match value_of("filter.extensions") {
        e if e.is_empty() => label("pool", "all"),
        e => e,
    };
    let labelled = |key: &str| label(key, &value_of(key));
    let mut summary = vec![files, labelled("order.by"), labelled("output.mode")];
    // The usual way needs no mention.
    if st.checks.policy != 0 {
        summary.push(labelled("run.policy"));
    }
    let summary = summary.join(" · ");
    let shown = ui.global::<OptionsForm>();
    shown.set_open(st.options_open);
    shown.set_summary(summary.into());
    if let Some(m) = sync(&shown.get_sections(), sections, |a, b| a.id == b.id) {
        shown.set_sections(m);
    }
}

/// State (see `StepForm.result-state`), the name before the step and
/// the name after it (or the problem) for the step at `selected`.
/// Names are file names only; the fourth value is the new folder when the
/// step changed it (trace names are "folders/file").
pub(in crate::app) fn result_line(
    strings: &Strings,
    trace: Option<&Trace>,
    selected: i32,
) -> (i32, String, String, String) {
    let (state, before, after) = result_line_full(strings, trace, selected);
    let (bd, bf) = split_folder(&before);
    if state != 1 {
        return (state, bf, after, String::new());
    }
    let (ad, af) = split_folder(&after);
    let folder = if ad != bd { ad } else { String::new() };
    (state, bf, af, folder)
}

fn result_line_full(strings: &Strings, trace: Option<&Trace>, selected: i32) -> (i32, String, String) {
    let none = (0, String::new(), String::new());
    let (Some(t), Ok(sel)) = (trace, usize::try_from(selected)) else { return none };
    if let Some(p) = &t.companion_of {
        return (6, t.before.clone(), file_name(p));
    }
    let Some(s) = t.steps.get(sel) else { return none };
    let before = s.before.relative();
    match &s.state {
        TraceState::Done(n) => (1, before, n.clone()),
        TraceState::Skipped => (2, before, String::new()),
        TraceState::Disabled => (3, before, String::new()),
        TraceState::Failed(problems) => (4, before, problem_texts(strings, problems)),
        TraceState::NotReached => (5, before, String::new()),
    }
}

/// Where the selected step puts its text in the focused file's name.
fn show_places(ui: &AppWindow, st: &State) {
    let selected = usize::try_from(st.selected_step).ok();
    let traced = selected.and_then(|i| Some((st.recipe.steps.get(i)?, st.trace.as_ref()?.steps.get(i)?)));
    let places = traced
        .filter(|(_, t)| t.state != TraceState::NotReached)
        .and_then(|(step, t)| recipe_edit::places(step, &t.before));
    let line = ui.global::<Place>();
    let Some(places) = places else { return line.set_letters(list([])) };
    line.set_name(places.letters.concat().into());
    line.set_first(places.first as i32);
    line.set_last(places.last as i32);
    line.set_at(places.at.map_or(-1, |at| at as i32));
    let letters = places.letters.into_iter().map(SharedString::from).collect();
    if let Some(m) = sync(&line.get_letters(), letters, |_, _| true) {
        line.set_letters(m);
    }
}

impl Ctx {
    /// The step editor's result line: what the selected step does to the
    /// focused file.
    pub(in crate::app) fn refresh_result(&self) {
        let Some(ui) = self.ui() else { return };
        let shown = ui.global::<StepForm>();
        let st = self.st.borrow();
        let (state, before, after, folder) = result_line(&ui.global::<Strings>(), st.trace.as_ref(), st.selected_step);
        shown.set_result_state(state);
        shown.set_result_before(before.into());
        shown.set_result_after(after.into());
        shown.set_result_folder(folder.into());
        show_places(&ui, &st);
    }
}
