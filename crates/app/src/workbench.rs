//! Workbench state: the example file, its history, pinned files, the random
//! picker and the "stop here" marker, plus the character diff that
//! highlights what a step changed. Plain Rust, tested without a UI.

use std::path::{Path, PathBuf};

use unicode_segmentation::UnicodeSegmentation;

/// Which files the random picker draws from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Pool {
    #[default]
    All,
    Problems,
    Changed,
    Unchanged,
    /// Files in another folder than the current example.
    OtherFolder,
}

impl Pool {
    pub fn index(self) -> i32 {
        match self {
            Pool::All => 0,
            Pool::Problems => 1,
            Pool::Changed => 2,
            Pool::Unchanged => 3,
            Pool::OtherFolder => 4,
        }
    }

    pub fn from_index(i: i32) -> Self {
        match i {
            1 => Pool::Problems,
            2 => Pool::Changed,
            3 => Pool::Unchanged,
            4 => Pool::OtherFolder,
            _ => Pool::All,
        }
    }
}

/// What the picker needs to know about a row of the preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    Unchanged,
    Changed,
    Problem,
}

pub const MAX_PINS: usize = 4;
const MAX_HISTORY: usize = 50;

#[derive(Debug, Default)]
pub struct Workbench {
    pub focus: Option<PathBuf>,
    history: Vec<PathBuf>,
    cursor: usize,
    pub pins: Vec<PathBuf>,
    pub pool: Pool,
    /// Steps after this recipe index are not applied (preview only).
    pub stop_at: Option<usize>,
    /// The files the last search found, for picking one.
    pub hits: Vec<PathBuf>,
    seed: u64,
}

impl Workbench {
    pub fn new() -> Self {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0x9e37_79b9, |d| d.as_nanos() as u64);
        Self::with_seed(seed)
    }

    pub fn with_seed(seed: u64) -> Self {
        Self { seed: seed | 1, ..Default::default() }
    }

    fn next(&mut self) -> u64 {
        // xorshift64*
        let mut x = self.seed;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.seed = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    /// Makes `path` the example, recording it in the history.
    pub fn show(&mut self, path: PathBuf) {
        if self.focus.as_ref() == Some(&path) {
            return;
        }
        self.history.truncate(self.cursor + usize::from(!self.history.is_empty()));
        self.history.push(path.clone());
        if self.history.len() > MAX_HISTORY {
            self.history.remove(0);
        }
        self.cursor = self.history.len() - 1;
        self.focus = Some(path);
    }

    pub fn back(&mut self) -> bool {
        if self.cursor == 0 || self.history.is_empty() {
            return false;
        }
        self.cursor -= 1;
        self.focus = Some(self.history[self.cursor].clone());
        true
    }

    pub fn forward(&mut self) -> bool {
        if self.cursor + 1 >= self.history.len() {
            return false;
        }
        self.cursor += 1;
        self.focus = Some(self.history[self.cursor].clone());
        true
    }

    pub fn can_back(&self) -> bool {
        self.cursor > 0
    }

    pub fn can_forward(&self) -> bool {
        self.cursor + 1 < self.history.len()
    }

    /// A random file from the pool, never the current one unless it is the
    /// only candidate. `rows` are (source, kind) in batch order.
    pub fn pick_random(&mut self, rows: &[(PathBuf, RowKind)]) -> Option<PathBuf> {
        let current_dir = self.focus.as_deref().and_then(Path::parent).map(Path::to_path_buf);
        let candidates: Vec<&PathBuf> = rows
            .iter()
            .filter(|(p, k)| match self.pool {
                Pool::All => true,
                Pool::Problems => *k == RowKind::Problem,
                Pool::Changed => *k == RowKind::Changed,
                Pool::Unchanged => *k == RowKind::Unchanged,
                Pool::OtherFolder => p.parent() != current_dir.as_deref(),
            })
            .map(|(p, _)| p)
            .collect();
        let others: Vec<&PathBuf> = candidates.iter().copied().filter(|p| Some(*p) != self.focus.as_ref()).collect();
        let from = if others.is_empty() { candidates } else { others };
        if from.is_empty() {
            return None;
        }
        let i = (self.next() % from.len() as u64) as usize;
        Some(from[i].clone())
    }

    /// Pins or unpins the example; returns whether it is pinned now.
    pub fn toggle_pin(&mut self, path: &Path) -> bool {
        if let Some(i) = self.pins.iter().position(|p| p == path) {
            self.pins.remove(i);
            return false;
        }
        if self.pins.len() >= MAX_PINS {
            self.pins.remove(0);
        }
        self.pins.push(path.to_path_buf());
        true
    }

    /// Files were renamed: the example, the pins and the history go with them.
    pub fn follow(&mut self, moved: &dyn Fn(&Path) -> PathBuf) {
        for f in self.focus.iter_mut().chain(&mut self.history).chain(&mut self.pins).chain(&mut self.hits) {
            *f = moved(f);
        }
    }

    /// Drops pins (and the example) that are no longer in the batch.
    pub fn prune(&mut self, present: &dyn Fn(&Path) -> bool) {
        self.pins.retain(|p| present(p));
        if self.focus.as_deref().is_some_and(|f| !present(f)) {
            self.focus = None;
        }
    }

    // The stop marker follows the steps it refers to.

    pub fn step_removed(&mut self, i: usize) {
        self.stop_at = match self.stop_at {
            Some(s) if i < s => Some(s - 1),
            Some(s) if i == s => s.checked_sub(1),
            other => other,
        };
    }

    pub fn step_inserted(&mut self, at: usize) {
        if let Some(s) = self.stop_at
            && at <= s
        {
            self.stop_at = Some(s + 1);
        }
    }

    pub fn step_moved(&mut self, from: usize, to: usize) {
        if let Some(s) = self.stop_at {
            let s = if s == from {
                to
            } else if from < s && s <= to {
                s - 1
            } else if to <= s && s < from {
                s + 1
            } else {
                s
            };
            self.stop_at = Some(s);
        }
    }

    pub fn clamp_stop(&mut self, steps: usize) {
        if self.stop_at.is_some_and(|s| s + 1 >= steps) {
            self.stop_at = None;
        }
    }
}

/// Span kinds shared with the template colouring: 0 unchanged, 3 inserted,
/// 4 removed.
pub const SAME: i32 = 0;
pub const INSERTED: i32 = 3;
pub const REMOVED: i32 = 4;

/// The shortest run of characters in the middle of two names that counts as
/// kept. Shorter ones are there by chance and tear one change into pieces.
const SHORTEST_RUN: usize = 3;

/// Changed parts longer than this (both lengths multiplied) are not searched
/// for runs they share.
const SEARCH_LIMIT: usize = 256 * 256;

/// What changed from `before` to `after`, by grapheme. With
/// `show_removed = false` only the new name is returned (insertions marked).
pub fn diff(before: &str, after: &str, show_removed: bool) -> Vec<(String, i32)> {
    let a: Vec<&str> = before.graphemes(true).collect();
    let b: Vec<&str> = after.graphemes(true).collect();
    let (start, end) = shared_ends(&a, &b);
    let mut spans = Vec::new();
    add(&mut spans, SAME, &a[..start]);
    changes(&a[start..a.len() - end], &b[start..b.len() - end], &mut spans);
    add(&mut spans, SAME, &a[a.len() - end..]);
    if show_removed { spans } else { without(spans, REMOVED) }
}

/// The spans that are not of `kind`: one of the two names a diff is about.
pub fn without(spans: Vec<(String, i32)>, kind: i32) -> Vec<(String, i32)> {
    let mut out: Vec<(String, i32)> = Vec::new();
    for (text, k) in spans.into_iter().filter(|(_, k)| *k != kind) {
        match out.last_mut() {
            Some((last, same)) if *same == k => last.push_str(&text),
            _ => out.push((text, k)),
        }
    }
    out
}

fn add(spans: &mut Vec<(String, i32)>, kind: i32, graphemes: &[&str]) {
    if !graphemes.is_empty() {
        spans.push((graphemes.concat(), kind));
    }
}

/// How much of two names is the same at the start and at the end.
fn shared_ends(a: &[&str], b: &[&str]) -> (usize, usize) {
    let start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let end = a.iter().rev().zip(b.iter().rev()).take_while(|(x, y)| x == y).count();
    let (short, long) = if a.len() < b.len() { (a, b) } else { (b, a) };
    if start + end <= short.len() {
        return (start, end);
    }
    // One name is the other with text put in beside text like it ("2 a" and
    // "2026-12-26 2 a"): of the places it can be, take the one where it is
    // whole words.
    let (early, late) = ((short.len() - end, end), (start, short.len() - start));
    let fit = |(start, end): (usize, usize)| gap_at(long, start) + gap_at(long, long.len() - end);
    if fit(late) > fit(early) { late } else { early }
}

/// How clearly a word of `name` starts or ends at `at`.
fn gap_at(name: &[&str], at: usize) -> u8 {
    let kind = |g: &str| g.chars().next().filter(|c| c.is_alphanumeric()).map(char::is_numeric);
    if at == 0 || at == name.len() {
        return 2;
    }
    match (kind(name[at - 1]), kind(name[at])) {
        (Some(before), Some(after)) => u8::from(before != after),
        _ => 2,
    }
}

/// The changes between two parts: around the longest run both have.
fn changes(a: &[&str], b: &[&str], spans: &mut Vec<(String, i32)>) {
    let Some((i, j, len)) = longest_run(a, b) else {
        add(spans, REMOVED, a);
        add(spans, INSERTED, b);
        return;
    };
    changes(&a[..i], &b[..j], spans);
    add(spans, SAME, &a[i..i + len]);
    changes(&a[i + len..], &b[j + len..], spans);
}

/// Where the longest run both parts have is in each, and its length.
fn longest_run(a: &[&str], b: &[&str]) -> Option<(usize, usize, usize)> {
    if a.len() * b.len() > SEARCH_LIMIT {
        return None;
    }
    let mut best = (0, 0, SHORTEST_RUN - 1);
    // The length of the run that ends at the last grapheme of `a` and at each of `b`.
    let mut runs = vec![0; b.len() + 1];
    for (i, x) in a.iter().enumerate() {
        for (j, y) in b.iter().enumerate().rev() {
            runs[j + 1] = if x == y { runs[j] + 1 } else { 0 };
            if runs[j + 1] > best.2 {
                best = (i + 1 - runs[j + 1], j + 1 - runs[j + 1], runs[j + 1]);
            }
        }
    }
    (best.2 >= SHORTEST_RUN).then_some(best)
}

/// Only what changed, for a step card: "+ text" for insertions, "− text"
/// for removals, "old → new" for replacements, at most three edits
/// ("… +2 more" after that). Spaces at the edges of an edit show as ␣.
pub fn change_summary(spans: &[(String, i32)]) -> Vec<(String, i32)> {
    let show = |s: &str| {
        let t = s.trim();
        if t.is_empty() {
            "␣".repeat(s.chars().count().min(3))
        } else {
            let lead = if s.starts_with(' ') { "␣" } else { "" };
            let tail = if s.ends_with(' ') { "␣" } else { "" };
            format!("{lead}{t}{tail}")
        }
    };
    // Consecutive changed spans form one edit: (removed, inserted).
    let mut edits: Vec<(String, String)> = Vec::new();
    let mut open = false;
    for (text, kind) in spans {
        match *kind {
            REMOVED | INSERTED => {
                if !open {
                    edits.push((String::new(), String::new()));
                    open = true;
                }
                let e = edits.last_mut().expect("just pushed");
                if *kind == REMOVED { e.0.push_str(text) } else { e.1.push_str(text) }
            }
            _ => open = false,
        }
    }
    let mut out: Vec<(String, i32)> = Vec::new();
    for (n, (rem, ins)) in edits.iter().enumerate() {
        if n == 3 {
            out.push((format!("  … +{} more", edits.len() - 3), SAME));
            break;
        }
        if n > 0 {
            out.push(("   ".into(), SAME));
        }
        match (rem.is_empty(), ins.is_empty()) {
            (true, false) => {
                out.push(("+ ".into(), SAME));
                out.push((show(ins), INSERTED));
            }
            (false, true) => {
                out.push(("− ".into(), SAME));
                out.push((show(rem), REMOVED));
            }
            _ => {
                out.push((show(rem), REMOVED));
                out.push((" → ".into(), SAME));
                out.push((show(ins), INSERTED));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Vec<(PathBuf, RowKind)> {
        vec![
            ("/a/1.jpg".into(), RowKind::Changed),
            ("/a/2.jpg".into(), RowKind::Problem),
            ("/b/3.jpg".into(), RowKind::Unchanged),
            ("/b/4.jpg".into(), RowKind::Changed),
        ]
    }

    #[test]
    fn random_pick_respects_the_pool_and_avoids_repeats() {
        let mut w = Workbench::with_seed(42);
        w.show("/a/1.jpg".into());
        for _ in 0..50 {
            let p = w.pick_random(&rows()).unwrap();
            assert_ne!(p, PathBuf::from("/a/1.jpg"));
        }
        w.pool = Pool::Problems;
        assert_eq!(w.pick_random(&rows()).unwrap(), PathBuf::from("/a/2.jpg"));
        w.pool = Pool::OtherFolder;
        for _ in 0..20 {
            assert!(w.pick_random(&rows()).unwrap().starts_with("/b"));
        }
        w.pool = Pool::Unchanged;
        w.show("/b/3.jpg".into());
        assert_eq!(w.pick_random(&rows()).unwrap(), PathBuf::from("/b/3.jpg"), "the only candidate");
        assert_eq!(w.pick_random(&[]), None);
    }

    #[test]
    fn history_and_pins() {
        let mut w = Workbench::with_seed(1);
        assert!(!w.back());
        for p in ["/1", "/2", "/3"] {
            w.show(p.into());
        }
        assert!(w.back() && w.back());
        assert_eq!(w.focus.as_deref(), Some(Path::new("/1")));
        assert!(!w.back());
        assert!(w.forward());
        w.show("/4".into());
        assert!(!w.can_forward(), "a new example drops the forward history");
        assert!(w.back());
        assert_eq!(w.focus.as_deref(), Some(Path::new("/2")));

        for p in ["/a", "/b", "/c", "/d", "/e"] {
            assert!(w.toggle_pin(Path::new(p)));
        }
        assert_eq!(w.pins.len(), MAX_PINS);
        assert_eq!(w.pins[0], PathBuf::from("/b"), "the oldest pin goes");
        assert!(!w.toggle_pin(Path::new("/c")));
        w.prune(&|p| p != Path::new("/d"));
        assert_eq!(w.pins, [PathBuf::from("/b"), PathBuf::from("/e")]);
    }

    #[test]
    fn stop_marker_follows_its_step() {
        let mut w = Workbench::with_seed(1);
        w.stop_at = Some(2);
        w.step_inserted(5);
        assert_eq!(w.stop_at, Some(2));
        w.step_inserted(0);
        assert_eq!(w.stop_at, Some(3));
        w.step_removed(0);
        assert_eq!(w.stop_at, Some(2));
        w.step_moved(2, 0);
        assert_eq!(w.stop_at, Some(0));
        w.step_moved(1, 0);
        assert_eq!(w.stop_at, Some(1));
        w.step_removed(1);
        assert_eq!(w.stop_at, Some(0));
        w.step_removed(0);
        assert_eq!(w.stop_at, None);
        w.stop_at = Some(3);
        w.clamp_stop(4);
        assert_eq!(w.stop_at, None, "a stop after the last step means no stop");
    }

    #[test]
    fn change_summary_lists_edits_only() {
        let s =
            |a: &str, b: &str| -> String { change_summary(&diff(a, b, true)).into_iter().map(|(t, _)| t).collect() };
        assert_eq!(s("IMG_0042", "2026-12-05 IMG_0042"), "+ 2026-12-05␣");
        assert_eq!(s("my_file", "my file"), "_ → ␣");
        assert_eq!(s("IMG_0042", "Img_0042"), "MG → mg");
        assert_eq!(s("a [HD]", "a"), "− ␣[HD]");
        assert_eq!(s("same", "same"), "");
        assert_eq!(s("aaa1bbb2ccc3ddd4", "aaaXbbbXcccXdddX"), "1 → X   2 → X   3 → X  … +1 more");
        let kinds: Vec<i32> = change_summary(&diff("x", "x1", true)).into_iter().map(|(_, k)| k).collect();
        assert_eq!(kinds, [SAME, INSERTED]);
    }

    #[test]
    fn a_change_is_one_piece() {
        let s = |a: &str, b: &str| -> String {
            diff(a, b, true)
                .into_iter()
                .map(|(t, kind)| match kind {
                    INSERTED => format!("[+{t}]"),
                    REMOVED => format!("[-{t}]"),
                    _ => t,
                })
                .collect()
        };
        assert_eq!(s("04 lisbon.jpg", "2026-12-26 04 lisbon.jpg"), "[+2026-12-26 ]04 lisbon.jpg");
        assert_eq!(s("2 lisbon.jpg", "2026-12-26 2 lisbon.jpg"), "[+2026-12-26 ]2 lisbon.jpg");
        assert_eq!(s("IMG_0042.jpg", "IMG_0042 2026-12-26.jpg"), "IMG_0042[+ 2026-12-26].jpg");
        assert_eq!(s("x1.jpg", "x1 1.jpg"), "x1[+ 1].jpg");
        assert_eq!(s("IMG_0042.jpg", "Img 0042.jpg"), "I[-MG_][+mg ]0042.jpg");
        assert_eq!(s("holiday photo", "Holiday Photo"), "[-h][+H]oliday [-p][+P]hoto");
        assert_eq!(
            s("beach_party_day [HD].jpg", "Beach party day.jpg"),
            "[-b][+B]each[-_][+ ]party[-_][+ ]day[- [HD]].jpg"
        );
        // Letters that are the same by chance don't break a change up.
        assert_eq!(s("notes", "Rome 001"), "[-notes][+Rome 001]");
        // What a reader sees as one letter stays one.
        assert_eq!(s("cafe\u{301}.txt", "cafe.txt"), "caf[-e\u{301}][+e].txt");
        assert_eq!(s("Москва 1", "Москва 01"), "Москва [+0]1");
        assert_eq!(s("千と千尋.mkv", "映画 千と千尋.mkv"), "[+映画 ]千と千尋.mkv");
        assert_eq!(s("", "a"), "[+a]");
    }

    #[test]
    fn diff_marks_changes() {
        assert_eq!(diff("IMG_0042", "001 IMG_0042", false), [("001 ".into(), INSERTED), ("IMG_0042".into(), SAME)]);
        assert_eq!(
            diff("my_file", "my file", true),
            [("my".into(), SAME), ("_".into(), REMOVED), (" ".into(), INSERTED), ("file".into(), SAME)]
        );
        assert_eq!(
            diff("Track 1", "Track 01", false),
            [("Track ".into(), SAME), ("0".into(), INSERTED), ("1".into(), SAME)]
        );
        assert_eq!(diff("café", "cafés", false), [("café".into(), SAME), ("s".into(), INSERTED)]);
        let long_a = "a".repeat(300);
        let long_b = format!("x{long_a}");
        assert_eq!(diff(&long_a, &long_b, false), [("x".into(), INSERTED), (long_a.clone(), SAME)]);
        assert_eq!(diff("same", "same", true), [("same".into(), SAME)]);
    }
}
