//! Starts the app in a window: restores the session and connects everything.

use super::*;

fn drop_supported() -> bool {
    if cfg!(any(windows, target_os = "macos")) {
        return true;
    }
    // winit 0.30's Wayland backend emits no drop events; X11 does.
    let backend = std::env::var("SLINT_BACKEND").unwrap_or_default();
    std::env::var_os("WAYLAND_DISPLAY").is_none() || backend.contains("x11")
}

pub fn install(ui: &AppWindow, args: Vec<PathBuf>, dirs: Option<Dirs>) -> Result<App, Box<dyn std::error::Error>> {
    let loaded = dirs.as_ref().map(persist::load_settings).unwrap_or_default();
    let ((mut settings, checks), bad_settings) = (loaded.value, loaded.damaged);
    settings.layout = settings.layout.clone().sanitized();
    // Before any text is read. Tests look texts up in English, whatever
    // language the machine they run on speaks.
    let language = if cfg!(test) { "en" } else { settings.language.as_str() };
    if !language.is_empty() {
        let _ = slint::select_bundled_translation(language);
    }
    let loaded = dirs.as_ref().map(persist::load_workspace).unwrap_or_default();
    let damaged = loaded.damaged.or(bad_settings);
    let untitled = ui.global::<Strings>().invoke_untitled();
    let mut session = Session::restore(loaded.value, checks, &untitled);
    if !args.is_empty() {
        // "Open with": these files instead of the last session's.
        session.replace_paths(&resolve_inputs(&args));
    }
    let mode = settings.layout.mode;
    let st = Rc::new(RefCell::new(State {
        session,
        dirs,
        settings,
        goals_dismissed: false,
        typed_format: None,
        library: Vec::new(),
        presets: Vec::new(),
        anchor: None,
        cursor: None,
        likes: Vec::new(),
        prompt: None,
        pending: None,
        options_open: false,
        run: None,
        recovery: false,
        last_run: None,
        restored: args.is_empty(),
        save_failure_shown: false,
        close_after_run: false,
        trace: None,
        mode,
        wb: crate::workbench::Workbench::new(),
        pending_text: None,
        from_text: false,
        history: undo::History::default(),
        problem_groups: Vec::new(),
        example: by_example::Panel::default(),
        collapsed: HashSet::new(),
        trials: trials::Trials::default(),
        count_request: Latest::default(),
        history_request: Latest::default(),
        likes_request: Latest::default(),
        tokens_request: Latest::default(),
        counts: None,
        library_request: Latest::default(),
        apart_request: Latest::default(),
        apart: None,
    }));

    let model = Rc::new(PreviewModel::default());
    ui.global::<Files>().set_rows(ModelRc::from(model.clone()));
    let caches = Caches::new();
    let ctx = Ctx {
        ui: ui.as_weak(),
        st: st.clone(),
        model,
        worker: Rc::new(Worker::spawn_with_progress(
            caches.clone(),
            |p| on_ui(move |c| c.on_preview(p)),
            |p| on_ui(move |c| c.on_progress(p)),
            |t| on_ui(move |c| c.on_trace(t)),
        )),
        trials: Rc::new(Worker::spawn_with_progress(caches.clone(), |p| on_ui(move |c| c.on_trial(p)), |_| {}, |_| {})),
        saver: Rc::new(Saver::spawn(|e| on_ui(move |c| c.save_failed(&e.to_string())))),
        #[cfg(test)]
        caches,
        debounce: Rc::new(Timer::default()),
        save_timer: Rc::new(Timer::default()),
        toast_timer: Rc::new(Timer::default()),
        text_timer: Rc::new(Timer::default()),
    };
    background::APP.with(|app| *app.borrow_mut() = Some(ctx.clone()));

    // Initial UI state.
    {
        let s = st.borrow();
        ui.global::<Theme>().set_mode(s.settings.theme);
        ui.global::<Theme>().set_density(s.settings.density.clamp(0, 2));
        ui.set_theme_mode(s.settings.theme);
        language::show(ui, &s.settings.language);
        ui.set_keep_runs(i32::try_from(s.settings.keep_runs).unwrap_or(i32::MAX));
        ui.global::<Files>().set_recursive(s.inputs().recursive);
        ui.global::<Files>().set_drop_supported(drop_supported());
        let l = &s.settings.layout;
        ui.set_recipe_ratio(l.recipe_ratio);
        ui.set_recipe_open(l.recipe_open_narrow);
        ui.global::<Inspect>().set_ratio(l.workbench_ratio);
        ui.set_mode(l.mode);
        if let Some((w, h)) = l.window {
            ui.window().set_size(slint::LogicalSize::new(w as f32, h as f32));
        }
        if l.maximized {
            ui.window().set_maximized(true);
        }
    }
    ui.global::<Library>().set_items(list(
        recipe_edit::LIBRARY.iter().map(|(group, kind)| LibraryItem { group: (*group).into(), kind: (*kind).into() }),
    ));
    ctx.reload_library();
    ctx.refresh_recipe();
    ctx.show_recent();
    ctx.show_counts();
    if let Some(file) = damaged {
        ctx.toast(ui.global::<Strings>().invoke_damaged_file(file.display().to_string().into()), false);
    } else if !st.borrow().settings.layout.workbench_hint_seen && st.borrow().dirs.is_some() {
        st.borrow_mut().settings.layout.workbench_hint_seen = true;
        ctx.save_settings();
        ctx.toast(ui.global::<Strings>().invoke_workbench_hint(), false);
    }
    ctx.changed(true);
    ctx.check_store(None);

    globals::wire_helpers(ui);
    globals::wire_globals(ui, &ctx);
    wire_files::wire_files(ui, &ctx);
    wire_recipe::wire_recipe(ui, &ctx);
    wire_inspect::wire_inspect(ui, &ctx);
    wire_problems::wire_problems(ui, &ctx);
    wire_run::wire_run(ui, &ctx);
    ctx.reset_history();
    Ok(App {
        #[cfg(test)]
        ctx,
    })
}
