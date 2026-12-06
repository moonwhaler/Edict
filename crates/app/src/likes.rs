//! "Files like these": simple conditions that hold for every selected file
//! and for no other file in the list, so a step can be limited to a
//! hand-picked set without naming files in the recipe.

use std::path::Path;

use crate::cond_edit::Row;

/// Metadata values worth trying, after the traits of the name itself.
pub const META: &[&str] = &["exif.model", "video.model", "audio.albumartist", "audio.artist", "audio.album"];

/// Reads one value (token) of a file.
pub type Read<'a> = &'a dyn Fn(&Path, &str) -> Option<String>;

fn lower(s: &str) -> String {
    s.to_lowercase()
}

fn part(p: &Path, f: impl Fn(&Path) -> Option<&std::ffi::OsStr>) -> Option<String> {
    f(p).map(|s| s.to_string_lossy().into_owned())
}

/// The value all of `items` share (compared exactly), if they do.
fn shared(items: &[&Path], value: &dyn Fn(&Path) -> Option<String>) -> Option<String> {
    let first = value(items.first()?)?;
    items[1..].iter().all(|p| value(p).as_ref() == Some(&first)).then_some(first)
}

/// Conditions true for all of `selected` and none of `others`. `meta` reads
/// one value of a file; pass `None` to look at names only (large lists).
/// Others are compared ignoring case, so a condition never catches more
/// files than promised, however the comparison treats case.
pub fn likes(selected: &[&Path], others: &[&Path], meta: Option<Read<'_>>) -> Vec<Row> {
    let mut out = Vec::new();
    if selected.is_empty() || others.is_empty() {
        return out;
    }
    let apart = |value: &dyn Fn(&Path) -> Option<String>| {
        let v = shared(selected, value).filter(|v| !v.is_empty())?;
        let low = lower(&v);
        others.iter().all(|p| value(p).is_none_or(|o| lower(&o) != low)).then_some(v)
    };
    if let Some(v) = apart(&|p| part(p, Path::extension)) {
        out.push(Row { token: "orig.ext".into(), op: "is", value: v });
    }
    if let Some(v) = apart(&|p| p.parent().and_then(|d| part(d, Path::file_name))) {
        out.push(Row { token: "parent".into(), op: "is", value: v });
    }
    // The longest start all selected names share and no other name has.
    let names: Vec<String> = selected.iter().filter_map(|p| part(p, Path::file_stem)).map(|n| lower(&n)).collect();
    if names.len() == selected.len() {
        let mut prefix: Vec<char> = names[0].chars().collect();
        for n in &names[1..] {
            let same = prefix.iter().zip(n.chars()).take_while(|(a, b)| **a == *b).count();
            prefix.truncate(same);
        }
        let prefix: String = prefix.into_iter().collect();
        let taken = |p: &&Path| part(p, Path::file_name).is_some_and(|n| lower(&n).starts_with(&prefix));
        if prefix.chars().count() >= 2 && !others.iter().any(taken) {
            // As the first file writes it.
            let shown: String =
                part(selected[0], Path::file_name).unwrap_or_default().chars().take(prefix.chars().count()).collect();
            out.push(Row { token: "orig.name".into(), op: "starts", value: shown });
        }
    }
    if let Some(meta) = meta {
        for token in META {
            if let Some(v) = apart(&|p| meta(p, token)) {
                out.push(Row { token: (*token).into(), op: "is", value: v });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    fn run(sel: &[&str], rest: &[&str]) -> Vec<String> {
        let (s, o) = (paths(sel), paths(rest));
        let s: Vec<&Path> = s.iter().map(PathBuf::as_path).collect();
        let o: Vec<&Path> = o.iter().map(PathBuf::as_path).collect();
        likes(&s, &o, None).iter().map(|r| format!("{} {} {}", r.token, r.op, r.value)).collect()
    }

    #[test]
    fn finds_what_sets_the_selection_apart() {
        assert_eq!(run(&["a/IMG_1.cr3", "a/IMG_2.cr3"], &["a/IMG_3.jpg", "a/x.jpg"]), ["orig.ext is cr3"]);
        assert_eq!(run(&["trip/a.jpg", "trip/b.jpg"], &["home/c.jpg"]), ["parent is trip"]);
        assert_eq!(run(&["d/IMG_1.jpg", "d/IMG_2.jpg"], &["d/DSC_3.jpg"]), ["orig.name starts IMG_"]);
    }

    #[test]
    fn offers_nothing_that_would_catch_other_files() {
        // Another file has the extension in other case, and the same start.
        assert!(run(&["d/a1.jpg", "d/a2.jpg"], &["d/A3.JPG"]).is_empty());
        // Nothing in common.
        assert!(run(&["d/x.jpg", "d/y.png"], &["d/z.gif"]).is_empty());
        // Everything selected: nothing to tell apart from.
        assert!(run(&["d/x.jpg"], &[]).is_empty());
    }

    #[test]
    fn uses_file_values_when_given() {
        let (s, o) = (paths(&["d/a.jpg", "d/b.jpg"]), paths(&["d/c.jpg"]));
        let s: Vec<&Path> = s.iter().map(PathBuf::as_path).collect();
        let o: Vec<&Path> = o.iter().map(PathBuf::as_path).collect();
        let meta = |p: &Path, t: &str| {
            (t == "exif.model").then(|| if p.ends_with("c.jpg") { "X100" } else { "EOS R6" }.to_owned())
        };
        let rows = likes(&s, &o, Some(&meta));
        assert_eq!(rows, [Row { token: "exif.model".into(), op: "is", value: "EOS R6".into() }]);
    }
}
