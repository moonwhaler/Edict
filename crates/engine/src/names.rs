//! File-name validity rules for the current OS and for portable names.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::problem::Problem;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NameRules {
    /// What the local operating system accepts.
    #[default]
    CurrentOs,
    /// Names valid on Windows, macOS and Linux alike.
    Portable,
}

const WINDOWS_INVALID: &[char] = &['<', '>', ':', '"', '/', '\\', '|', '?', '*'];
const WINDOWS_RESERVED: &[&str] = &[
    "CON",
    "PRN",
    "AUX",
    "NUL",
    "COM0",
    "COM1",
    "COM2",
    "COM3",
    "COM4",
    "COM5",
    "COM6",
    "COM7",
    "COM8",
    "COM9",
    "COM\u{b9}",
    "COM\u{b2}",
    "COM\u{b3}",
    "LPT0",
    "LPT1",
    "LPT2",
    "LPT3",
    "LPT4",
    "LPT5",
    "LPT6",
    "LPT7",
    "LPT8",
    "LPT9",
    "LPT\u{b9}",
    "LPT\u{b2}",
    "LPT\u{b3}",
    "CONIN$",
    "CONOUT$",
];
const MAX_NAME: usize = 255;
const MAX_WINDOWS_PATH: usize = 259;
const MAX_UNIX_PATH: usize = 4095;

fn windows_rules(rules: NameRules) -> bool {
    rules == NameRules::Portable || cfg!(windows)
}

fn mac_rules(rules: NameRules) -> bool {
    rules == NameRules::Portable || cfg!(target_os = "macos")
}

/// Whether `ch` is not allowed in a name under `rules`.
pub fn invalid_char(ch: char, rules: NameRules) -> bool {
    ch == '/'
        || ch == '\0'
        || (windows_rules(rules) && (WINDOWS_INVALID.contains(&ch) || (ch as u32) < 0x20))
        || (mac_rules(rules) && ch == ':')
}

/// Whether trailing dots/spaces and reserved device names are a concern.
pub fn windows_restrictions(rules: NameRules) -> bool {
    windows_rules(rules)
}

/// Whether a name's base (before the first dot) is a reserved Windows device name.
pub fn is_reserved(name: &str) -> bool {
    let base = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    WINDOWS_RESERVED.iter().any(|r| r.eq_ignore_ascii_case(base))
}

pub const MAX_NAME_LEN: usize = MAX_NAME;

/// Checks one final path component (file or folder name).
pub fn check_name(name: &str, rules: NameRules) -> Vec<Problem> {
    let mut out = Vec::new();
    if name.is_empty() {
        out.push(Problem::EmptyName);
        return out;
    }
    if name == "." || name == ".." {
        out.push(Problem::EscapesRoot);
        return out;
    }
    let win = windows_rules(rules);
    let mut seen = Vec::new();
    for ch in name.chars() {
        if invalid_char(ch, rules) && !seen.contains(&ch) {
            seen.push(ch);
            out.push(Problem::InvalidChar { ch });
        }
    }
    if win {
        if name.ends_with('.') || name.ends_with(' ') {
            out.push(Problem::TrailingDotOrSpace);
        }
        let base = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
        if WINDOWS_RESERVED.iter().any(|r| r.eq_ignore_ascii_case(base)) {
            out.push(Problem::ReservedName { name: base.to_owned() });
        }
        let units = name.encode_utf16().count();
        if units > MAX_NAME {
            out.push(Problem::NameTooLong { len: units, max: MAX_NAME });
        }
    }
    if !cfg!(windows) || rules == NameRules::Portable {
        let bytes = name.len();
        if bytes > MAX_NAME && !out.iter().any(|p| matches!(p, Problem::NameTooLong { .. })) {
            out.push(Problem::NameTooLong { len: bytes, max: MAX_NAME });
        }
    }
    out
}

/// Checks a folder component produced by a path template. Backslashes are
/// never allowed here: `/` is the only separator on every system.
pub fn check_dir_component(name: &str, rules: NameRules) -> Vec<Problem> {
    let mut out = check_name(name, rules);
    if name.contains('\\') && !out.iter().any(|p| matches!(p, Problem::InvalidChar { ch: '\\' })) {
        out.push(Problem::InvalidChar { ch: '\\' });
    }
    out
}

pub fn check_path_len(path: &Path, rules: NameRules) -> Option<Problem> {
    let text = path.as_os_str().to_string_lossy();
    if windows_rules(rules) {
        let units = text.encode_utf16().count();
        if units > MAX_WINDOWS_PATH {
            return Some(Problem::PathTooLong { len: units, max: MAX_WINDOWS_PATH });
        }
    }
    if !cfg!(windows) {
        let bytes = path.as_os_str().len();
        if bytes > MAX_UNIX_PATH {
            return Some(Problem::PathTooLong { len: bytes, max: MAX_UNIX_PATH });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_rules() {
        let p = NameRules::Portable;
        assert!(check_name("ok name.txt", p).is_empty());
        assert_eq!(check_name("a:b", p), vec![Problem::InvalidChar { ch: ':' }]);
        assert_eq!(check_name("trail.", p), vec![Problem::TrailingDotOrSpace]);
        assert_eq!(check_name("con.txt", p), vec![Problem::ReservedName { name: "con".into() }]);
        assert_eq!(check_name("COM1", p), vec![Problem::ReservedName { name: "COM1".into() }]);
        assert!(check_name("console.txt", p).is_empty());
        assert_eq!(check_name("", p), vec![Problem::EmptyName]);
        assert_eq!(check_name("..", p), vec![Problem::EscapesRoot]);
        assert!(matches!(check_name(&"x".repeat(256), p)[..], [Problem::NameTooLong { .. }]));
    }

    #[test]
    fn slash_always_invalid() {
        assert_eq!(check_name("a/b", NameRules::CurrentOs), vec![Problem::InvalidChar { ch: '/' }]);
        assert!(!check_dir_component("a\\b", NameRules::CurrentOs).is_empty());
    }
}
