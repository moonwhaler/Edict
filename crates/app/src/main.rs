//! Desktop app. The UI is Slint (ui/), the logic is the engine; this crate
//! only wires them together.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod cond_edit;
mod dates;
mod desktop;
mod example;
mod fixes;
mod goals;
mod likes;
mod messages;
mod opener;
mod persist;
mod preview;
mod recipe_edit;
mod runner;
mod session;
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
    // The desktop entry, for a binary no package installed (see desktop.rs).
    let flag = std::env::args().nth(1).unwrap_or_default();
    if matches!(flag.as_str(), "--install-desktop" | "--uninstall-desktop") {
        let data = desktop::data_home().ok_or("no home folder to install into")?;
        let done = if flag == "--install-desktop" {
            desktop::install(&data, &desktop::program()?)?
        } else {
            desktop::uninstall(&data)?
        };
        for path in done {
            println!("{}", path.display());
        }
        return Ok(());
    }
    // Pin the winit backend: drop events come through its window hook.
    if std::env::var_os("SLINT_BACKEND").is_none() {
        slint::BackendSelector::new().backend_name("winit".into()).select()?;
    }
    // Wayland finds the window's icon through this id and the desktop entry.
    slint::set_xdg_app_id(desktop::APP_ID)?;
    // Paths given on the command line ("Open with") replace the restored ones.
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).filter(|p| p.exists()).collect();
    let ui = AppWindow::new()?;
    ui.set_version(env!("CARGO_PKG_VERSION").into());
    let _app = app::install(&ui, args, persist::Dirs::locate())?;
    ui.run()?;
    Ok(())
}
