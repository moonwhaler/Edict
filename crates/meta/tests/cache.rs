//! What is known about a file is kept as long as it holds, and no longer.

#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use edict_engine::fs::{CachedFs, RealFs};
use edict_engine::metadata::{Family, HashAlg, MetaSource};
use edict_engine::{Item, ItemKind};
use edict_meta::MetaCache;

const CRC: Family = Family::Hash(HashAlg::Crc32);

fn crc(cache: &MetaCache, path: &Path) -> String {
    cache.read(path, CRC).unwrap().unwrap()["hash.crc32"].to_value(&jiff::tz::TimeZone::UTC).to_string()
}

fn modified(path: &Path) -> SystemTime {
    std::fs::metadata(path).unwrap().modified().unwrap()
}

/// Other content of the same length, with the modification time put back.
fn rewrite(path: &Path, text: &str) {
    let before = modified(path);
    std::fs::write(path, text).unwrap();
    std::fs::File::options().write(true).open(path).unwrap().set_modified(before).unwrap();
}

/// As tag editors do that keep the time and write into a tag's spare room.
#[cfg(unix)]
#[test]
fn a_change_that_keeps_size_and_time_is_seen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.txt");
    std::fs::write(&path, "one").unwrap();
    let cache = MetaCache::new(Arc::new(RealFs));
    let before = crc(&cache, &path);
    std::thread::sleep(std::time::Duration::from_millis(20));
    rewrite(&path, "two");
    assert_ne!(crc(&cache, &path), before);
}

/// Content that changes unseen tells a kept value from one read again.
#[test]
fn what_is_known_moves_with_the_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    std::fs::create_dir(path("sub")).unwrap();
    for name in ["a", "b", "sub/c"] {
        std::fs::write(path(name), name).unwrap();
    }
    let cache = MetaCache::new(Arc::new(RealFs));
    let known = ["a", "b", "sub/c"].map(|name| crc(&cache, &path(name)));

    // Two files swap their names, and a folder gets another one.
    std::fs::rename(path("a"), path("x")).unwrap();
    std::fs::rename(path("b"), path("a")).unwrap();
    std::fs::rename(path("x"), path("b")).unwrap();
    std::fs::rename(path("sub"), path("new")).unwrap();
    for (name, text) in [("a", "B"), ("b", "A"), ("new/c", "SUB/C")] {
        rewrite(&path(name), text);
    }
    cache.follow(|p| {
        let to = match p.strip_prefix(dir.path()).unwrap().to_str().unwrap() {
            "a" => "b",
            "b" => "a",
            _ => "new/c",
        };
        path(to)
    });
    assert_eq!([crc(&cache, &path("b")), crc(&cache, &path("a")), crc(&cache, &path("new/c"))], known);

    // Only the move itself is excused.
    #[cfg(unix)]
    {
        std::thread::sleep(std::time::Duration::from_millis(20));
        rewrite(&path("a"), "C");
        assert_ne!(crc(&cache, &path("a")), known[1]);
    }
    std::fs::write(path("b"), "longer").unwrap();
    assert_ne!(crc(&cache, &path("b")), known[0]);
}

/// A cache that goes by the times it saw first, so a value read again shows
/// the new content and a kept one doesn't.
fn blind_to_changes() -> MetaCache {
    MetaCache::new(Arc::new(CachedFs::new(Arc::new(RealFs))))
}

#[test]
fn files_off_the_list_are_forgotten() {
    let dir = tempfile::tempdir().unwrap();
    let [a, b] = ["a", "b"].map(|name| dir.path().join(name));
    let write = |text: &str| [&a, &b].map(|p| std::fs::write(p, text).unwrap());
    let cache = blind_to_changes();
    let shown = || [&a, &b].map(|p| crc(&cache, p));
    write("one");
    let [one, _] = shown();
    write("two");
    cache.retain(|p| p == a);
    let [kept, two] = shown();
    assert_eq!(kept, one);
    assert_ne!(two, one);
    cache.clear();
    assert_eq!(shown(), [two.clone(), two]);
}

/// A reader stops within the file it is on, and what it had is not kept.
#[test]
fn a_cancelled_read_leaves_nothing_behind() {
    let dir = tempfile::tempdir().unwrap();
    let song = dir.path().join("a.mp3");
    std::fs::File::create(&song).unwrap().set_len(1 << 40).unwrap();
    let items = [Item::new(song.clone(), dir.path().into(), ItemKind::File)];
    let cache = blind_to_changes();
    let cancel = AtomicBool::new(false);
    let finished = std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(5));
            cancel.store(true, Ordering::Relaxed);
        });
        cache.prefetch(&items, &[Family::Audio].into(), &cancel, &|_, _| {})
    });
    assert!(!finished);
    let wav =
        b"RIFF\x28\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x44\xac\0\0\x88\x58\x01\0\x02\0\x10\0data\x04\0\0\0\0\0\0\0";
    std::fs::write(&song, wav).unwrap();
    assert!(cache.read(&song, Family::Audio).unwrap().is_some());
}
