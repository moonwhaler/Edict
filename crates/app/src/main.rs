//! Desktop app. The UI is Slint (ui/), the logic is the engine; this crate
//! only wires them together.

mod app;
mod cond_edit;
mod fixes;
mod goals;
mod persist;
mod preview;
mod recipe_edit;
mod runner;
mod workbench;
mod worker;

use std::path::PathBuf;

// Generated code: the workspace's stricter lints do not apply.
#[allow(unused_qualifications, clippy::all, clippy::unwrap_used, clippy::todo, clippy::dbg_macro)]
mod ui {
    slint::include_modules!();
}
pub use ui::*;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Pin the winit backend (S2: drop events come through its window hook).
    if std::env::var_os("SLINT_BACKEND").is_none() {
        slint::BackendSelector::new().backend_name("winit".into()).select()?;
    }
    // Paths given on the command line ("Open with") replace the restored ones.
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).filter(|p| p.exists()).collect();
    let ui = AppWindow::new()?;
    let _app = app::install(&ui, args, persist::Dirs::locate())?;
    ui.run()?;
    Ok(())
}
