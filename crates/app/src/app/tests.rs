//! What the UI tests share, and the speed baseline.

use slint::Model;

use super::*;
use crate::{Field, StepForm};

pub(super) fn setup() -> (tempfile::TempDir, AppWindow, App) {
    i_slint_backend_testing::init_no_event_loop();
    let dir = tempfile::tempdir().unwrap();
    let dirs = Dirs { config: dir.path().join("config"), data: dir.path().join("data") };
    let ui = AppWindow::new().unwrap();
    let app = install(&ui, Vec::new(), Some(dirs)).unwrap();
    (dir, ui, app)
}

/// The fields the step editor shows.
pub(super) fn fields(ui: &AppWindow) -> Vec<Field> {
    let form = ui.global::<StepForm>();
    let sentence = form.get_sentence().iter().filter(|p| p.is_field).map(|p| p.field).collect::<Vec<_>>();
    sentence.into_iter().chain(form.get_blocks().iter()).chain(form.get_more().iter()).collect()
}

/// How many fields the selected step has for its current settings.
pub(super) fn visible_fields(app: &App) -> usize {
    let st = app.ctx.st.borrow();
    recipe_edit::fields(&st.recipe, st.selected_step as usize).iter().filter(|f| !f.hidden).count()
}

pub(super) fn element(ui: &AppWindow, type_name: &str) -> i_slint_backend_testing::ElementHandle {
    i_slint_backend_testing::ElementHandle::find_by_element_type_name(ui, type_name)
        .next()
        .unwrap_or_else(|| panic!("no {type_name}"))
}

pub(super) fn press_release(ui: &AppWindow, position: slint::LogicalPosition) {
    use slint::platform::{PointerEventButton, WindowEvent};
    ui.window().dispatch_event(WindowEvent::PointerMoved { position });
    ui.window().dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
    ui.window().dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
}

pub(super) fn center(e: &i_slint_backend_testing::ElementHandle) -> slint::LogicalPosition {
    let (p, s) = (e.absolute_position(), e.size());
    slint::LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0)
}

/// Runs the preview the app would request and delivers it like the
/// event loop would (headless tests have none).
pub(super) fn preview_now(app: &App) {
    let job = app.ctx.job();
    let (tx, rx) = std::sync::mpsc::channel();
    let w = Worker::spawn(app.ctx.caches.clone(), move |p| {
        let _ = tx.send(p);
    });
    w.submit(job);
    let p = rx.recv_timeout(Duration::from_secs(10)).expect("preview");
    app.ctx.on_preview(p);
}

pub(super) fn key(ui: &AppWindow, text: &str) {
    use slint::platform::WindowEvent;
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: text.into() });
    ui.window().dispatch_event(WindowEvent::KeyReleased { text: text.into() });
}

/// Speed baseline for a large batch. Run in release mode:
/// `cargo test --release -p edict-app speed_baseline -- --ignored --nocapture`
#[test]
#[ignore = "speed baseline; run by hand in release mode"]
fn speed_baseline() {
    use std::time::Instant;
    let n: usize = std::env::var("SPEED_FILES").ok().and_then(|v| v.parse().ok()).unwrap_or(100_000);
    let (dir, ui, app) = setup();
    let root = dir.path().join("in");
    for d in 0..100 {
        let sub = root.join(format!("folder {d:03}"));
        std::fs::create_dir_all(&sub).unwrap();
        for f in 0..n / 100 {
            std::fs::write(sub.join(format!("IMG_{f:05} some_name.JPG")), b"").unwrap();
        }
    }
    {
        let mut st = app.ctx.st.borrow_mut();
        st.replace_paths(std::slice::from_ref(&root));
        st.set_recursive(true);
        st.recipe = recipe::parse(
            "schema = 1\nname = \"t\"\n[[step]]\ntype = \"case\"\nmode = \"title\"\n[[step]]\ntype = \"number\"\n",
        )
        .unwrap()
        .recipe;
        st.touch(true);
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let w = Worker::spawn(Caches::new(), move |p| {
        let _ = tx.send(p);
    });
    let round = |label: &str| {
        let t = Instant::now();
        let job = app.ctx.job();
        let t_job = t.elapsed();
        let t = Instant::now();
        w.submit(job);
        let p = rx.recv_timeout(Duration::from_secs(120)).expect("preview");
        let t_worker = t.elapsed();
        let t = Instant::now();
        app.ctx.on_preview(p);
        let t_ui = t.elapsed();
        eprintln!("{label}: job {t_job:?}, worker {t_worker:?}, UI thread {t_ui:?}");
    };
    // Resident memory in MB (Linux only; 0 elsewhere).
    let rss = || {
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|s| {
                s.lines()
                    .find(|l| l.starts_with("VmRSS:"))
                    .and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok())
            })
            .map_or(0, |kb| kb / 1024)
    };
    let before = rss();
    round("cold (scan)");
    eprintln!("memory: {before} MB before, {} MB with {n} files loaded", rss());
    round("warm, Rename mode");
    for typed in ["a", "ab", "abc"] {
        let last = "[[step]]\ntype = \"insert\"\nposition = \"end\"\ntext = ";
        let text = format!(
            "schema = 1\nname = \"t\"\n[[step]]\ntype = \"case\"\nmode = \"title\"\n[[step]]\ntype = \"number\"\n{last}{typed:?}\n"
        );
        let mut st = app.ctx.st.borrow_mut();
        st.recipe = recipe::parse(&text).unwrap().recipe;
        st.touch(false);
        drop(st);
        round("new name for every file");
    }
    eprintln!("memory: {} MB", rss());
    let t = Instant::now();
    ui.global::<Files>().invoke_filter_changed(1);
    eprintln!("filter change: {:?}", t.elapsed());
    let t = Instant::now();
    app.ctx.set_mode(1);
    eprintln!("switch to Inspect: {:?}", t.elapsed());
    round("warm, Inspect mode");
    let t = Instant::now();
    app.ctx.refresh_recipe();
    eprintln!("refresh_recipe: {:?}", t.elapsed());
    eprintln!("rows: {}", ui.global::<Files>().get_rows().row_count());
}

/// A folder with files, listed and previewed.
pub(super) fn listed(dir: &Path, app: &App, names: &[&str]) -> PathBuf {
    let files = dir.join("files");
    std::fs::create_dir_all(&files).unwrap();
    for n in names {
        std::fs::write(files.join(n), "x").unwrap();
    }
    app.ctx.add_paths(vec![files.clone()]);
    preview_now(app);
    files
}
