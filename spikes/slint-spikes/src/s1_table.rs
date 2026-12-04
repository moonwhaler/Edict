//! S1: can a ListView backed by a custom Rust model show 100k preview rows,
//! scroll smoothly and absorb a full refresh (fed from a worker thread)
//! without stutter?
//!
//! Pass: full refresh < 50 ms on the UI thread; smooth scrolling.
//! Run: cargo run --release --bin s1_table   (SPIKE_AUTO=1 runs 5 refreshes and exits)

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use slint::{Model, ModelNotify, ModelRc, ModelTracker, SharedString};

slint::slint! {
    #[edition = "1.19"]
    import { Button, ListView } from "std-widgets.slint";

    export struct Row { original: string, target: string, status: int }

    export component App inherits Window {
        title: "S1 – 100k preview rows";
        preferred-width: 1000px;
        preferred-height: 720px;
        in property <[Row]> rows;
        in property <string> stats;
        callback refresh();
        callback edit-one();
        VerticalLayout {
            padding: 8px;
            spacing: 8px;
            HorizontalLayout {
                spacing: 8px;
                Button { text: "Full refresh (worker thread)"; clicked => { root.refresh(); } }
                Button { text: "Update one row"; clicked => { root.edit-one(); } }
                Text { text: root.stats; vertical-alignment: center; }
            }
            ListView {
                for row[i] in root.rows: Rectangle {
                    height: 26px;
                    background: mod(i, 2) == 0 ? transparent : #8881;
                    HorizontalLayout {
                        padding-left: 8px;
                        spacing: 12px;
                        Text { text: row.original; width: 45%; overflow: elide; vertical-alignment: center; }
                        Text { text: "→"; vertical-alignment: center; }
                        Text {
                            text: row.target;
                            overflow: elide;
                            vertical-alignment: center;
                            color: row.status == 2 ? #d33 : row.status == 1 ? #2a7 : #888;
                        }
                    }
                }
            }
        }
    }
}

#[derive(Clone)]
struct Data {
    original: String,
    target: String,
    status: i32,
}

/// The model only converts the rows the ListView actually asks for.
struct PreviewModel {
    rows: RefCell<Arc<Vec<Data>>>,
    notify: ModelNotify,
}

impl PreviewModel {
    fn replace(&self, rows: Arc<Vec<Data>>) {
        *self.rows.borrow_mut() = rows;
        self.notify.reset();
    }

    fn set_one(&self, i: usize, d: Data) {
        let mut rows = self.rows.borrow_mut();
        Arc::make_mut(&mut rows)[i] = d;
        drop(rows);
        self.notify.row_changed(i);
    }
}

impl Model for PreviewModel {
    type Data = Row;

    fn row_count(&self) -> usize {
        self.rows.borrow().len()
    }

    fn row_data(&self, row: usize) -> Option<Row> {
        self.rows.borrow().get(row).map(|d| Row {
            original: SharedString::from(d.original.as_str()),
            target: SharedString::from(d.target.as_str()),
            status: d.status,
        })
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}

fn generate(n: usize, generation: u32) -> Vec<Data> {
    (0..n)
        .map(|i| Data {
            original: format!("{i:06}_some_track_name_{}.flac", i % 97),
            target: format!("{:06} - Some Track Name {} (v{generation}).flac", i, i % 97),
            status: if i % 1000 == 999 { 2 } else { 1 },
        })
        .collect()
}

const N: usize = 100_000;

type Pending = Option<(Instant, Duration, Duration)>;

thread_local! {
    // UI-thread state the worker's completion callback needs (Rc is not Send).
    static MODEL: RefCell<Option<Rc<PreviewModel>>> = const { RefCell::new(None) };
    static PENDING: RefCell<Pending> = const { RefCell::new(None) };
}

fn main() -> Result<(), slint::PlatformError> {
    if std::env::var_os("SLINT_BACKEND").is_none() {
        slint::BackendSelector::new().backend_name("winit".into()).select()?;
    }
    let app = App::new()?;
    let model = Rc::new(PreviewModel { rows: RefCell::new(Arc::new(generate(N, 0))), notify: ModelNotify::default() });
    app.set_rows(ModelRc::from(model.clone()));
    MODEL.with(|m| *m.borrow_mut() = Some(model.clone()));
    app.set_stats(format!("{N} rows").into());

    // Time from applying new data to the end of the next rendered frame.
    let log: Rc<RefCell<Vec<String>>> = Rc::default();
    {
        let log = log.clone();
        let weak = app.as_weak();
        app.window()
            .set_rendering_notifier(move |state, _| {
                if matches!(state, slint::RenderingState::AfterRendering)
                    && let Some((t0, gen_time, apply)) = PENDING.with(|p| p.borrow_mut().take())
                {
                    let line = format!(
                        "worker {:.1} ms · UI apply {:.2} ms · apply→frame {:.1} ms",
                        gen_time.as_secs_f64() * 1e3,
                        apply.as_secs_f64() * 1e3,
                        t0.elapsed().as_secs_f64() * 1e3
                    );
                    eprintln!("{line}");
                    log.borrow_mut().push(line.clone());
                    if let Some(app) = weak.upgrade() {
                        app.set_stats(line.into());
                    }
                }
            })
            .ok();
    }

    let generation = Rc::new(RefCell::new(0u32));
    let start_refresh = {
        let weak = app.as_weak();
        let generation = generation.clone();
        move || {
            *generation.borrow_mut() += 1;
            let g = *generation.borrow();
            let weak = weak.clone();
            // The worker builds the data; only the swap happens on the UI thread.
            let (tx, rx) = std::sync::mpsc::channel::<(Vec<Data>, Duration)>();
            std::thread::spawn(move || {
                let t = Instant::now();
                let rows = generate(N, g);
                let _ = tx.send((rows, t.elapsed()));
                let _ = slint::invoke_from_event_loop(move || {
                    let Ok((rows, gen_time)) = rx.recv() else { return };
                    let Some(app) = weak.upgrade() else { return };
                    let t0 = Instant::now();
                    MODEL.with(|m| {
                        if let Some(model) = m.borrow().as_ref() {
                            model.replace(Arc::new(rows));
                        }
                    });
                    let apply = t0.elapsed();
                    PENDING.with(|p| *p.borrow_mut() = Some((t0, gen_time, apply)));
                    app.window().request_redraw();
                });
            });
        }
    };
    app.on_refresh(start_refresh.clone());
    {
        let model = model.clone();
        app.on_edit_one(move || {
            let t = Instant::now();
            model.set_one(3, Data { original: "edited.flac".into(), target: "Edited.flac".into(), status: 1 });
            eprintln!("single row update {:.3} ms", t.elapsed().as_secs_f64() * 1e3);
        });
    }

    let _timer = slint::Timer::default();
    if std::env::var_os("SPIKE_AUTO").is_some() {
        let count = Rc::new(RefCell::new(0));
        let weak = app.as_weak();
        let log = log.clone();
        _timer.start(slint::TimerMode::Repeated, Duration::from_millis(700), move || {
            *count.borrow_mut() += 1;
            if *count.borrow() > 5 {
                eprintln!("--- S1 results ---\n{}", log.borrow().join("\n"));
                if let Some(app) = weak.upgrade() {
                    let _ = app.hide();
                }
                let _ = slint::quit_event_loop();
            } else {
                start_refresh();
            }
        });
    }
    app.run()
}
