use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};

use edict_engine::metadata::{HashAlg, MetaRecord, MetaValue};
use edict_engine::value::Value;
use sha1::Digest;

use crate::source::Source;

enum Hasher {
    Crc32(crc32fast::Hasher),
    Md5(md5::Md5),
    Sha1(sha1::Sha1),
    Sha256(sha2::Sha256),
    Blake3(Box<blake3::Hasher>),
}

impl Hasher {
    fn new(alg: HashAlg) -> Self {
        match alg {
            HashAlg::Crc32 => Hasher::Crc32(crc32fast::Hasher::new()),
            HashAlg::Md5 => Hasher::Md5(md5::Md5::new()),
            HashAlg::Sha1 => Hasher::Sha1(sha1::Sha1::new()),
            HashAlg::Sha256 => Hasher::Sha256(sha2::Sha256::new()),
            HashAlg::Blake3 => Hasher::Blake3(Box::new(blake3::Hasher::new())),
        }
    }

    fn update(&mut self, b: &[u8]) {
        match self {
            Hasher::Crc32(h) => h.update(b),
            Hasher::Md5(h) => h.update(b),
            Hasher::Sha1(h) => h.update(b),
            Hasher::Sha256(h) => h.update(b),
            Hasher::Blake3(h) => {
                h.update(b);
            }
        }
    }

    fn finish(self) -> String {
        fn hex(b: &[u8]) -> String {
            b.iter().map(|x| format!("{x:02x}")).collect()
        }
        match self {
            Hasher::Crc32(h) => format!("{:08x}", h.finalize()),
            Hasher::Md5(h) => hex(&h.finalize()),
            Hasher::Sha1(h) => hex(&h.finalize()),
            Hasher::Sha256(h) => hex(&h.finalize()),
            Hasher::Blake3(h) => h.finalize().to_hex().to_string(),
        }
    }
}

/// Digests of the file content for the given algorithms, in one pass.
/// `None` when a read failed or `cancel` was set.
pub fn digest(src: &mut Source, algs: &[HashAlg], cancel: &AtomicBool) -> Option<Vec<(HashAlg, String)>> {
    let mut hashers: Vec<(HashAlg, Hasher)> = algs.iter().map(|a| (*a, Hasher::new(*a))).collect();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let n = match src.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        };
        for (_, h) in &mut hashers {
            h.update(&buf[..n]);
        }
    }
    Some(hashers.into_iter().map(|(a, h)| (a, h.finish())).collect())
}

pub fn record(alg: HashAlg, hex: String) -> MetaRecord {
    MetaRecord::from([(alg.token(), MetaValue::Value(Value::Str(hex)))])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_digests() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("hello");
        std::fs::write(&p, "hello").unwrap();
        let never = AtomicBool::new(false);
        let mut src = Source::open(&p, &never).unwrap().unwrap();
        let d = digest(&mut src, &HashAlg::ALL, &never).unwrap();
        let get = |a: HashAlg| d.iter().find(|(x, _)| *x == a).unwrap().1.clone();
        assert_eq!(get(HashAlg::Crc32), "3610a686");
        assert_eq!(get(HashAlg::Md5), "5d41402abc4b2a76b9719d911017c592");
        assert_eq!(get(HashAlg::Sha1), "aaf4c61ddcc5e8a2dabede0f3b482cd9aea9434d");
        assert_eq!(get(HashAlg::Sha256), "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824");
        assert_eq!(get(HashAlg::Blake3), "ea8f163db38682925e4491c5e58d4bb3506ef8c14eb78a86e908c5624a67200f");
        assert!(digest(&mut src, &[HashAlg::Md5], &AtomicBool::new(true)).is_none());
    }
}
