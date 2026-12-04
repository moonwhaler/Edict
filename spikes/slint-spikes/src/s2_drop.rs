//! S2: can files dropped from the OS file manager be received through
//! Slint's winit window-event hook?
//!
//! Findings from winit 0.30.13's source: DroppedFile is emitted on X11,
//! Windows and macOS, not on Wayland. Check on Wayland whether forcing
//! XWayland works:  SLINT_BACKEND=winit-x11 cargo run --release --bin s2_drop
//! Run: cargo run --release --bin s2_drop

use std::rc::Rc;

use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
use slint::{Model, ModelRc, SharedString, VecModel};

slint::slint! {
    #[edition = "1.19"]
    import { ListView } from "std-widgets.slint";

    export component App inherits Window {
        title: "S2 – drop files here";
        preferred-width: 720px;
        preferred-height: 480px;
        in property <bool> hovering;
        in property <string> platform;
        in property <[string]> dropped;
        VerticalLayout {
            padding: 12px;
            spacing: 8px;
            Text { text: root.platform; color: #888; }
            Rectangle {
                height: 140px;
                border-radius: 12px;
                border-width: 2px;
                border-color: root.hovering ? #3b82f6 : #8886;
                background: root.hovering ? #3b82f622 : transparent;
                Text {
                    text: root.hovering ? "Release to add" : "Drag files or folders from the file manager onto this window";
                    horizontal-alignment: center;
                    vertical-alignment: center;
                }
            }
            Text { text: root.dropped.length + " path(s) received:"; }
            ListView {
                for p in root.dropped: Text { text: p; height: 22px; overflow: elide; }
            }
        }
    }
}

fn main() -> Result<(), slint::PlatformError> {
    if std::env::var_os("SLINT_BACKEND").is_none() {
        slint::BackendSelector::new().backend_name("winit".into()).select()?;
    }
    let app = App::new()?;
    let session = std::env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "?".into());
    let backend = std::env::var("SLINT_BACKEND").unwrap_or_else(|_| "winit (auto)".into());
    app.set_platform(format!("OS: {} · session: {session} · backend: {backend}", std::env::consts::OS).into());

    let dropped = Rc::new(VecModel::<SharedString>::default());
    app.set_dropped(ModelRc::from(dropped.clone()));
    let weak = app.as_weak();
    app.window().on_winit_window_event(move |_, event| {
        let Some(app) = weak.upgrade() else { return EventResult::Propagate };
        match event {
            winit::event::WindowEvent::HoveredFile(_) => app.set_hovering(true),
            winit::event::WindowEvent::HoveredFileCancelled => app.set_hovering(false),
            winit::event::WindowEvent::DroppedFile(path) => {
                app.set_hovering(false);
                eprintln!("dropped: {}", path.display());
                dropped.push(path.display().to_string().into());
                let _ = dropped.row_count();
            }
            _ => return EventResult::Propagate,
        }
        EventResult::PreventDefault
    });
    app.run()
}
