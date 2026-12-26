//! Companion groups: files that belong together (`IMG_1.CR3`, `IMG_1.JPG`,
//! `IMG_1.xmp`) are renamed together. Only the primary runs the steps;
//! every companion takes the primary's new folder and stem and keeps its own
//! extension. Groups succeed or fail as a whole.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use serde::{Deserialize, Serialize};

use crate::fs::Fs;
use crate::model::{Item, ItemKind, split_name};
use crate::natural;

/// `Film.en.forced`: the stem of a subtitle, with its language behind the
/// name of the film.
static WITH_LANGUAGE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?i)^(?<film>.+?)(?:\.(?:[a-z]{2,3}(?:-[a-z]{2,4})?|forced|default))+$").expect("valid")
});

fn yes() -> bool {
    true
}

fn default_sidecars() -> Vec<String> {
    ["xmp", "aae", "thm", "srt", "sub", "lrc", "cue"].map(String::from).to_vec()
}

fn default_primary() -> Vec<String> {
    [
        "cr3", "cr2", "nef", "arw", "raf", "orf", "rw2", "dng", "pef", "srw", "iiq", "heic", "heif", "jpg", "jpeg",
        "png", "tif", "tiff", "mov", "mp4",
    ]
    .map(String::from)
    .to_vec()
}

/// The `[companions]` table. Absent: no grouping.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Companions {
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Extensions of files that describe another file (never a primary).
    #[serde(default = "default_sidecars")]
    pub sidecars: Vec<String>,
    /// Which member becomes the primary: earlier extensions win.
    #[serde(default = "default_primary")]
    pub primary: Vec<String>,
}

impl Default for Companions {
    fn default() -> Self {
        Self { enabled: true, sidecars: default_sidecars(), primary: default_primary() }
    }
}

/// How a member relates to its group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Primary,
    /// Same stem, other format (`IMG_1.JPG` next to `IMG_1.CR3`).
    Alternate,
    /// A sidecar named like the stem (`IMG_1.xmp`).
    Sidecar,
    /// A sidecar named after the primary's full name (`IMG_1.CR3.xmp`).
    FullNameSidecar,
}

/// Group membership of an item. The primary is referenced by path, which
/// stays valid while items are filtered and reordered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub primary: Arc<Path>,
    pub role: Role,
    /// Not in the inputs: found next to a member on disk.
    pub discovered: bool,
}

impl Group {
    pub fn is_companion(&self) -> bool {
        self.role != Role::Primary
    }
}

struct Member {
    path: PathBuf,
    role: Role,
    in_batch: bool,
}

/// Groups the items in place and adds discovered siblings next to the first
/// member of their group, so the batch keeps its order. Paths in
/// `skip` (rows the user removed) are neither discovered nor grouped.
/// Returns the number of discovered items.
pub fn group(items: &mut Vec<Item>, cfg: &Companions, fs: &dyn Fs, skip: &HashSet<PathBuf>) -> usize {
    if !cfg.enabled {
        return 0;
    }
    let lower = |v: &[String]| -> Vec<String> { v.iter().map(|s| s.trim_start_matches('.').to_lowercase()).collect() };
    let sidecars = lower(&cfg.sidecars);
    let priority = lower(&cfg.primary);
    let in_batch: HashMap<PathBuf, usize> =
        items.iter().enumerate().filter(|(_, i)| i.kind == ItemKind::File).map(|(n, i)| (i.path.clone(), n)).collect();
    let dirs: BTreeSet<PathBuf> = in_batch.keys().filter_map(|p| p.parent()).map(Path::to_path_buf).collect();
    // Discovered items by the index of the batch item they follow.
    let mut added: BTreeMap<usize, Vec<Item>> = BTreeMap::new();
    for dir in dirs {
        let Ok(names) = fs.read_dir(&dir) else { continue };
        let mut names: Vec<String> = names.into_iter().filter_map(|n| n.into_string().ok()).collect();
        names.sort_by(|a, b| natural::compare(a, b));
        let present: HashSet<String> = names.iter().map(|n| n.to_lowercase()).collect();
        let is_sidecar = |ext: &Option<String>| ext.as_ref().is_some_and(|e| sidecars.contains(&e.to_lowercase()));
        // Stems of the files a sidecar can belong to.
        let mains: HashSet<String> = names
            .iter()
            .map(|n| split_name(n, ItemKind::File))
            .filter(|(_, ext)| !is_sidecar(ext))
            .map(|(stem, _)| stem.to_lowercase())
            .collect();
        // key: lower-case stem shared by the group.
        let mut groups: HashMap<String, Vec<Member>> = HashMap::new();
        for name in &names {
            if name.starts_with('.') {
                continue;
            }
            let path = dir.join(name);
            if skip.contains(&path) {
                continue;
            }
            let (stem, ext) = split_name(name, ItemKind::File);
            let Some(ext) = ext else { continue };
            let ext_l = ext.to_lowercase();
            let (key, role) = if sidecars.contains(&ext_l) {
                let (inner, inner_ext) = split_name(&stem, ItemKind::File);
                if inner_ext.is_some() && present.contains(&stem.to_lowercase()) {
                    (inner.to_lowercase(), Role::FullNameSidecar)
                } else {
                    let stem = stem.to_lowercase();
                    let film = WITH_LANGUAGE.captures(&stem).map(|c| c["film"].to_owned());
                    let film = film.filter(|f| !mains.contains(&stem) && mains.contains(f));
                    (film.unwrap_or(stem), Role::Sidecar)
                }
            } else {
                (stem.to_lowercase(), Role::Alternate)
            };
            groups.entry(key).or_default().push(Member { in_batch: in_batch.contains_key(&path), path, role });
        }
        for mut members in groups.into_values() {
            if members.len() < 2 {
                continue;
            }
            let Some(first) = members.iter().filter_map(|m| in_batch.get(&m.path).copied()).min() else { continue };
            // Only directory entries that are files can join.
            members.retain(|m| m.in_batch || fs.stat(&m.path).is_ok_and(|id| id.kind == ItemKind::File));
            let rank = |m: &Member| -> (usize, String) {
                let ext = m.path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
                let r = priority.iter().position(|p| *p == ext).unwrap_or(priority.len());
                (r, m.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
            };
            let primary_idx = members
                .iter()
                .enumerate()
                .filter(|(_, m)| m.role == Role::Alternate)
                .min_by(|(_, a), (_, b)| {
                    let (ra, na) = rank(a);
                    let (rb, nb) = rank(b);
                    ra.cmp(&rb).then_with(|| natural::compare(&na, &nb))
                })
                .map(|(i, _)| i);
            let Some(pi) = primary_idx else { continue };
            if members.len() < 2 {
                continue;
            }
            let primary: Arc<Path> = Arc::from(members[pi].path.as_path());
            for (k, m) in members.iter().enumerate() {
                let role = if k == pi { Role::Primary } else { m.role };
                let g = Group { primary: primary.clone(), role, discovered: !m.in_batch };
                match in_batch.get(&m.path) {
                    Some(&n) => items[n].group = Some(g),
                    None => {
                        let mut it = Item::new(m.path.clone(), items[first].root.clone(), ItemKind::File);
                        it.group = Some(g);
                        added.entry(first).or_default().push(it);
                    }
                }
            }
        }
    }
    let n = added.values().map(Vec::len).sum();
    for (i, item) in std::mem::take(items).into_iter().enumerate() {
        items.push(item);
        items.extend(added.remove(&i).into_iter().flatten());
    }
    n
}

/// The target of a companion, derived from its primary's source and target.
/// `new_stem` is the stem of the primary's new name: which part of
/// `Dr. Strange` is the extension can't be told from the name.
pub fn companion_target(
    primary_source: &Path,
    primary_target: &Path,
    new_stem: &str,
    role: Role,
    own_source: &Path,
) -> PathBuf {
    let name_of = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let dir = primary_target.parent().unwrap_or(Path::new(""));
    let target_name = name_of(primary_target);
    let own_name = name_of(own_source);
    let (own_stem, own_ext) = split_name(&own_name, ItemKind::File);
    let name = match (role, own_ext) {
        (Role::FullNameSidecar, Some(e)) => {
            if own_stem.to_lowercase() == name_of(primary_source).to_lowercase() {
                // Named after the primary: follow its new full name.
                format!("{target_name}.{e}")
            } else {
                // Named after another member (IMG_1.JPG.xmp): keep that member's extension.
                match split_name(&own_stem, ItemKind::File).1 {
                    Some(inner) => format!("{new_stem}.{inner}.{e}"),
                    None => format!("{new_stem}.{e}"),
                }
            }
        }
        (Role::Sidecar, Some(e)) => {
            // Film.en.srt keeps its language.
            let film = split_name(&name_of(primary_source), ItemKind::File).0;
            let language = own_stem.get(film.len()..).unwrap_or_default();
            format!("{new_stem}{language}.{e}")
        }
        (_, Some(e)) => format!("{new_stem}.{e}"),
        (_, None) => new_stem.to_owned(),
    };
    dir.join(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::FakeFs;

    fn items(fs: &FakeFs, names: &[&str]) -> Vec<Item> {
        names
            .iter()
            .map(|n| {
                fs.add_file(format!("/r/{n}"), 1);
                Item::new(format!("/r/{n}").into(), "/r".into(), ItemKind::File)
            })
            .collect()
    }

    fn roles(items: &[Item]) -> Vec<(String, Option<Role>, bool)> {
        let mut v: Vec<_> = items
            .iter()
            .map(|i| {
                (
                    i.path.file_name().unwrap().to_string_lossy().into_owned(),
                    i.group.as_ref().map(|g| g.role),
                    i.group.as_ref().is_some_and(|g| g.discovered),
                )
            })
            .collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }

    #[test]
    fn groups_and_discovers_siblings() {
        let fs = FakeFs::new(false);
        fs.add_file("/r/IMG_1.JPG", 1);
        fs.add_file("/r/IMG_1.xmp", 1);
        fs.add_file("/r/IMG_1.CR3.xmp", 1);
        fs.add_file("/r/other.txt", 1);
        let mut it = items(&fs, &["IMG_1.CR3", "IMG_2.jpg"]);
        let n = group(&mut it, &Companions::default(), &fs, &HashSet::new());
        assert_eq!(n, 3);
        assert_eq!(
            roles(&it),
            vec![
                ("IMG_1.CR3".into(), Some(Role::Primary), false),
                ("IMG_1.CR3.xmp".into(), Some(Role::FullNameSidecar), true),
                ("IMG_1.JPG".into(), Some(Role::Alternate), true),
                ("IMG_1.xmp".into(), Some(Role::Sidecar), true),
                ("IMG_2.jpg".into(), None, false),
            ]
        );
        // Removed rows are not pulled back in.
        let mut it = items(&fs, &["IMG_1.CR3"]);
        let skip: HashSet<PathBuf> = [PathBuf::from("/r/IMG_1.JPG")].into();
        group(&mut it, &Companions::default(), &fs, &skip);
        assert!(!it.iter().any(|i| i.path.ends_with("IMG_1.JPG")));
    }

    #[test]
    fn subtitles_with_a_language_belong_to_their_film() {
        let fs = FakeFs::new(false);
        for n in ["Film.en.srt", "film.pt-BR.forced.srt", "Film.Teil.2.srt", "Other.en.srt"] {
            fs.add_file(format!("/r/{n}"), 1);
        }
        let mut it = items(&fs, &["Film.mkv"]);
        assert_eq!(group(&mut it, &Companions::default(), &fs, &HashSet::new()), 2);
        let sidecar = |n: &str| (n.to_owned(), Some(Role::Sidecar), true);
        assert_eq!(roles(&it)[0], sidecar("Film.en.srt"));
        assert_eq!(roles(&it)[2], sidecar("film.pt-BR.forced.srt"));
        assert!(it.iter().all(|i| i.group.as_ref().unwrap().primary.ends_with("Film.mkv")));
    }

    #[test]
    fn targets_follow_the_primary() {
        let s = Path::new("/r/IMG_1.CR3");
        let t = Path::new("/r/2024/Holiday 01.cr3");
        let c = |role, own: &str| companion_target(s, t, "Holiday 01", role, Path::new(own));
        assert_eq!(c(Role::Alternate, "/r/IMG_1.JPG"), PathBuf::from("/r/2024/Holiday 01.JPG"));
        assert_eq!(c(Role::Sidecar, "/r/IMG_1.xmp"), PathBuf::from("/r/2024/Holiday 01.xmp"));
        assert_eq!(c(Role::FullNameSidecar, "/r/IMG_1.CR3.xmp"), PathBuf::from("/r/2024/Holiday 01.cr3.xmp"));
        assert_eq!(c(Role::FullNameSidecar, "/r/IMG_1.JPG.xmp"), PathBuf::from("/r/2024/Holiday 01.JPG.xmp"));
        assert_eq!(c(Role::Sidecar, "/r/IMG_1.en.forced.srt"), PathBuf::from("/r/2024/Holiday 01.en.forced.srt"));
        let t = Path::new("/r/Dr. Strange");
        let c = |role, own: &str| companion_target(s, t, "Dr. Strange", role, Path::new(own));
        assert_eq!(c(Role::Alternate, "/r/IMG_1.JPG"), PathBuf::from("/r/Dr. Strange.JPG"));
        assert_eq!(c(Role::FullNameSidecar, "/r/IMG_1.CR3.xmp"), PathBuf::from("/r/Dr. Strange.xmp"));
    }
}
