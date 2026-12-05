//! Callbacks: inspect.

use super::*;

pub(super) fn wire_inspect(ui: &AppWindow, ctx: &Ctx) {
    macro_rules! on {
        ($name:ident, |$c:ident $(, $arg:ident)*| $body:block) => {{
            let $c = ctx.clone();
            ui.$name(move |$($arg),*| $body);
        }};
    }

    on!(on_mode_changed, |c, mode| {
        c.set_mode(mode);
    });
    on!(on_open_workbench, |c, i| {
        c.st.borrow_mut().selected_step = i;
        c.set_mode(1);
    });
    on!(on_wb_ratio_committed, |c, ratio| {
        c.st.borrow_mut().settings.layout.workbench_ratio = ratio;
        c.save_settings();
    });
    on!(on_wb_random, |c| {
        let rows = c.wb_rows();
        let pick = c.st.borrow_mut().wb.pick_random(&rows);
        if let Some(p) = pick {
            c.wb_show(p);
        }
    });
    on!(on_wb_pool_changed, |c, i| {
        c.st.borrow_mut().wb.pool = crate::workbench::Pool::from_index(i);
        let rows = c.wb_rows();
        let pick = c.st.borrow_mut().wb.pick_random(&rows);
        match pick {
            Some(p) => c.wb_show(p),
            None => c.refresh_workbench(),
        }
    });
    on!(on_wb_back, |c| {
        if c.st.borrow_mut().wb.back() {
            c.wb_focus_changed();
        }
    });
    on!(on_wb_forward, |c| {
        if c.st.borrow_mut().wb.forward() {
            c.wb_focus_changed();
        }
    });
    on!(on_wb_pin, |c| {
        {
            let mut st = c.st.borrow_mut();
            if let Some(f) = st.wb.focus.clone() {
                st.wb.toggle_pin(&f);
            }
        }
        c.refresh_workbench();
    });
    on!(on_wb_unpin, |c, i| {
        {
            let mut st = c.st.borrow_mut();
            if (i as usize) < st.wb.pins.len() {
                st.wb.pins.remove(i as usize);
            }
        }
        c.refresh_workbench();
    });
    on!(on_wb_show_pin, |c, i| {
        let p = c.st.borrow().wb.pins.get(i as usize).cloned();
        if let Some(p) = p {
            c.wb_show(p);
        }
    });
    on!(on_wb_search, |c, query| {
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
            let names: Vec<SharedString> = hits
                .iter()
                .map(|h| {
                    let n = h.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let d = h
                        .parent()
                        .and_then(|p| p.file_name())
                        .map(|d| d.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    SharedString::from(if d.is_empty() { n } else { format!("{n}  ·  {d}") })
                })
                .collect();
            ui.set_wb_search_results(ModelRc::new(VecModel::from(names)));
        }
        c.st.borrow_mut().wb.hits = hits;
    });
    on!(on_wb_pick, |c, i| {
        let p = c.st.borrow().wb.hits.get(i as usize).cloned();
        if let Some(p) = p {
            c.wb_show(p);
        }
    });
    on!(on_wb_stop, |c, i| {
        {
            let mut st = c.st.borrow_mut();
            let i = i as usize;
            st.wb.stop_at = if st.wb.stop_at == Some(i) { None } else { Some(i) };
            let n = st.recipe.steps.len();
            st.wb.clamp_stop(n);
        }
        c.changed(false);
        c.refresh_workbench();
        c.show_counts();
    });
    on!(on_wb_clear_stop, |c| {
        c.st.borrow_mut().wb.stop_at = None;
        c.changed(false);
        c.refresh_workbench();
        c.show_counts();
    });
    on!(on_wb_text_edited, |c, text| {
        c.st.borrow_mut().pending_text = Some(text.to_string());
        let c2 = c.clone();
        c.text_timer.start(TimerMode::SingleShot, Duration::from_millis(300), move || c2.apply_text());
    });
    on!(on_wb_next_problem, |c| {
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
