//! Opening a file in the application the system links to its type, and
//! showing it in the file manager. Done with what each system ships, so no
//! further dependency: `xdg-open`, `open`, `explorer`.

use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, Stdio};

/// Explorer reads its command line itself: quotes belong around the path
/// alone, not around the whole argument, and a comma outside them ends the
/// path. So the argument is passed on as written here.
fn explorer(option: &str, path: &Path) -> Command {
    let mut argument = OsString::from(option);
    argument.push("\"");
    argument.push(path);
    argument.push("\"");
    let mut c = Command::new("explorer");
    #[cfg(windows)]
    std::os::windows::process::CommandExt::raw_arg(&mut c, argument);
    #[cfg(not(windows))]
    c.arg(argument);
    c
}

/// The command that opens `path` with its application.
fn open_command(path: &Path) -> Command {
    if cfg!(target_os = "windows") {
        return explorer("", path);
    }
    let mut c = Command::new(if cfg!(target_os = "macos") { "open" } else { "xdg-open" });
    c.arg(path);
    c
}

/// `path` as a `file://` address (every byte outside the plain ones escaped).
fn file_uri(path: &Path) -> String {
    let mut out = String::from("file://");
    for &b in path.as_os_str().as_encoded_bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The commands that show `path` in the file manager, best first: the
/// later ones are tried when one before fails.
fn reveal_commands(path: &Path) -> Vec<Command> {
    let folder = path.parent().unwrap_or(path);
    if cfg!(target_os = "windows") {
        vec![explorer("/select,", path)]
    } else if cfg!(target_os = "macos") {
        let mut c = Command::new("open");
        c.arg("-R").arg(path);
        vec![c]
    } else {
        // File managers that can select the file answer this call; the
        // others just get the folder opened.
        let mut select = Command::new("dbus-send");
        select.args([
            "--session",
            "--print-reply",
            "--dest=org.freedesktop.FileManager1",
            "/org/freedesktop/FileManager1",
            "org.freedesktop.FileManager1.ShowItems",
        ]);
        select.arg(format!("array:string:{}", file_uri(path))).arg("string:");
        vec![select, open_command(folder)]
    }
}

/// Runs the commands in order until one starts and (where its end can be
/// waited for) succeeds. Explorer's exit code says nothing, so starting it
/// counts.
fn run(mut commands: Vec<Command>) -> bool {
    let last = commands.len().saturating_sub(1);
    for (i, c) in commands.iter_mut().enumerate() {
        c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        let Ok(mut child) = c.spawn() else { continue };
        if i == last {
            // Waited for off the UI thread, so the child doesn't linger.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            return true;
        }
        if child.wait().is_ok_and(|s| s.success()) {
            return true;
        }
    }
    false
}

#[cfg(test)]
thread_local! {
    /// What tests asked to open: (path, shown in its folder).
    pub static OPENED: std::cell::RefCell<Vec<(std::path::PathBuf, bool)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Opens `path` (or shows it in its folder); false when that failed or
/// the file is gone. Tests only note the request.
pub fn launch(path: &Path, reveal: bool) -> bool {
    if !path.exists() {
        return false;
    }
    #[cfg(test)]
    {
        OPENED.with(|o| o.borrow_mut().push((path.to_path_buf(), reveal)));
        true
    }
    #[cfg(not(test))]
    {
        run(if reveal { reveal_commands(path) } else { vec![open_command(path)] })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_name_the_file_and_addresses_are_escaped() {
        let path = Path::new("/tmp/my photos/a#1 ä.jpg");
        if !cfg!(target_os = "windows") {
            let open = open_command(path);
            assert_eq!(open.get_args().collect::<Vec<_>>(), [path.as_os_str()]);
        }
        assert_eq!(file_uri(path), "file:///tmp/my%20photos/a%231%20%C3%A4.jpg");
        let reveal = reveal_commands(path);
        assert!(!reveal.is_empty());
        if cfg!(target_os = "linux") {
            let last: Vec<_> = reveal[1].get_args().collect();
            assert_eq!(last, [Path::new("/tmp/my photos").as_os_str()], "falls back to opening the folder");
        }
        // Never used in tests, but must keep compiling.
        let _ = run as fn(Vec<Command>) -> bool;
        assert!(!launch(Path::new("/nowhere/at/all.txt"), false));
    }

    #[test]
    fn explorer_gets_the_quotes_around_the_path_only() {
        let argument = |option| {
            let command = explorer(option, Path::new(r"C:\my photos\a, b.jpg"));
            command.get_args().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>()
        };
        assert_eq!(argument("/select,"), [r#"/select,"C:\my photos\a, b.jpg""#]);
        assert_eq!(argument(""), [r#""C:\my photos\a, b.jpg""#]);
    }
}
