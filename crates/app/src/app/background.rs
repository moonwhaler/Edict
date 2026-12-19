//! Work off the UI thread, and its way back.

use super::*;

thread_local! {
    /// The app of this (UI) thread. Its state never leaves the thread; other
    /// threads send it functions to call.
    pub(super) static APP: RefCell<Option<Ctx>> = const { RefCell::new(None) };
}

/// Calls `f` on the UI thread.
pub(super) fn on_ui(f: impl FnOnce(&Ctx) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(c) = APP.with(|app| app.borrow().clone()) {
            f(&c);
        }
    });
}

/// The newest request of its kind. Asking again calls the one before off.
#[derive(Default)]
pub(super) struct Latest(Arc<AtomicBool>);

impl Latest {
    /// The flag that says a request is called off.
    pub(super) fn ask(&mut self) -> Arc<AtomicBool> {
        self.0.store(true, Ordering::Relaxed);
        self.0 = Arc::default();
        self.0.clone()
    }
}

impl Ctx {
    /// Runs `work` on a thread of its own and hands the result to `done`.
    /// Tests have no event loop: there it runs at once.
    pub(super) fn background<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
        done: impl FnOnce(&Ctx, T) + Send + 'static,
    ) {
        if cfg!(test) {
            done(self, work());
            return;
        }
        std::thread::spawn(move || {
            let result = work();
            on_ui(move |c| done(c, result));
        });
    }

    /// The same for a request only the newest answer of matters.
    pub(super) fn latest<T: Send + 'static>(
        &self,
        called_off: Arc<AtomicBool>,
        work: impl FnOnce(&AtomicBool) -> T + Send + 'static,
        done: impl FnOnce(&Ctx, T) + Send + 'static,
    ) {
        let flag = called_off.clone();
        self.background(
            move || work(&flag),
            move |c, result| {
                if !called_off.load(Ordering::Relaxed) {
                    done(c, result);
                }
            },
        );
    }
}
