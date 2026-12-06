//! The Linux desktop entry. A Wayland compositor doesn't take a window's
//! icon from the window: it looks for a desktop entry named like the
//! window's application id and shows that entry's icon. Packages install
//! one; for a plain binary, `edict-app --install-desktop` does.

use std::io;
use std::path::{Path, PathBuf};

/// The application id of the window, and so the name of the desktop entry.
pub const APP_ID: &str = "edict";

const ICON_SVG: &str = include_str!("../assets/logo.svg");
const ICON_PNG: &[u8] = include_bytes!("../assets/icons/edict-256.png");

/// A path as the `Exec` line wants it: quoted, with what the quotes don't
/// protect escaped, and `%` doubled.
fn exec_path(exe: &Path) -> String {
    let mut out = String::from("\"");
    for c in exe.to_string_lossy().chars() {
        match c {
            '"' | '`' | '$' | '\\' => out.extend(['\\', c]),
            '%' => out.push_str("%%"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The desktop entry for the program at `exe`.
pub fn entry(exe: &Path) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Edict\n\
         GenericName=Batch Rename\n\
         GenericName[de]=Dateien umbenennen\n\
         Comment=Rename many files at once, with a preview and undo\n\
         Comment[de]=Viele Dateien auf einmal umbenennen, mit Vorschau und Rückgängig\n\
         Exec={} %F\n\
         Icon={APP_ID}\n\
         Terminal=false\n\
         Categories=Utility;FileTools;\n\
         Keywords=rename;files;batch;umbenennen;\n\
         StartupWMClass={APP_ID}\n",
        exec_path(exe)
    )
}

/// Where the user's own desktop entries and icons live.
pub fn data_home() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
}

fn files(data: &Path) -> [PathBuf; 3] {
    [
        data.join("applications").join(format!("{APP_ID}.desktop")),
        data.join("icons/hicolor/scalable/apps").join(format!("{APP_ID}.svg")),
        data.join("icons/hicolor/256x256/apps").join(format!("{APP_ID}.png")),
    ]
}

/// Writes the entry and the icon below `data`; returns what was written.
pub fn install(data: &Path, exe: &Path) -> io::Result<Vec<PathBuf>> {
    let [desktop, svg, png] = files(data);
    let entry = entry(exe);
    let contents: [(&PathBuf, &[u8]); 3] =
        [(&desktop, entry.as_bytes()), (&svg, ICON_SVG.as_bytes()), (&png, ICON_PNG)];
    for (path, bytes) in contents {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, bytes)?;
    }
    Ok(vec![desktop, svg, png])
}

/// Removes what `install` wrote; returns what was there.
pub fn uninstall(data: &Path) -> io::Result<Vec<PathBuf>> {
    let mut gone = Vec::new();
    for path in files(data) {
        match std::fs::remove_file(&path) {
            Ok(()) => gone.push(path),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(gone)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_entry_names_the_program_and_the_icon_and_can_be_removed() {
        let dir = tempfile::tempdir().unwrap();
        let exe = Path::new("/opt/my apps/50% \"off\"/edict-app");
        let written = install(dir.path(), exe).unwrap();
        assert_eq!(written.len(), 3);
        let text = std::fs::read_to_string(dir.path().join("applications/edict.desktop")).unwrap();
        assert!(text.starts_with("[Desktop Entry]\nType=Application\nName=Edict\n"), "{text}");
        assert!(text.contains("\nExec=\"/opt/my apps/50%% \\\"off\\\"/edict-app\" %F\n"), "{text}");
        assert!(text.contains("\nIcon=edict\n") && text.contains("\nStartupWMClass=edict\n"));
        assert!(dir.path().join("icons/hicolor/scalable/apps/edict.svg").exists());
        assert_eq!(uninstall(dir.path()).unwrap(), written);
        assert!(uninstall(dir.path()).unwrap().is_empty());
    }
}
