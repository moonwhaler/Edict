//! File paths in pasted text: one per line, as plain paths, in quotes, or as
//! the `file://` addresses file managers and browsers copy.

use std::path::PathBuf;

/// The absolute paths in `text`. Other lines are left out.
pub fn paths(text: &str) -> Vec<PathBuf> {
    text.lines().map(|line| path(unquoted(line.trim()))).filter(|p| p.is_absolute()).collect()
}

fn unquoted(line: &str) -> &str {
    ['"', '\''].iter().find_map(|q| line.strip_prefix(*q)?.strip_suffix(*q)).unwrap_or(line)
}

fn path(line: &str) -> PathBuf {
    let Some(address) = line.strip_prefix("file:") else { return line.into() };
    let path = match address.strip_prefix("//") {
        // The name of this computer may stand before the path.
        Some(rest) => rest.find('/').map_or(rest, |at| &rest[at..]),
        None => address,
    };
    // `file:///C:/folder`
    let path = if cfg!(windows) { path.trim_start_matches('/') } else { path };
    from_bytes(decoded(path))
}

/// Replaces each `%20` with the byte it stands for.
fn decoded(address: &str) -> Vec<u8> {
    let bytes = address.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let code = address.get(i + 1..i + 3).filter(|_| bytes[i] == b'%');
        match code.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    out
}

#[cfg(unix)]
fn from_bytes(bytes: Vec<u8>) -> PathBuf {
    <std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(bytes).into()
}

#[cfg(not(unix))]
fn from_bytes(bytes: Vec<u8>) -> PathBuf {
    String::from_utf8_lossy(&bytes).into_owned().into()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn addresses_quotes_and_plain_paths_are_read() {
        let read = |text: &str| paths(text).iter().map(|p| p.display().to_string()).collect::<Vec<_>>();
        assert_eq!(read("/a b/c.txt\r\n\n  /d\n"), ["/a b/c.txt", "/d"]);
        assert_eq!(read("copy\nfile:///a%20b/M%C3%BCll%23.txt"), ["/a b/Müll#.txt"]);
        assert_eq!(read("file://localhost/x\nfile:/y"), ["/x", "/y"]);
        assert_eq!(read("\"/a b\"\n'/c'"), ["/a b", "/c"]);
        assert_eq!(read("file:///100%\nfile:///5%zz%é"), ["/100%", "/5%zz%é"]);
        assert_eq!(read("/100%20 done"), ["/100%20 done"], "a plain path is taken as it is");
        assert!(read("some words\nnotes.txt\nhttps://example.org/a").is_empty());
        use std::os::unix::ffi::OsStrExt;
        assert_eq!(paths("file:///caf%E9")[0].as_os_str().as_bytes(), b"/caf\xe9");
    }
}
