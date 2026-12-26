//! Callbacks: inspect.

use super::*;

impl Ctx {
    /// The preview stops at another step, or at none. The recipe is the same,
    /// so this is no undo step.
    fn stop_changed(&self) {
        self.changed(false);
        self.refresh_workbench();
        self.show_counts();
    }
}

pub(super) fn wire_inspect(ui: &AppWindow, ctx: &Ctx) {
    let recipe = ui.global::<CurrentRecipe>();
    let inspect = ui.global::<Inspect>();

    on!(ctx, ui.on_mode_changed, |c, mode| {
        c.set_mode(mode);
    });
    on!(ctx, ui.on_layout_changed, |c, ratio| {
        c.st.borrow_mut().settings.layout.recipe_ratio = ratio;
        c.save_settings();
    });
    on!(ctx, ui.on_recipe_open_changed, |c, open| {
        c.st.borrow_mut().settings.layout.recipe_open_narrow = open;
        c.save_settings();
    });
    on!(ctx, recipe.on_inspect_step, |c, i| {
        c.st.borrow_mut().selected_step = i;
        c.set_mode(1);
    });
    on!(ctx, inspect.on_ratio_committed, |c, ratio| {
        c.st.borrow_mut().settings.layout.workbench_ratio = ratio;
        c.save_settings();
    });
    on!(ctx, inspect.on_random, |c| {
        let rows = c.wb_rows();
        let pick = c.st.borrow_mut().wb.pick_random(&rows);
        if let Some(p) = pick {
            c.wb_show(p);
        }
    });
    on!(ctx, inspect.on_pool_changed, |c, i| {
        c.st.borrow_mut().wb.pool = crate::workbench::Pool::from_index(i);
        let rows = c.wb_rows();
        let pick = c.st.borrow_mut().wb.pick_random(&rows);
        match pick {
            Some(p) => c.wb_show(p),
            None => c.refresh_workbench(),
        }
    });
    on!(ctx, inspect.on_back, |c| {
        if c.st.borrow_mut().wb.back() {
            c.wb_focus_changed();
        }
    });
    on!(ctx, inspect.on_forward, |c| {
        if c.st.borrow_mut().wb.forward() {
            c.wb_focus_changed();
        }
    });
    on!(ctx, inspect.on_pin, |c| {
        {
            let mut st = c.st.borrow_mut();
            if let Some(f) = st.wb.focus.clone() {
                st.wb.toggle_pin(&f);
            }
        }
        c.refresh_workbench();
    });
    on!(ctx, inspect.on_unpin, |c, i| {
        {
            let mut st = c.st.borrow_mut();
            if (i as usize) < st.wb.pins.len() {
                st.wb.pins.remove(i as usize);
            }
        }
        c.refresh_workbench();
    });
    on!(ctx, inspect.on_show_pin, |c, i| {
        let p = c.st.borrow().wb.pins.get(i as usize).cloned();
        if let Some(p) = p {
            c.wb_show(p);
        }
    });
    on!(ctx, inspect.on_search, |c, query| {
        let q = query.to_lowercase();
        let hits: Vec<PathBuf> = c
            .model
            .latest()
            .map(|p| {
                p.plan
                    .rows
                    .iter()
                    .map(|r| r.source.clone())
                    .filter(|s| s.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().contains(&q)))
                    .take(8)
                    .collect()
            })
            .unwrap_or_default();
        if let Some(ui) = c.ui() {
            let names = hits.iter().map(|h| {
                let (name, folder) = (file_name(h), h.parent().map(file_name).unwrap_or_default());
                SharedString::from(if folder.is_empty() { name } else { format!("{name}  ·  {folder}") })
            });
            ui.global::<Inspect>().set_search_results(list(names));
        }
        c.st.borrow_mut().wb.hits = hits;
    });
    on!(ctx, inspect.on_pick, |c, i| {
        let p = c.st.borrow().wb.hits.get(i as usize).cloned();
        if let Some(p) = p {
            c.wb_show(p);
        }
    });
    on!(ctx, inspect.on_stop, |c, i| {
        {
            let mut st = c.st.borrow_mut();
            let i = i as usize;
            st.wb.stop_at = if st.wb.stop_at == Some(i) { None } else { Some(i) };
            let n = st.recipe.steps.len();
            st.wb.clamp_stop(n);
        }
        c.stop_changed();
    });
    on!(ctx, inspect.on_clear_stop, |c| {
        c.st.borrow_mut().wb.stop_at = None;
        c.stop_changed();
    });
    on!(ctx, inspect.on_text_edited, |c, text| {
        c.st.borrow_mut().pending_text = Some(text.to_string());
        c.refresh_can_rename();
        let c2 = c.clone();
        c.text_timer.start(TimerMode::SingleShot, Duration::from_millis(300), move || c2.apply_text());
    });
    on!(ctx, inspect.on_next_problem, |c| {
        use edict_engine::plan::RowStatus;
        let Some(p) = c.model.latest() else { return };
        let rows = &p.plan.rows;
        let cur = c.st.borrow().wb.focus.clone();
        let start = cur.and_then(|f| rows.iter().position(|r| r.source == f)).map_or(0, |i| i + 1);
        let next = (0..rows.len())
            .map(|k| (start + k) % rows.len())
            .find(|&k| matches!(rows[k].status, RowStatus::Problems { .. }))
            .map(|k| rows[k].source.clone());
        if let Some(n) = next {
            c.wb_show(n);
        }
    });
}
