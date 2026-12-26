use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::UNIX_EPOCH;

use super::{FileId, Fs, Identity};
use crate::fault::Refusal;
use crate::model::ItemKind;

/// The real filesystem.
#[derive(Debug, Default, Clone, Copy)]
pub struct RealFs;

fn mtime_ns(meta: &std::fs::Metadata) -> Option<i64> {
    let t = meta.modified().ok()?;
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_nanos()).ok(),
        Err(e) => i64::try_from(e.duration().as_nanos()).ok().map(|n| -n),
    }
}

fn kind_of(meta: &std::fs::Metadata) -> ItemKind {
    if meta.file_type().is_dir() { ItemKind::Dir } else { ItemKind::File }
}

#[cfg(unix)]
fn file_id(_path: &Path, meta: &std::fs::Metadata) -> Option<FileId> {
    use std::os::unix::fs::MetadataExt;
    Some(FileId { dev: meta.dev(), ino: meta.ino() })
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn file_id(path: &Path, _meta: &std::fs::Metadata) -> Option<FileId> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        GetFileInformationByHandle,
    };
    let file = std::fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(7) // read | write | delete
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    // SAFETY: zeroed is a valid bit pattern for this plain C struct; the handle
    // stays open for the duration of the call because `file` is alive.
    unsafe {
        let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
        if GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) == 0 {
            return None;
        }
        Some(FileId {
            dev: u64::from(info.dwVolumeSerialNumber),
            ino: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        })
    }
}

impl Fs for RealFs {
    fn stat(&self, path: &Path) -> io::Result<Identity> {
        let meta = std::fs::symlink_metadata(path)?;
        Ok(Identity { id: file_id(path, &meta), kind: kind_of(&meta), len: meta.len(), mtime_ns: mtime_ns(&meta) })
    }

    fn read_dir(&self, path: &Path) -> io::Result<Vec<OsString>> {
        std::fs::read_dir(path)?.map(|e| e.map(|e| e.file_name())).collect()
    }

    fn rename_noreplace(&self, from: &Path, to: &Path) -> io::Result<()> {
        rename_noreplace(from, to)
    }

    fn create_dir(&self, path: &Path) -> io::Result<()> {
        std::fs::create_dir(path)
    }

    fn remove_dir(&self, path: &Path) -> io::Result<()> {
        std::fs::remove_dir(path)
    }

    fn copy_file(&self, from: &Path, to: &Path, cancel: &AtomicBool) -> io::Result<()> {
        copy_into_new(from, to, cancel)
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        let meta = std::fs::symlink_metadata(path)?;
        if meta.is_dir() {
            return Err(io::Error::from(io::ErrorKind::IsADirectory));
        }
        #[cfg(windows)]
        if std::os::windows::fs::FileTypeExt::is_symlink_dir(&meta.file_type()) {
            return std::fs::remove_dir(path);
        }
        std::fs::remove_file(path)
    }

    fn sync_dir(&self, dir: &Path) -> io::Result<()> {
        #[cfg(unix)]
        {
            match std::fs::File::open(dir)?.sync_all() {
                // The filesystem (some network drives) has no sync for folders.
                Err(e) if e.kind() == io::ErrorKind::InvalidInput => Ok(()),
                synced => synced,
            }
        }
        #[cfg(not(unix))]
        {
            // Windows: renames use MOVEFILE_WRITE_THROUGH instead.
            let _ = dir;
            Ok(())
        }
    }

    fn available_space(&self, path: &Path) -> io::Result<u64> {
        available_space(path)
    }

    #[cfg(target_os = "linux")]
    fn renumbers_files(&self, dir: &Path) -> bool {
        // FAT, exFAT and FUSE. The type of the number differs between systems.
        rustix::fs::statfs(dir).is_ok_and(|s| matches!(s.f_type, 0x4d44 | 0x2011_bab0 | 0x6573_5546))
    }

    fn link_target(&self, path: &Path) -> Option<PathBuf> {
        std::fs::read_link(path).ok()
    }
}

fn copy_into_new(from: &Path, to: &Path, cancel: &AtomicBool) -> io::Result<()> {
    let meta = std::fs::symlink_metadata(from)?;
    if meta.is_symlink() {
        return copy_link(from, to, &meta);
    }
    if meta.is_dir() {
        return Err(io::Error::from(io::ErrorKind::IsADirectory));
    }
    // Opening a pipe would wait for its other end.
    if !meta.is_file() {
        return Err(Refusal::NotCopyable.into());
    }
    let src = std::fs::File::open(from)?;
    let mut new = std::fs::OpenOptions::new();
    // Private until the copy has the permissions of the original.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut new, 0o600);
    let dst = new.write(true).create_new(true).open(to)?;
    let copied = copy_content(&src, &dst, cancel).and_then(|()| copy_attributes(from, to, &src, &dst, &meta));
    if copied.is_err() {
        drop(dst);
        let _ = std::fs::remove_file(to);
    }
    copied
}

/// Where the filesystem can (btrfs, XFS), the copy shares the blocks of the
/// original until one of them changes.
fn copy_content(src: &std::fs::File, dst: &std::fs::File, cancel: &AtomicBool) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    if !cancel.load(Ordering::Relaxed) && rustix::fs::ioctl_ficlone(dst, src).is_ok() {
        return Ok(());
    }
    copy_stream(src, dst, cancel)
}

fn copy_stream(mut src: &std::fs::File, mut dst: &std::fs::File, cancel: &AtomicBool) -> io::Result<()> {
    use std::io::{Read, Write};
    let mut buf = vec![0u8; 1 << 20];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        let n = match src.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        dst.write_all(&buf[..n])?;
    }
}

fn copy_attributes(
    from: &Path,
    to: &Path,
    src: &std::fs::File,
    dst: &std::fs::File,
    meta: &std::fs::Metadata,
) -> io::Result<()> {
    copy_extras(from, to, src, dst);
    dst.set_permissions(meta.permissions())?;
    let mut times = std::fs::FileTimes::new();
    if let Ok(t) = meta.modified() {
        times = times.set_modified(t);
    }
    if let Ok(t) = meta.accessed() {
        times = times.set_accessed(t);
    }
    #[cfg(any(windows, target_vendor = "apple"))]
    if let Ok(t) = meta.created() {
        #[cfg(target_vendor = "apple")]
        use std::os::darwin::fs::FileTimesExt;
        #[cfg(windows)]
        use std::os::windows::fs::FileTimesExt;
        times = times.set_created(t);
    }
    dst.set_times(times)?;
    dst.sync_all()
}

/// Extended attributes (tags, resource forks, access control lists). What the
/// target volume can't store is left out. `security.*` belongs to the place,
/// not to the file.
#[cfg(any(target_os = "linux", target_vendor = "apple"))]
fn copy_extras(_from: &Path, _to: &Path, src: &std::fs::File, dst: &std::fs::File) {
    use rustix::fs::{XattrFlags, fgetxattr, flistxattr, fsetxattr};
    use rustix::io::Errno;

    /// Reads with a buffer that grows until something is left free in it.
    fn whole(read: impl Fn(&mut [u8]) -> Result<usize, Errno>) -> Option<Vec<u8>> {
        const LARGEST: usize = 64 << 20;
        let mut buf = vec![0u8; 4096];
        while buf.len() <= LARGEST {
            match read(&mut buf) {
                Ok(n) if n < buf.len() => {
                    buf.truncate(n);
                    return Some(buf);
                }
                Ok(_) | Err(Errno::RANGE) => buf.resize(buf.len() * 8, 0),
                Err(_) => return None,
            }
        }
        None
    }

    let names = whole(|buf| flistxattr(src, buf)).unwrap_or_default();
    for name in names.split(|b| *b == 0).filter(|n| !n.is_empty() && !n.starts_with(b"security.")) {
        if let Some(value) = whole(|buf| fgetxattr(src, name, buf)) {
            let _ = fsetxattr(dst, name, &value, XattrFlags::empty());
        }
    }
}

/// Alternate data streams (such as where a download came from). What the
/// target volume can't store is left out.
#[cfg(windows)]
#[allow(unsafe_code)]
fn copy_extras(from: &Path, to: &Path, _src: &std::fs::File, _dst: &std::fs::File) {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{
        FindClose, FindFirstStreamW, FindNextStreamW, FindStreamInfoStandard, WIN32_FIND_STREAM_DATA,
    };
    let path = wide(from);
    let mut names = Vec::new();
    // SAFETY: zeroed is a valid bit pattern for this plain C struct; the path
    // is NUL-terminated; the handle is closed once and not used afterwards.
    unsafe {
        let mut data: WIN32_FIND_STREAM_DATA = std::mem::zeroed();
        let find = FindFirstStreamW(path.as_ptr(), FindStreamInfoStandard, (&raw mut data).cast(), 0);
        if find == INVALID_HANDLE_VALUE {
            return;
        }
        loop {
            let len = data.cStreamName.iter().position(|c| *c == 0).unwrap_or(data.cStreamName.len());
            names.push(std::ffi::OsString::from_wide(&data.cStreamName[..len]));
            if FindNextStreamW(find, (&raw mut data).cast()) == 0 {
                break;
            }
        }
        FindClose(find);
    }
    let stream = |p: &Path, name: &std::ffi::OsStr| {
        let mut s = p.as_os_str().to_os_string();
        s.push(name);
        s
    };
    for name in names.iter().filter(|n| *n != "::$DATA") {
        if let Ok(content) = std::fs::read(stream(from, name)) {
            let _ = std::fs::write(stream(to, name), content);
        }
    }
}

#[cfg(not(any(target_os = "linux", target_vendor = "apple", windows)))]
fn copy_extras(_from: &Path, _to: &Path, _src: &std::fs::File, _dst: &std::fs::File) {}

#[cfg(unix)]
fn copy_link(from: &Path, to: &Path, meta: &std::fs::Metadata) -> io::Result<()> {
    use rustix::fs::{AtFlags, CWD, Timespec, Timestamps, utimensat};
    use std::os::unix::fs::MetadataExt;
    std::os::unix::fs::symlink(std::fs::read_link(from)?, to)?;
    let times = Timestamps {
        last_access: Timespec { tv_sec: meta.atime(), tv_nsec: meta.atime_nsec() as _ },
        last_modification: Timespec { tv_sec: meta.mtime(), tv_nsec: meta.mtime_nsec() as _ },
    };
    let _ = utimensat(CWD, to, &times, AtFlags::SYMLINK_NOFOLLOW);
    Ok(())
}

#[cfg(windows)]
fn copy_link(from: &Path, to: &Path, meta: &std::fs::Metadata) -> io::Result<()> {
    use std::os::windows::fs::{FileTypeExt, symlink_dir, symlink_file};
    let target = std::fs::read_link(from)?;
    if meta.file_type().is_symlink_dir() { symlink_dir(target, to) } else { symlink_file(target, to) }
}

#[cfg(unix)]
fn available_space(path: &Path) -> io::Result<u64> {
    let s = rustix::fs::statvfs(path)?;
    Ok(s.f_bavail.saturating_mul(s.f_frsize))
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn available_space(path: &Path) -> io::Result<u64> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let w = wide(path);
    let mut free: u64 = 0;
    // SAFETY: the path buffer is NUL-terminated; the out pointer is valid for the call.
    let ok = unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(free) }
}

/// Atomic no-replace rename: `renameat2(RENAME_NOREPLACE)` on Linux,
/// `renameatx_np(RENAME_EXCL)` on macOS. Filesystems without the flag fall
/// back to `link` + `unlink` for files (also atomic), and only where hard
/// links are unavailable too (FAT, exFAT, directories) to check-then-rename,
/// which has a small race window.
#[cfg(unix)]
fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    use rustix::io::Errno;

    match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        Ok(()) => return Ok(()),
        Err(e) if e == Errno::INVAL || e == Errno::NOSYS || e == Errno::NOTSUP || e == Errno::OPNOTSUPP => {}
        Err(e) => return Err(e.into()),
    }
    let meta = std::fs::symlink_metadata(from)?;
    if !meta.is_dir() {
        match move_by_link(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if e == Errno::EXIST => return Err(e.into()),
            Err(_) => {}
        }
    }
    if std::fs::symlink_metadata(to).is_ok() {
        return Err(io::Error::from(io::ErrorKind::AlreadyExists));
    }
    std::fs::rename(from, to)
}

/// Gives the file its second name and takes the first one away. On failure it
/// keeps only the first.
#[cfg(unix)]
fn move_by_link(from: &Path, to: &Path) -> rustix::io::Result<()> {
    use rustix::fs::{AtFlags, CWD, linkat, unlink};
    linkat(CWD, from, CWD, to, AtFlags::empty())?;
    unlink(from).inspect_err(|_| {
        let _ = unlink(to);
    })
}

/// `path` for a Windows call: NUL-terminated and, when it is too long for the
/// classic limit, absolute and with the `\\?\` prefix that lifts it (as the
/// standard library does for its own calls).
#[cfg(windows)]
fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    const CLASSIC_LIMIT: usize = 248;
    let encode = |p: &Path| p.as_os_str().encode_wide().collect::<Vec<u16>>();
    let starts = |s: &[u16], with: &str| s.iter().copied().take(with.len()).eq(with.encode_utf16());
    let mut plain = encode(path);
    let mut prefix = "";
    if plain.len() >= CLASSIC_LIMIT && !starts(&plain, r"\\?\") {
        // The prefix also turns off the handling of "/" and "..".
        plain = std::path::absolute(path).map_or(plain, |full| encode(&full));
        prefix = r"\\?\";
        if starts(&plain, r"\\") {
            plain.drain(..2);
            prefix = r"\\?\UNC\";
        }
    }
    prefix.encode_utf16().chain(plain).chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};
    let (f, t) = (wide(from), wide(to));
    // SAFETY: both buffers are NUL-terminated and outlive the call. No
    // REPLACE_EXISTING: fail if the target exists; no COPY_ALLOWED: never copy
    // across volumes; WRITE_THROUGH: durable before returning.
    let ok = unsafe { MoveFileExW(f.as_ptr(), t.as_ptr(), MOVEFILE_WRITE_THROUGH) };
    if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn a_file_that_cannot_leave_its_folder_keeps_one_name() {
        let dir = tempfile::tempdir().unwrap();
        let locked = dir.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::write(locked.join("a"), "x").unwrap();
        let mode = |m| std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(m)).unwrap();
        mode(0o555);
        let moved = move_by_link(&locked.join("a"), &dir.path().join("a"));
        mode(0o755);
        // Nothing is locked for the superuser.
        if moved.is_err() {
            assert!(locked.join("a").exists() && !dir.path().join("a").exists());
        }
    }
}
