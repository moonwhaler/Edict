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
mod marks;
mod messages;
mod opener;
mod pasted;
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

const HELP: &str = "\
Rename many files at once, with a preview and undo.

Usage: edict-app [FILE OR FOLDER]...

  --install-desktop    Add Edict to the menu of your Linux desktop
  --uninstall-desktop  Remove it from the menu
  -h, --help           Show this help
  -V, --version        Show the version

To rename from the command line, use `edict`.";

/// What the flags print that do their work without a window; `None` for
/// everything else.
fn answer(flag: &str) -> Result<Option<String>, Box<dyn std::error::Error>> {
    let data = || desktop::data_home().ok_or("no home folder to install into");
    // The desktop entry, for a binary no package installed (see desktop.rs).
    let paths = match flag {
        "-h" | "--help" => return Ok(Some(HELP.to_owned())),
        "-V" | "--version" => return Ok(Some(format!("edict-app {}", env!("CARGO_PKG_VERSION")))),
        "--install-desktop" => desktop::install(&data()?, &desktop::program()?)?,
        "--uninstall-desktop" => desktop::uninstall(&data()?)?,
        _ => return Ok(None),
    };
    Ok(Some(paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n")))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if let Some(text) = answer(&std::env::args().nth(1).unwrap_or_default())? {
        println!("{text}");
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

#[cfg(test)]
mod tests {
    use super::answer;

    #[test]
    fn help_and_version_are_answered_without_a_window() {
        for flag in ["-h", "--help"] {
            assert!(answer(flag).unwrap().unwrap().contains("Usage: edict-app"), "{flag}");
        }
        assert_eq!(answer("--version").unwrap().unwrap(), format!("edict-app {}", env!("CARGO_PKG_VERSION")));
        assert!(answer("photo.jpg").unwrap().is_none());
        assert!(answer("").unwrap().is_none());
    }
}
