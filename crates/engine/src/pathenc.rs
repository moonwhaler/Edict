//! Lossless serde encoding for paths.
//!
//! Valid Unicode paths are stored as plain strings. Others are stored as
//! `{"raw": "<hex>"}`: the raw bytes on Unix, UTF-16 code units on Windows.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Repr {
    Text(String),
    Raw { raw: String },
}

fn to_repr(p: &Path) -> Repr {
    if let Some(s) = p.to_str() {
        return Repr::Text(s.to_owned());
    }
    Repr::Raw { raw: raw_hex(p) }
}

#[cfg(unix)]
fn raw_hex(p: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    p.as_os_str().as_bytes().iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(windows)]
fn raw_hex(p: &Path) -> String {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str().encode_wide().map(|u| format!("{u:04x}")).collect()
}

#[cfg(unix)]
fn from_raw(hex: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|i| hex.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok()))
        .collect::<Option<Vec<u8>>>()?;
    Some(PathBuf::from(std::ffi::OsString::from_vec(bytes)))
}

#[cfg(windows)]
fn from_raw(hex: &str) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let units = (0..hex.len())
        .step_by(4)
        .map(|i| hex.get(i..i + 4).and_then(|h| u16::from_str_radix(h, 16).ok()))
        .collect::<Option<Vec<u16>>>()?;
    Some(PathBuf::from(std::ffi::OsString::from_wide(&units)))
}

pub fn serialize<S: Serializer>(p: &Path, s: S) -> Result<S::Ok, S::Error> {
    to_repr(p).serialize(s)
}

pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<PathBuf, D::Error> {
    match Repr::deserialize(d)? {
        Repr::Text(s) => Ok(PathBuf::from(s)),
        Repr::Raw { raw } => from_raw(&raw).ok_or_else(|| serde::de::Error::custom("invalid raw path encoding")),
    }
}

pub mod opt {
    use super::*;

    pub fn serialize<S: Serializer>(p: &Option<PathBuf>, s: S) -> Result<S::Ok, S::Error> {
        p.as_deref().map(to_repr).serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<PathBuf>, D::Error> {
        match Option::<Repr>::deserialize(d)? {
            None => Ok(None),
            Some(Repr::Text(s)) => Ok(Some(PathBuf::from(s))),
            Some(Repr::Raw { raw }) => {
                from_raw(&raw).map(Some).ok_or_else(|| serde::de::Error::custom("invalid raw path encoding"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct W {
        #[serde(with = "super")]
        p: PathBuf,
    }

    #[test]
    fn text_round_trip() {
        let w = W { p: "/a/ä b".into() };
        let json = serde_json::to_string(&w).unwrap();
        assert_eq!(json, r#"{"p":"/a/ä b"}"#);
        assert_eq!(serde_json::from_str::<W>(&json).unwrap(), w);
    }

    #[cfg(unix)]
    #[test]
    fn raw_round_trip() {
        use std::os::unix::ffi::OsStringExt;
        let w = W { p: PathBuf::from(std::ffi::OsString::from_vec(vec![b'/', 0xff, b'x'])) };
        let json = serde_json::to_string(&w).unwrap();
        assert_eq!(json, r#"{"p":{"raw":"2fff78"}}"#);
        assert_eq!(serde_json::from_str::<W>(&json).unwrap(), w);
    }
}
