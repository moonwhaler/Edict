//! Builds the models the UI shows from the current state.

use super::*;

/// Shows `rows` through `current`. While the list keeps its shape, its rows
/// are updated in place and `None` is returned; the UI then keeps the
/// elements it has, so a field being typed in keeps the keyboard focus.
/// Otherwise the new model to set is returned.
fn sync<T: Clone + PartialEq + Keep + 'static>(
    current: &ModelRc<T>,
    rows: Vec<T>,
    same_shape: impl Fn(&T, &T) -> bool,
) -> Option<ModelRc<T>> {
    let model = current.as_any().downcast_ref::<VecModel<T>>();
    match model {
        Some(model) if model.row_count() == rows.len() && model.iter().zip(&rows).all(|(a, b)| same_shape(&a, b)) => {
            for (i, mut row) in rows.into_iter().enumerate() {
                if let Some(old) = model.row_data(i) {
                    row.keep(&old);
                }
                if model.row_data(i).as_ref() != Some(&row) {
                    model.set_row_data(i, row);
                }
            }
            None
        }
        _ => Some(ModelRc::new(VecModel::from(rows))),
    }
}

/// Lists nested in a row are kept too (updated in place), so typing inside
/// them keeps the focus as well.
trait Keep {
    fn keep(&mut self, _old: &Self) {}
}

impl Keep for StepCard {}

impl Keep for Field {
    fn keep(&mut self, old: &Self) {
        let Some(kept) = old.cond.as_any().downcast_ref::<VecModel<crate::CondRow>>() else { return };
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

/// Keeps `old`'s list (updated in place) when `new` has the same shape.
fn keep_rows<T: Clone + PartialEq + Keep + 'static>(
    new: &mut ModelRc<T>,
    old: &ModelRc<T>,
    same: impl Fn(&T, &T) -> bool,
) {
    if sync(old, new.iter().collect(), same).is_none() {
        *new = old.clone();
    }
}

fn same_part(a: &SentencePart, b: &SentencePart) -> bool {
    a.is_field == b.is_field && same_field(&a.field, &b.field)
}

impl Keep for crate::OptionSection {
    fn keep(&mut self, old: &Self) {
        keep_rows(&mut self.sentence, &old.sentence, same_part);
        keep_rows(&mut self.blocks, &old.blocks, same_field);
        keep_rows(&mut self.more, &old.more, same_field);
    }
}

impl Keep for SentencePart {
    fn keep(&mut self, old: &Self) {
        self.field.keep(&old.field);
    }
}

thread_local! {
    /// The selected file's values, as examples in condition rows.
    static HINTS: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
}

thread_local! {
    /// Pieces the recipe's "take apart the name" steps produce ("part.season").
    static PARTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// The values a condition can test, in picker order: pieces taken out of
/// the name first, then everything a file has.
pub(super) fn cond_tokens() -> Vec<String> {
    use edict_engine::metadata::Family;
    let mut out = PARTS.with(|p| p.borrow().clone());
    out.extend(
        edict_engine::tokens::TOKENS
            .iter()
            .filter(|t| !matches!(t.family, Family::Hash(_)) && !matches!(t.name, "dir" | "path" | "depth"))
            .map(|t| t.name.to_owned()),
    );
    out
}

/// Remembers the recipe's extracted parts; true when they changed.
fn note_parts(recipe: &Recipe) -> bool {
    let mut parts: Vec<String> = Vec::new();
    for step in &recipe.steps {
        if let edict_engine::steps::StepConfig::Extract(e) = step {
            for name in e.parts() {
                let token = format!("part.{name}");
                if !parts.contains(&token) {
                    parts.push(token);
                }
            }
        }
    }
    PARTS.with(|p| {
        let changed = *p.borrow() != parts;
        *p.borrow_mut() = parts;
        changed
    })
}

fn cond_rows(source: &str) -> (Vec<crate::CondRow>, bool, bool) {
    let Some(simple) = crate::cond_edit::parse(source) else { return (Vec::new(), false, false) };
    let tokens = cond_tokens();
    let rows = simple
        .rows
        .iter()
        .map(|r| {
            let ops = crate::cond_edit::ops_for(&r.token);
            crate::CondRow {
                token: r.token.as_str().into(),
                token_index: tokens.iter().position(|t| *t == r.token).map_or(-1, |i| i as i32),
                op: r.op.into(),
                op_index: ops.iter().position(|o| *o == r.op).map_or(-1, |i| i as i32),
                value: r.value.as_str().into(),
                ops: ModelRc::new(VecModel::from(ops.iter().map(|o| SharedString::from(*o)).collect::<Vec<_>>())),
                hint: HINTS.with(|h| h.borrow().get(&r.token).cloned().unwrap_or_default()).into(),
                date: crate::cond_edit::is_date(&r.token),
            }
        })
        .collect();
    (rows, simple.any, true)
}

fn same_field(a: &Field, b: &Field) -> bool {
    a.key == b.key && a.kind == b.kind
}

impl Ctx {
    /// "Applies to 37 of 412 files" for the selected step's condition and
    /// for the recipe's file filter.
    pub(super) fn refresh_cond_notes(&self) {
        let Some(ui) = self.ui() else { return };
        let strings = ui.global::<Strings>();
        let conditions = ui.global::<crate::Conditions>();
        let st = self.st.borrow();
        let preview = self.model.latest();
        let step = preview.as_ref().filter(|p| p.evaluated > 0).and_then(|p| {
            let left_out = *p.skipped.get(usize::try_from(st.selected_step).ok()?)?;
            Some(strings.invoke_applies_to((p.evaluated - left_out.min(p.evaluated)) as i32, p.evaluated as i32))
        });
        conditions.set_step_note(step.unwrap_or_default());
        let filter = preview
            .as_ref()
            .filter(|p| p.evaluated + p.when_dropped > 0)
            .map(|p| strings.invoke_applies_to(p.evaluated as i32, (p.evaluated + p.when_dropped) as i32));
        conditions.set_filter_note(filter.unwrap_or_default());
    }

    /// A value that differs between the files of every clash among `rows`,
    /// so adding it to the names tells them apart: (token, how to write it).
    /// The cheapest meaningful one wins; the original name always works for
    /// files of one folder. Large groups are not searched.
    fn tell_apart(&self, p: &crate::worker::Preview, rows: &[usize]) -> Option<(String, String)> {
        use edict_engine::plan::RowStatus;
        use edict_engine::problem::Problem;
        use edict_engine::tokens::ItemTokens;
        use edict_engine::value::Value;
        if rows.len() > 5000 {
            return None;
        }
        // Clash sets: a row and the rows it shares its new name with.
        let mut sets: HashMap<usize, Vec<usize>> = HashMap::new();
        for &i in rows {
            let RowStatus::Problems { problems } = &p.plan.rows[i].status else { continue };
            let with = problems.iter().find_map(|q| match q {
                Problem::DuplicateTarget { with } => Some(with.as_slice()),
                _ => None,
            });
            let id = with.into_iter().flatten().copied().chain([i]).min().unwrap_or(i);
            sets.entry(id).or_default().push(i);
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
                set.iter().all(|&i| {
                    let path = &p.plan.rows[i].source;
                    let root = path.parent().map(Path::to_path_buf).unwrap_or_default();
                    let item = edict_engine::Item::new(path.clone(), root, edict_engine::ItemKind::File);
                    let tokens = ItemTokens::new(&item, &fs).with_meta(Some(&*self.worker.meta));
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

    /// Groups the preview's problems by cause and lists the fixes for each.
    pub(super) fn refresh_problems(&self) {
        use edict_engine::resolve::{self, Cause};
        let Some(ui) = self.ui() else { return };
        let strings = ui.global::<Strings>();
        let mut st = self.st.borrow_mut();
        let preview = self.model.latest();
        let mut shown = Vec::new();
        let mut kept = Vec::new();
        let mut offers = Vec::new();
        for g in preview.as_ref().map(|p| resolve::groups(&p.plan)).unwrap_or_default() {
            let Some(p) = preview.as_ref() else { break };
            // Files left out of the rename have nothing to fix.
            let rows: Vec<usize> =
                g.rows.into_iter().filter(|&i| !p.excluded.get(i).copied().unwrap_or(false)).collect();
            if rows.is_empty() {
                continue;
            }
            let (cause, arg) = match &g.cause {
                Cause::Clash => ("clash", String::new()),
                Cause::UnsafeName => ("unsafe", String::new()),
                Cause::NameTooLong => ("long", String::new()),
                Cause::PathTooLong => ("path", String::new()),
                Cause::Missing { token, step } => {
                    let info =
                        step.and_then(|s| st.recipe.steps.get(s)).is_some_and(|s| recipe_edit::kind_of(s) == "info");
                    let name = if info {
                        strings.invoke_choice_label_for("field".into(), token.as_str().into()).to_string()
                    } else {
                        token.clone()
                    };
                    ("missing", name)
                }
                Cause::EmptyName => ("empty", String::new()),
                Cause::Folder => ("folder", String::new()),
                Cause::NotEnoughSpace => ("space", String::new()),
                Cause::Gone => ("gone", String::new()),
                Cause::Step { message, .. } => ("step", message.clone()),
                Cause::Group => ("group", String::new()),
                Cause::Other => ("other", String::new()),
            };
            let apart = if g.cause == Cause::Clash { self.tell_apart(p, &rows) } else { None };
            let apart_label =
                apart.as_ref().map(|(token, _)| strings.invoke_token_label(token.as_str().into())).unwrap_or_default();
            let fixes = crate::fixes::offers(&g.cause, &st.recipe, st.settings.portable, st.settings.policy, apart);
            shown.push(ProblemGroup {
                cause: cause.into(),
                arg: arg.into(),
                count: rows.len() as i32,
                fixes: {
                    // Counts start unknown (-1); trials fill them in.
                    let model = Rc::new(VecModel::from(
                        fixes
                            .iter()
                            .map(|f| FixOffer {
                                id: f.id().into(),
                                arg: if f.id() == "tell_apart" { apart_label.clone() } else { SharedString::new() },
                                solved: -1,
                                fresh: 0,
                            })
                            .collect::<Vec<_>>(),
                    ));
                    offers.push(model.clone());
                    ModelRc::from(model)
                },
            });
            kept.push((rows.iter().map(|&i| p.plan.rows[i].source.clone()).collect(), fixes));
        }
        st.problem_groups = kept;
        st.trials.offers = offers;
        drop(st);
        let problems = ui.global::<Problems>();
        let notes: Vec<crate::CoverageNote> = preview
            .as_ref()
            .map(|p| {
                p.coverage
                    .iter()
                    .map(|(token, have, total)| crate::CoverageNote {
                        token: token.as_str().into(),
                        have: *have as i32,
                        total: *total as i32,
                    })
                    .collect()
            })
            .unwrap_or_default();
        if !notes.is_empty() || problems.get_notes().row_count() > 0 {
            problems.set_notes(ModelRc::new(VecModel::from(notes)));
        }
        if shown.is_empty() && problems.get_groups().row_count() == 0 {
            return;
        }
        problems.set_groups(ModelRc::new(VecModel::from(shown)));
        if problems.get_open() {
            self.start_trials();
        }
    }

    /// Offers the starters that fit the loaded files while the recipe is
    /// still empty (and the offer wasn't closed).
    pub(super) fn refresh_goals(&self) {
        let Some(ui) = self.ui() else { return };
        let goals = ui.global::<Goals>();
        let st = self.st.borrow();
        let found = (st.recipe.steps.is_empty() && !st.goals_dismissed)
            .then(|| self.model.latest())
            .flatten()
            .and_then(|p| crate::goals::mostly(p.plan.rows.iter().map(|r| r.source.as_path())));
        let (title, cards) = match found {
            Some((kind, n, total)) => {
                let cards: Vec<GoalCard> = kind
                    .starters()
                    .iter()
                    .filter_map(|s| crate::goals::GALLERY.iter().find(|(id, _)| id == s))
                    .map(|(id, k)| GoalCard { id: (*id).into(), kind: (*k).into() })
                    .collect();
                (ui.global::<Strings>().invoke_mostly(kind.id().into(), n as i32, total as i32), cards)
            }
            None => (SharedString::new(), Vec::new()),
        };
        // Patterns in the names, unless the recipe already deals with them.
        let hints: Vec<crate::NameHint> = if st.goals_dismissed {
            Vec::new()
        } else {
            self.model
                .latest()
                .map(|p| crate::goals::hints(p.plan.rows.iter().take(20_000).map(|r| r.source.as_path())))
                .unwrap_or_default()
                .into_iter()
                .filter(|(h, _)| !st.recipe.steps.iter().any(|s| recipe_edit::kind_of(s) == h.step_kind()))
                .take(3)
                .map(|(h, n)| crate::NameHint { id: h.id().into(), count: n as i32 })
                .collect()
        };
        if hints.len() != goals.get_hints().row_count() || goals.get_hints().iter().zip(&hints).any(|(a, b)| a != *b) {
            goals.set_hints(ModelRc::new(VecModel::from(hints)));
        }
        goals.set_fitting_title(title);
        if goals.get_fitting().row_count() != cards.len() || !cards.is_empty() {
            goals.set_fitting(ModelRc::new(VecModel::from(cards)));
        }
    }

    pub(super) fn refresh_recipe(&self) {
        let Some(ui) = self.ui() else { return };
        let strings = ui.global::<Strings>();
        let label = |k: &str, v: &str| strings.invoke_choice_label_for(k.into(), v.into()).to_string();
        let st = self.st.borrow();
        if note_parts(&st.recipe) {
            ui.global::<crate::Conditions>().set_tokens(ModelRc::new(VecModel::from(
                cond_tokens().into_iter().map(SharedString::from).collect::<Vec<_>>(),
            )));
        }
        let cards: Vec<StepCard> = st
            .recipe
            .steps
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let group = s.group().unwrap_or_default();
                let block = recipe_edit::block(&st.recipe, i);
                let members = &st.recipe.steps[block.clone()];
                let above = i.checked_sub(1).and_then(|p| st.recipe.steps[p].group()).unwrap_or_default();
                StepCard {
                    kind: recipe_edit::kind_of(s).into(),
                    summary: recipe_edit::summary(s, &label).into(),
                    enabled: s.enabled(),
                    group: group.into(),
                    head: !group.is_empty() && block.start == i,
                    members: members.len() as i32,
                    group_on: members.iter().any(edict_engine::steps::StepConfig::enabled),
                    // A folded group says what is inside it.
                    group_summary: members
                        .iter()
                        .map(|m| strings.invoke_step_title(recipe_edit::kind_of(m).into()).to_string())
                        .collect::<Vec<_>>()
                        .join(" · ")
                        .into(),
                    hidden: !group.is_empty() && st.collapsed.contains(group),
                    above: if group.is_empty() { above.into() } else { SharedString::new() },
                }
            })
            .collect();
        if let Some(m) = sync(&ui.get_steps(), cards, |a, b| a.kind == b.kind) {
            ui.set_steps(m);
        }
        ui.set_selected_step(st.selected_step);
        let fields: Vec<Field> = if st.selected_step >= 0 {
            recipe_edit::fields(&st.recipe, st.selected_step as usize)
                .into_iter()
                .filter(|f| !f.hidden)
                .map(to_field)
                .collect()
        } else {
            Vec::new()
        };
        if let Some(m) = sync(&ui.get_fields(), fields, same_field) {
            ui.set_fields(m);
        }
        // The same fields laid out as a sentence, for the step editor.
        let form = match st.recipe.steps.get(st.selected_step.max(0) as usize) {
            Some(step) if st.selected_step >= 0 => {
                let text = strings.invoke_sentence(recipe_edit::kind_of(step).into());
                recipe_edit::form(&text, recipe_edit::fields(&st.recipe, st.selected_step as usize))
            }
            _ => recipe_edit::Form::default(),
        };
        let errors: Vec<SharedString> = form
            .sentence
            .iter()
            .filter_map(|p| p.field.as_ref())
            .filter(|f| !f.error.is_empty())
            .map(|f| {
                format!("{}: {}", strings.invoke_field_label(f.key.into()), crate::messages::localize(&f.error)).into()
            })
            .collect();
        let parts: Vec<SentencePart> = form
            .sentence
            .into_iter()
            .map(|p| SentencePart {
                text: p.text.into(),
                tail: p.tail.into(),
                is_field: p.field.is_some(),
                field: p.field.map(to_field).unwrap_or_default(),
            })
            .collect();
        let step_form = ui.global::<StepForm>();
        let part_shape =
            |a: &SentencePart, b: &SentencePart| a.is_field == b.is_field && same_field(&a.field, &b.field);
        if let Some(m) = sync(&step_form.get_sentence(), parts, part_shape) {
            step_form.set_sentence(m);
        }
        step_form.set_errors(ModelRc::new(VecModel::from(errors)));
        if let Some(m) = sync(&step_form.get_blocks(), form.blocks.into_iter().map(to_field).collect(), same_field) {
            step_form.set_blocks(m);
        }
        if let Some(m) = sync(&step_form.get_more(), form.more.into_iter().map(to_field).collect(), same_field) {
            step_form.set_more(m);
        }
        // The recipe's settings. How a run treats clashes and other systems'
        // rules are app settings, shown with the result because that is
        // where they matter.
        const POLICIES: [&str; 3] = ["fail", "skip", "suffix"];
        let policy = st.settings.policy.clamp(0, 2);
        let mut views = recipe_edit::options(&st.recipe);
        let blank = |key: &'static str, kind: recipe_edit::Kind| FieldView {
            key,
            kind,
            value: String::new(),
            checked: false,
            choices: &[],
            current: 0,
            spans: Vec::new(),
            error: String::new(),
            hidden: false,
        };
        views.push(FieldView {
            value: POLICIES[policy as usize].into(),
            choices: &POLICIES,
            current: policy as usize,
            ..blank("run.policy", recipe_edit::Kind::Choice)
        });
        views.push(FieldView { checked: st.settings.portable, ..blank("run.portable", recipe_edit::Kind::Switch) });
        // The destination only matters when files are moved or copied.
        let in_place = views.iter().any(|f| f.key == "output.mode" && f.value == "rename");
        let sections: Vec<crate::OptionSection> = [
            ("files", &["filter.extensions", "filter.when", "companions.enabled"][..]),
            (
                "order",
                &["order.by", "counter.start", "counter.step", "counter.reset_on", "order.desc", "counter.pad"][..],
            ),
            ("result", &["output.mode", "run.policy", "output.to", "output.verify", "run.portable"][..]),
            ("lookup", &["lookup.map", "lookup.file"][..]),
        ]
        .into_iter()
        .map(|(id, keys)| {
            let fields: Vec<FieldView> = keys
                .iter()
                .filter_map(|k| views.iter().find(|f| f.key == *k).cloned())
                .map(|f| FieldView { hidden: in_place && matches!(f.key, "output.to" | "output.verify"), ..f })
                .collect();
            let form = recipe_edit::form(&strings.invoke_option_sentence(id.into()), fields);
            let rows =
                |v: Vec<FieldView>| ModelRc::new(VecModel::from(v.into_iter().map(to_field).collect::<Vec<_>>()));
            crate::OptionSection {
                id: id.into(),
                sentence: ModelRc::new(VecModel::from(
                    form.sentence
                        .into_iter()
                        .map(|p| SentencePart {
                            text: p.text.into(),
                            tail: p.tail.into(),
                            is_field: p.field.is_some(),
                            field: p.field.map(to_field).unwrap_or_default(),
                        })
                        .collect::<Vec<_>>(),
                )),
                blocks: rows(form.blocks),
                more: rows(form.more),
            }
        })
        .collect();
        let options_form = ui.global::<crate::OptionsForm>();
        if let Some(m) = sync(&options_form.get_sections(), sections, |a, b| a.id == b.id) {
            options_form.set_sections(m);
        }
        let options: Vec<Field> = views.into_iter().map(to_field).collect();
        let value_of =
            |key: &str| options.iter().find(|f| f.key == key).map(|f| f.value.to_string()).unwrap_or_default();
        let files = match value_of("filter.extensions") {
            e if e.is_empty() => label("pool", "all"),
            e => e,
        };
        let summary = [
            files,
            label("order.by", &value_of("order.by")),
            label("output.mode", &value_of("output.mode")),
            label("run.policy", POLICIES[policy as usize]),
        ]
        .join(" · ");
        ui.global::<StepForm>().set_options_summary(summary.into());
        if let Some(m) = sync(&ui.get_options(), options, same_field) {
            ui.set_options(m);
        }
        ui.set_options_open(st.options_open);
        let params: Vec<ParamField> = st
            .recipe
            .params
            .iter()
            .map(|p| ParamField {
                id: p.id.clone().into(),
                prompt: p.prompt().into(),
                value: st.params.get(&p.id).cloned().or_else(|| p.default.clone()).unwrap_or_default().into(),
            })
            .collect();
        ui.set_params(ModelRc::new(VecModel::from(params)));
        let issues: Vec<SharedString> = recipe_issues(&st.recipe, recipe_base(st.source.as_deref()))
            .iter()
            .map(|i| crate::messages::localize(i).into())
            .collect();
        ui.set_issues(ModelRc::new(VecModel::from(issues)));
        ui.set_recipe_name(st.recipe.name.clone().into());
        ui.set_dirty(st.dirty);
        ui.set_readonly(st.readonly());
        let names: Vec<SharedString> = st.library.iter().map(|e| SharedString::from(e.name())).collect();
        ui.set_library_names(ModelRc::new(VecModel::from(names)));
        let current =
            st.source.as_ref().and_then(|s| st.library.iter().position(|e| &e.id == s)).map_or(-1, |i| i as i32);
        ui.set_library_current(current);
        let presets: Vec<SharedString> = st.presets.iter().map(|p| SharedString::from(p.name.clone())).collect();
        ui.set_preset_names(ModelRc::new(VecModel::from(presets)));
        self.refresh_goals();
        self.refresh_cond_notes();
        if st.mode == 1 && !st.from_text {
            let text = recipe::save(st.original.as_deref().unwrap_or(""), &st.recipe).unwrap_or_default();
            ui.set_recipe_text(text.into());
            ui.set_text_error(SharedString::new());
        }
        drop(st);
        self.refresh_result();
        self.refresh_workbench();
    }

    /// Shows `path` as the Workbench example.
    pub(super) fn wb_show(&self, path: PathBuf) {
        self.st.borrow_mut().wb.show(path);
        self.wb_focus_changed();
    }

    pub(super) fn wb_focus_changed(&self) {
        self.refresh_tokens();
        self.request_trace();
        self.refresh_workbench();
    }

    /// Everything the Workbench page shows, from the latest preview, the
    /// trace of the example and the recipe.
    pub(super) fn refresh_workbench(&self) {
        use edict_engine::pipeline::TraceState;
        use edict_engine::plan::RowStatus;

        use crate::workbench::diff;
        let Some(ui) = self.ui() else { return };
        let st = self.st.borrow();
        if st.mode != 1 {
            return;
        }
        let parts = |v: Vec<(String, i32)>| {
            ModelRc::new(VecModel::from(
                v.into_iter().map(|(text, kind)| DiffPart { text: text.into(), kind }).collect::<Vec<_>>(),
            ))
        };
        let name_of = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let roots: Vec<PathBuf> = st.inputs.paths.clone();
        // "Photos/2024" for /home/me/Photos/2024/x.jpg added as /home/me/Photos.
        let folder_of = |p: &Path| -> String {
            let parent = p.parent().unwrap_or(Path::new(""));
            for r in &roots {
                let base = if r.is_dir() { r.as_path() } else { r.parent().unwrap_or(Path::new("")) };
                if let Ok(rel) = parent.strip_prefix(base) {
                    let top = name_of(base);
                    let rel = rel.to_string_lossy();
                    return if rel.is_empty() { top } else { format!("{top}/{rel}") };
                }
            }
            parent.display().to_string()
        };
        let latest = self.model.latest();
        let rows: &[edict_engine::plan::Row] = latest.as_ref().map_or(&[], |p| &p.plan.rows);
        let target_of = |r: &edict_engine::plan::Row| r.final_path.as_ref().or(r.target.as_ref()).cloned();
        let focus = st.wb.focus.clone();
        let idx = focus.as_ref().and_then(|f| rows.iter().position(|r| &r.source == f));
        ui.set_wb_has_example(idx.is_some());
        ui.set_wb_file_count(rows.len() as i32);
        ui.set_wb_filter_text(st.recipe.filter.extensions.join(", ").into());
        ui.set_wb_output_mode(match st.recipe.output.as_ref().map(|o| o.mode) {
            Some(recipe::OutputMode::Move) => 1,
            Some(recipe::OutputMode::Copy) => 2,
            _ => 0,
        });
        ui.set_stop_at(st.wb.stop_at.map_or(-1, |s| s as i32));
        ui.set_wb_pool(st.wb.pool.index());
        ui.set_wb_can_back(st.wb.can_back());
        ui.set_wb_can_forward(st.wb.can_forward());
        ui.set_wb_pinned(focus.as_ref().is_some_and(|f| st.wb.pins.contains(f)));

        // Header
        let (mut problem_step, mut problem_text) = (-1, String::new());
        if let (Some(i), Some(f)) = (idx, focus.as_ref()) {
            let row = &rows[i];
            let original = name_of(f);
            let target = target_of(row).unwrap_or_else(|| f.clone());
            ui.set_wb_folder(folder_of(f).into());
            ui.set_wb_original(original.clone().into());
            ui.set_wb_target(parts(diff(&original, &name_of(&target), false)));
            let dest = match latest.as_ref().and_then(|p| p.dest.as_ref()) {
                Some(d) => target
                    .parent()
                    .and_then(|tp| tp.strip_prefix(d).ok())
                    .map(|rel| format!("{}/{}", name_of(d), rel.display()))
                    .unwrap_or_default(),
                None if target.parent() != f.parent() => folder_of(&target),
                None => String::new(),
            };
            ui.set_wb_dest(dest.trim_end_matches('/').to_owned().into());
            if let RowStatus::Problems { problems } = &row.status {
                problem_text = problems.iter().map(ToString::to_string).collect::<Vec<_>>().join("; ");
            }
            let roles = latest.as_ref().map(|p| p.roles.clone()).unwrap_or_default();
            let companions: Vec<CompanionRow> = (i + 1..rows.len())
                .take_while(|&k| roles.get(k) == Some(&2))
                .map(|k| CompanionRow {
                    original: name_of(&rows[k].source).into(),
                    target: target_of(&rows[k]).map(|t| name_of(&t)).unwrap_or_else(|| name_of(&rows[k].source)).into(),
                })
                .collect();
            ui.set_wb_companions(ModelRc::new(VecModel::from(companions)));
        } else {
            ui.set_wb_folder(SharedString::new());
            ui.set_wb_original(SharedString::new());
            ui.set_wb_target(parts(Vec::new()));
            ui.set_wb_dest(SharedString::new());
            ui.set_wb_companions(ModelRc::new(VecModel::from(Vec::<CompanionRow>::new())));
        }

        // Flow: the name after every step, changes marked.
        let trace = st.trace.as_ref().filter(|t| idx.is_some() && focus.as_deref().is_some_and(|f| t.path == f));
        ui.set_wb_companion_of(trace.and_then(|t| t.companion_of.as_deref()).map(&name_of).unwrap_or_default().into());
        let label = |k: &str, v: &str| ui.global::<Strings>().invoke_choice_label_for(k.into(), v.into()).to_string();
        // Trace names are "folders/file": rows show the file name, and the
        // folder only where a step changed it.
        let split = |s: &str| -> (String, String) {
            match s.rsplit_once('/') {
                Some((d, f)) => (d.to_owned(), f.to_owned()),
                None => (String::new(), s.to_owned()),
            }
        };
        let mut prev = trace.map(|t| t.before.clone()).unwrap_or_default();
        let flow: Vec<FlowRow> = st
            .recipe
            .steps
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let stopped = st.wb.stop_at.is_some_and(|k| i > k);
                let state = trace.and_then(|t| t.steps.get(i)).map(|t| &t.state);
                let (prev_dir, prev_file) = split(&prev);
                let same = Vec::new;
                let mut folder = String::new();
                let (code, name, note) = match state {
                    _ if stopped => (6, same(), String::new()),
                    Some(TraceState::Done(n)) => {
                        let (dir, file) = split(n);
                        let d = crate::workbench::change_summary(&diff(&prev_file, &file, true));
                        if dir != prev_dir {
                            folder = dir;
                        }
                        prev = n.clone();
                        (1, d, String::new())
                    }
                    Some(TraceState::Skipped) => (2, same(), String::new()),
                    Some(TraceState::Disabled) => (3, same(), String::new()),
                    Some(TraceState::Failed(m)) => {
                        if problem_step < 0 {
                            problem_step = i as i32;
                            problem_text = m.clone();
                        }
                        (4, Vec::new(), m.clone())
                    }
                    Some(TraceState::NotReached) => (5, Vec::new(), String::new()),
                    None => (0, Vec::new(), String::new()),
                };
                FlowRow {
                    kind: recipe_edit::kind_of(s).into(),
                    summary: recipe_edit::summary(s, &label).into(),
                    enabled: s.enabled(),
                    name: parts(name),
                    folder: folder.into(),
                    state: code,
                    note: note.into(),
                }
            })
            .collect();
        ui.set_wb_flow(ModelRc::new(VecModel::from(flow)));
        ui.set_wb_problem_step(problem_step);
        ui.set_wb_problem_text(problem_text.into());

        // Key facts of the example.
        let facts: Vec<TokenChip> = ui
            .get_tokens()
            .iter()
            .filter(|t| {
                !t.value.is_empty()
                    && matches!(
                        t.name.as_str(),
                        "size"
                            | "modified"
                            | "media.date"
                            | "exif.model"
                            | "audio.artist"
                            | "audio.album"
                            | "audio.track"
                    )
            })
            // Sizes read better as "2.4 MB" than as a byte count.
            .map(|mut t| {
                if let ("size", Ok(bytes)) = (t.name.as_str(), t.value.parse::<u64>()) {
                    t.value = crate::preview::human_size(bytes).into();
                    t.name = "size.human".into();
                }
                t
            })
            .collect();
        ui.set_wb_facts(ModelRc::new(VecModel::from(facts)));

        // Pinned files: their end result from the preview.
        let pins: Vec<PinRow> = st
            .wb
            .pins
            .iter()
            .filter_map(|p| rows.iter().find(|r| &r.source == p))
            .map(|r| {
                let original = name_of(&r.source);
                let target = target_of(r).map(|t| name_of(&t)).unwrap_or_else(|| original.clone());
                PinRow {
                    folder: folder_of(&r.source).into(),
                    original: original.clone().into(),
                    target: parts(diff(&original, &target, false)),
                    problem: matches!(r.status, RowStatus::Problems { .. }),
                }
            })
            .collect();
        ui.set_wb_pins(ModelRc::new(VecModel::from(pins)));
    }

    /// Rows of the latest preview for the random picker.
    pub(super) fn wb_rows(&self) -> Vec<(PathBuf, crate::workbench::RowKind)> {
        use edict_engine::plan::RowStatus;

        use crate::workbench::RowKind;
        let Some(p) = self.model.latest() else { return Vec::new() };
        p.plan
            .rows
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let kind = match &r.status {
                    _ if p.excluded.get(i).copied().unwrap_or(false) => RowKind::Unchanged,
                    RowStatus::Problems { .. } => RowKind::Problem,
                    RowStatus::Ok => RowKind::Changed,
                    RowStatus::Unchanged => RowKind::Unchanged,
                };
                (r.source.clone(), kind)
            })
            .collect()
    }

    /// Switches between Simple (0) and Workbench (1).
    pub(super) fn set_mode(&self, mode: i32) {
        let stop_cleared = {
            let mut st = self.st.borrow_mut();
            st.mode = mode;
            st.settings.layout.mode = mode;
            if mode == 1 && st.wb.focus.is_none() {
                let first = self.model.selection().into_iter().next().or_else(|| self.model.source(0));
                if let Some(f) = first {
                    st.wb.show(f);
                }
            }
            mode == 0 && st.wb.stop_at.take().is_some()
        };
        if let Some(ui) = self.ui() {
            ui.set_mode(mode);
        }
        self.save_settings();
        if stop_cleared {
            self.changed(false);
        }
        self.refresh_recipe();
        self.wb_focus_changed();
        self.show_counts();
    }

    /// Applies recipe text typed in the Workbench, if it is valid.
    pub(super) fn apply_text(&self) {
        let Some(text) = self.st.borrow_mut().pending_text.take() else { return };
        let Some(ui) = self.ui() else { return };
        let base = recipe_base(self.st.borrow().source.as_deref()).map(Path::to_path_buf);
        match recipe::parse_with_base(&text, base.as_deref()) {
            Ok(loaded) => {
                {
                    let mut st = self.st.borrow_mut();
                    st.recipe = loaded.recipe;
                    st.original = Some(text);
                    st.dirty = true;
                    let n = st.recipe.steps.len();
                    st.wb.clamp_stop(n);
                    if st.selected_step >= n as i32 {
                        st.selected_step = -1;
                    }
                    st.from_text = true;
                }
                ui.set_text_error(SharedString::new());
                self.checkpoint();
                self.refresh_recipe();
                self.st.borrow_mut().from_text = false;
                self.changed(false);
            }
            Err(e) => {
                let msg = e.to_string();
                ui.set_text_error(msg.lines().take(3).collect::<Vec<_>>().join(" ").into());
            }
        }
    }

    /// The step editor's result line: what the selected step does to the
    /// focused file.
    pub(super) fn refresh_result(&self) {
        let Some(ui) = self.ui() else { return };
        let st = self.st.borrow();
        let (state, before, after, folder) = result_line(st.trace.as_ref(), st.selected_step);
        ui.set_result_state(state);
        ui.set_result_before(before.into());
        ui.set_result_after(after.into());
        ui.set_result_folder(folder.into());
    }

    /// Re-traces the focused file after the selection changed.
    /// The file the result line and the Workbench follow: the Workbench's
    /// example, or the Simple selection (else the first row).
    pub(super) fn focus_path(&self) -> Option<PathBuf> {
        let st = self.st.borrow();
        let wb = if st.mode == 1 { st.wb.focus.clone() } else { None };
        drop(st);
        wb.or_else(|| self.model.selection().into_iter().next()).or_else(|| self.model.source(0))
    }

    pub(super) fn request_trace(&self) {
        if let Some(path) = self.focus_path() {
            self.worker.trace(self.st.borrow().generation, path);
        }
    }

    /// Token chips from the selected row (or the first one).
    pub(super) fn refresh_tokens(&self) {
        let Some(ui) = self.ui() else { return };
        let focus = self.focus_path();
        let chips = focus.as_ref().map(|p| token_chips(p, &*self.worker.meta)).unwrap_or_default();
        HINTS.with(|h| {
            *h.borrow_mut() = chips
                .iter()
                .filter(|c| !c.value.is_empty())
                .map(|c| (c.name.to_string(), c.value.to_string()))
                .collect();
        });
        // The details panel: the values this file really has.
        let details = ui.global::<crate::Details>();
        details.set_file(
            focus
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
                .into(),
        );
        let values: Vec<crate::FileValue> = chips
            .iter()
            .filter(|c| !c.value.is_empty() && c.name != "n")
            .map(|c| crate::FileValue {
                name: c.name.clone(),
                value: c.value.clone(),
                group: c.group.clone(),
                have: 0,
                total: 0,
            })
            .collect();
        details.set_values(ModelRc::new(VecModel::from(values)));
        self.apply_value_counts(&ui);
        ui.set_tokens(ModelRc::new(VecModel::from(chips)));
    }
}

pub(super) fn to_field(f: FieldView) -> Field {
    let (cond, cond_any, cond_simple) =
        if f.kind == recipe_edit::Kind::Condition { cond_rows(&f.value) } else { (Vec::new(), false, false) };
    Field {
        cond: ModelRc::new(VecModel::from(cond)),
        cond_any,
        cond_simple,
        key: f.key.into(),
        kind: f.kind as i32,
        value: f.value.into(),
        checked: f.checked,
        choices: ModelRc::new(VecModel::from(f.choices.iter().map(|c| SharedString::from(*c)).collect::<Vec<_>>())),
        current: i32::try_from(f.current).unwrap_or(-1),
        spans: ModelRc::new(VecModel::from(
            f.spans.into_iter().map(|(text, kind)| Span { text: text.into(), kind }).collect::<Vec<_>>(),
        )),
        error: crate::messages::localize(&f.error).into(),
    }
}

/// State (see `RecipePanel.result-state`), the name before the step and
/// the name after it (or the problem) for the step at `selected`.
/// Names are file names only; the fourth value is the new folder when the
/// step changed it (trace names are "folders/file").
pub(super) fn result_line(
    trace: Option<&edict_engine::pipeline::Trace>,
    selected: i32,
) -> (i32, String, String, String) {
    let (state, before, after) = result_line_full(trace, selected);
    let split = |s: &str| match s.rsplit_once('/') {
        Some((d, f)) => (d.to_owned(), f.to_owned()),
        None => (String::new(), s.to_owned()),
    };
    let (bd, bf) = split(&before);
    if state != 1 {
        return (state, bf, after, String::new());
    }
    let (ad, af) = split(&after);
    let folder = if ad != bd { ad } else { String::new() };
    (state, bf, af, folder)
}

pub(super) fn result_line_full(trace: Option<&edict_engine::pipeline::Trace>, selected: i32) -> (i32, String, String) {
    use edict_engine::pipeline::TraceState;
    let none = (0, String::new(), String::new());
    let (Some(t), Ok(sel)) = (trace, usize::try_from(selected)) else { return none };
    if let Some(p) = &t.companion_of {
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        return (6, t.before.clone(), name);
    }
    let Some(s) = t.steps.get(sel) else { return none };
    let before = t.steps[..sel]
        .iter()
        .rev()
        .find_map(|s| if let TraceState::Done(n) = &s.state { Some(n.clone()) } else { None })
        .unwrap_or_else(|| t.before.clone());
    match &s.state {
        TraceState::Done(n) => (1, before, n.clone()),
        TraceState::Skipped => (2, before, String::new()),
        TraceState::Disabled => (3, before, String::new()),
        TraceState::Failed(m) => (4, before, m.clone()),
        TraceState::NotReached => (5, before, String::new()),
    }
}

/// The insert picker's groups, in order.
const TOKEN_GROUPS: &[&str] = &["file", "dates", "numbering", "music", "photo", "video", "document", "checksum"];

pub(super) fn token_group(t: &edict_engine::tokens::TokenInfo) -> &'static str {
    use edict_engine::metadata::Family;
    use edict_engine::value::ValueKind;
    if t.kind == ValueKind::DateTime {
        return "dates";
    }
    match t.family {
        Family::File => "file",
        Family::Audio => "music",
        Family::Image | Family::Media => "photo",
        Family::Video => "video",
        Family::Document => "document",
        Family::Hash(_) => "checksum",
    }
}

/// Every token for the insert picker, grouped, with its value for one file.
/// Hash values stay empty (computing one reads the whole file).
pub(super) fn token_chips(path: &Path, meta: &dyn edict_engine::metadata::MetaSource) -> Vec<TokenChip> {
    use edict_engine::metadata::Family;
    use edict_engine::tokens::{ItemTokens, TOKENS};
    use edict_engine::value::{Value, ValueKind};
    let kind = if path.is_dir() { edict_engine::ItemKind::Dir } else { edict_engine::ItemKind::File };
    let root = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let item = edict_engine::Item::new(path.to_path_buf(), root, kind);
    let fs = edict_engine::fs::RealFs;
    let tokens = ItemTokens::new(&item, &fs).with_meta(Some(meta));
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
