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
    // Without a folder to save in, or on a drive without locks, this window
    // counts as the only one.
    let session_lock = dirs.as_ref().map_or(Err(std::io::ErrorKind::NotFound.into()), persist::lock_workspace);
    let second = matches!(session_lock, Ok(None));
    let loaded = dirs.as_ref().filter(|_| !second).map(persist::load_workspace).unwrap_or_default();
    let damaged: Vec<PathBuf> = loaded.damaged.into_iter().chain(bad_settings).collect();
    let mut session = Session::restore(loaded.value, checks);
    let mut before = None;
    if !args.is_empty() {
        // "Open with": these files instead of the last session's.
        before = Some(session.clone()).filter(|s| !s.inputs().paths.is_empty());
        session.replace_paths(&resolve_inputs(&args));
    }
    let mode = settings.layout.mode;
    let st = Rc::new(RefCell::new(State {
        session,
        dirs,
        settings,
        goals_dismissed: false,
        hints_dismissed: false,
        typed_format: None,
        library: Vec::new(),
        presets: Vec::new(),
        anchor: None,
        cursor: None,
        likes: Vec::new(),
        prompt: None,
        pending: None,
        dialog_open: false,
        dropped: Vec::new(),
        options_open: false,
        run: None,
        recovery: false,
        last_run: None,
        undoing: None,
        finished: false,
        restored: args.is_empty(),
        session_lock,
        save_failure_shown: false,
        close_after_run: false,
        trace: None,
        mode,
        wb: crate::workbench::Workbench::new(),
        pending_text: None,
        from_text: false,
        refused: refused::Refused::default(),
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
        saver: Rc::new(Saver::spawn(|e| on_ui(move |c| c.save_failed(e)))),
        #[cfg(test)]
        caches,
        debounce: Rc::new(Timer::default()),
        save_timer: Rc::new(Timer::default()),
        toast_timer: Rc::new(Timer::default()),
        rename_timer: Rc::new(Timer::default()),
        text_timer: Rc::new(Timer::default()),
        drop_timer: Rc::new(Timer::default()),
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
        // An empty window starts with what goes in it, not with the panel over it.
        let empty = s.inputs().paths.is_empty() && s.recipe.steps.is_empty();
        ui.set_recipe_open(l.recipe_open_narrow && !empty);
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
    let strings = ui.global::<Strings>();
    if !damaged.is_empty() {
        let files: Vec<String> = damaged.iter().map(|f| f.display().to_string()).collect();
        ctx.toast(strings.invoke_damaged_files(files.len() as i32, files.join(", ").into()));
    } else if second {
        ctx.toast(strings.invoke_second_window());
    } else if before.is_some() {
        ctx.toast_with(strings.invoke_list_replaced(), ToastAction::UndoEdit);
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
    if let Some(before) = before {
        ctx.add_step(before);
    }
    Ok(App {
        #[cfg(test)]
        ctx,
    })
}
