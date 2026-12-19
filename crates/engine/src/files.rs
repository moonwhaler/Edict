//! Opening regular files only, and reading and writing the app's own small
//! text files: recipes, lookup tables and settings.

use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

use crate::fs::{Fs, RealFs};
use crate::scan::canonicalize;

/// Opens a regular file (or a link to one). `None` for anything else: opening
/// a pipe or a device can wait forever.
pub fn open_regular(path: &Path) -> io::Result<Option<File>> {
    if !std::fs::metadata(path)?.is_file() {
        return Ok(None);
    }
    File::open(path).map(Some)
}

/// Reads a text file. Anything but a regular file is an error.
pub fn read_text(path: &Path) -> io::Result<String> {
    let file = open_regular(path)?.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a regular file"))?;
    io::read_to_string(file)
}

/// Writes `text` to `path`, creating its folder when needed. The text goes to
/// a temporary file next to it, is synced to disk and then takes the place of
/// `path`, so the file holds either the old or the new text. A file that
/// exists keeps its permissions.
pub fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    // A link stays a link: the file it leads to gets the text.
    let target = canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let (Some(dir), Some(name)) = (target.parent(), target.file_name()) else {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    };
    std::fs::create_dir_all(dir)?;
    let mut temp_name = name.to_owned();
    temp_name.push(format!(".{}.tmp", std::process::id()));
    let temp = dir.join(temp_name);
    let written =
        write_synced(&temp, text, std::fs::metadata(&target).ok()).and_then(|()| std::fs::rename(&temp, &target));
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
        return written;
    }
    // The file is complete even when its folder can't be synced.
    let _ = RealFs.sync_dir(dir);
    Ok(())
}

fn write_synced(path: &Path, text: &str, replaces: Option<Metadata>) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create(true).truncate(true).open(path)?;
    if let Some(old) = replaces {
        // Some drives (FAT) have no permissions to set.
        let _ = file.set_permissions(old.permissions());
    }
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writing_replaces_the_file_and_leaves_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new/recipe.toml");
        write_atomic(&path, "one").unwrap();
        write_atomic(&path, "two").unwrap();
        assert_eq!(read_text(&path).unwrap(), "two");
        assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn writing_through_a_link_changes_the_file_it_leads_to() {
        let dir = tempfile::tempdir().unwrap();
        let (real, link) = (dir.path().join("real.toml"), dir.path().join("link.toml"));
        std::fs::write(&real, "one").unwrap();
        std::os::unix::fs::symlink("real.toml", &link).unwrap();
        write_atomic(&link, "two").unwrap();
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "two");
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
    }

    #[cfg(unix)]
    #[test]
    fn writing_keeps_the_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("recipe.toml");
        std::fs::write(&path, "one").unwrap();
        std::fs::set_permissions(&path, PermissionsExt::from_mode(0o600)).unwrap();
        write_atomic(&path, "two").unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn a_failed_write_keeps_the_target_and_removes_the_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        // A folder in the way: the last rename fails.
        let path = dir.path().join("recipe.toml");
        std::fs::create_dir(&path).unwrap();
        assert!(write_atomic(&path, "text").is_err());
        assert!(path.is_dir());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
