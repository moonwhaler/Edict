//! Tokens: named values a template can use. M1 provides filesystem tokens;
//! audio, image, video and hash providers plug in here later.

use std::sync::OnceLock;
use std::time::SystemTime;

use jiff::tz::TimeZone;

use crate::model::{Item, ItemKind, NameParts};
use crate::value::{Value, ValueKind};

pub struct TokenInfo {
    pub name: &'static str,
    pub kind: ValueKind,
    pub doc: &'static str,
    pub example: &'static str,
}

const fn t(name: &'static str, kind: ValueKind, doc: &'static str, example: &'static str) -> TokenInfo {
    TokenInfo { name, kind, doc, example }
}

use ValueKind::{DateTime, Int, Str};

/// Every token this version knows. `name`, `stem`, `ext` and `dir` are the
/// *current* name (after earlier steps); `orig.*` is the name before any step.
pub const TOKENS: &[TokenInfo] = &[
    t("name", Str, "Current file name with extension.", "holiday.jpg"),
    t("stem", Str, "Current name without extension.", "holiday"),
    t("ext", Str, "Current extension without the dot (empty if none).", "jpg"),
    t("dir", Str, "Current folders below the root, joined with /.", "2024/summer"),
    t("orig.name", Str, "Original file name.", "IMG_0042.JPG"),
    t("orig.stem", Str, "Original name without extension.", "IMG_0042"),
    t("orig.ext", Str, "Original extension.", "JPG"),
    t("parent", Str, "Name of the folder the item is in.", "Summer"),
    t("parent2", Str, "Name of the folder above that.", "2024"),
    t("path", Str, "Original path below the root, with /.", "2024/Summer/IMG_0042.JPG"),
    t("depth", Int, "Number of folders between the root and the item.", "2"),
    t("kind", Str, "\"file\" or \"folder\".", "file"),
    t("size", Int, "Size in bytes (files only).", "2483991"),
    t("created", DateTime, "Creation time (where the filesystem records it).", "2024-07-14"),
    t("modified", DateTime, "Last modification time.", "2024-07-15"),
];

pub fn find(name: &str) -> Option<&'static TokenInfo> {
    TOKENS.iter().find(|t| t.name == name)
}

#[derive(Debug, Clone)]
struct Meta {
    len: u64,
    created: Option<SystemTime>,
    modified: Option<SystemTime>,
}

/// Per-item token source. Metadata is read lazily, at most once, and only
/// when a token needs it.
pub struct ItemTokens<'a> {
    item: &'a Item,
    original: Option<NameParts>,
    meta: OnceLock<Option<Meta>>,
}

impl<'a> ItemTokens<'a> {
    pub fn new(item: &'a Item) -> Self {
        Self { item, original: NameParts::from_item(item).ok(), meta: OnceLock::new() }
    }

    pub fn item(&self) -> &'a Item {
        self.item
    }

    pub fn original(&self) -> Option<&NameParts> {
        self.original.as_ref()
    }

    fn meta(&self) -> Option<&Meta> {
        self.meta
            .get_or_init(|| {
                std::fs::symlink_metadata(&self.item.path).ok().map(|m| Meta {
                    len: m.len(),
                    created: m.created().ok(),
                    modified: m.modified().ok(),
                })
            })
            .as_ref()
    }

    fn component(&self, up: usize) -> Value {
        let mut p = self.item.path.parent();
        for _ in 0..up {
            p = p.and_then(std::path::Path::parent);
        }
        match p.and_then(|p| p.file_name()).and_then(|n| n.to_str()) {
            Some(s) => Value::Str(s.to_owned()),
            None => Value::Missing,
        }
    }

    /// Resolves a token. `current` is the name as edited by earlier steps.
    pub fn resolve(&self, name: &str, current: Option<&NameParts>, tz: &TimeZone) -> Value {
        let cur = current.or(self.original.as_ref());
        let s = |v: &str| Value::Str(v.to_owned());
        match name {
            "name" => cur.map_or(Value::Missing, |p| Value::Str(p.file_name())),
            "stem" => cur.map_or(Value::Missing, |p| s(&p.stem)),
            "ext" => cur.map_or(Value::Missing, |p| s(p.ext.as_deref().unwrap_or(""))),
            "dir" => cur.map_or(Value::Missing, |p| Value::Str(p.dir.join("/"))),
            "orig.name" => self.original.as_ref().map_or(Value::Missing, |p| Value::Str(p.file_name())),
            "orig.stem" => self.original.as_ref().map_or(Value::Missing, |p| s(&p.stem)),
            "orig.ext" => self.original.as_ref().map_or(Value::Missing, |p| s(p.ext.as_deref().unwrap_or(""))),
            "parent" => self.component(0),
            "parent2" => self.component(1),
            "path" => self.original.as_ref().map_or(Value::Missing, |p| {
                let mut parts = p.dir.clone();
                parts.push(p.file_name());
                Value::Str(parts.join("/"))
            }),
            "depth" => self.original.as_ref().map_or(Value::Missing, |p| Value::Int(p.dir.len() as i64)),
            "kind" => s(if self.item.kind == ItemKind::Dir { "folder" } else { "file" }),
            "size" if self.item.kind == ItemKind::File => {
                self.meta().map_or(Value::Missing, |m| Value::Int(i64::try_from(m.len).unwrap_or(i64::MAX)))
            }
            "created" => self.meta().and_then(|m| m.created).map_or(Value::Missing, |t| Value::from_system_time(t, tz)),
            "modified" => {
                self.meta().and_then(|m| m.modified).map_or(Value::Missing, |t| Value::from_system_time(t, tz))
            }
            _ => Value::Missing,
        }
    }
}
