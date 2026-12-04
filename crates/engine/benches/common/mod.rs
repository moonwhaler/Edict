//! Shared benchmark fixture: a flat folder of synthetic music files and the
//! reference recipe from the plan (template + regex replace + case + sanitize).

use edict_engine::fs::FakeFs;
use edict_engine::recipe::{self, Recipe};
use edict_engine::{Item, ItemKind};

pub const REFERENCE_RECIPE: &str = r#"
schema = 1
name = "Reference"

[[step]]
type = "replace"
regex = true
find = '^(\d+)[ _-]+'
replace = ""

[[step]]
type = "template"
pattern = "{n:auto} - {stem|replace('_', ' ')|collapse}"

[[step]]
type = "case"
mode = "title"

[[step]]
type = "sanitize"
"#;

pub fn recipe() -> Recipe {
    let loaded = recipe::parse(REFERENCE_RECIPE).expect("reference recipe parses");
    assert!(loaded.runnable(), "{:?}", loaded.issues);
    loaded.recipe
}

pub fn names(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("{:05}_track_name_{}_some ARTIST.flac", i, i % 97)).collect()
}

pub fn items(n: usize) -> Vec<Item> {
    names(n).into_iter().map(|s| Item::new(format!("/r/{s}").into(), "/r".into(), ItemKind::File)).collect()
}

pub fn fake_fs(n: usize) -> FakeFs {
    let fs = FakeFs::new(false);
    fs.add_dir("/r");
    for (i, s) in names(n).into_iter().enumerate() {
        fs.add_file(format!("/r/{s}"), i as u64);
    }
    fs
}
