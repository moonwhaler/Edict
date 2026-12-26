//! Rename by example: from one file's current name, what is known about the
//! file, and the name the user wants for it, work out recipes that produce
//! that name. Every proposal is a guess until it is checked against the
//! file (the caller does that by running it); this module only reads text.
//!
//! A wanted name is read as a row of pieces: text typed as it is, the
//! current name or a part of it, a date or value of the file, and numbers.
//! The current name is taken apart in several ways (at its numbers, at
//! separators like " - ", at every word), and each may explain the wanted one.
//! A number can mean three things (the number already in the name, a
//! running count, or just those digits), so every reading is proposed, the
//! likeliest first; the caller shows what each does to the other files.

use edict_engine::recipe::Recipe;

mod build;
mod layout;
mod reading;

use build::{as_steps, as_template, growths, quoted, step};
use layout::{Layout, Split, has_id};
use reading::{Mode, Part, Seg, decide, missed, readings, respace, segments};

/// What is known about the example file. Texts are in composed form
/// ([`edict_engine::text::nfc`]), like the wanted name: an accent matches
/// however the disk spells it.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    /// Current name without extension, and the extension.
    pub stem: String,
    pub ext: String,
    /// The file's place in the list, counted from 0.
    pub index: usize,
    /// The names of other files, without extension.
    pub siblings: Vec<String>,
    /// Values the file has: (token, text), e.g. ("audio.artist", "Miles Davis").
    pub values: Vec<(String, String)>,
    /// The file's dates in every format tried: (token, format, text).
    pub dates: Vec<(String, String, String)>,
}

/// How a proposal is built: as steps a beginner can read, or as one template.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Steps,
    Template,
    /// Like the template, but all digits are kept as typed.
    FixedNumbers,
}

/// What a number or a date of the wanted name became: the text typed, how it
/// is read ("name", "count" or "fixed"; "date" or "time" for one in the
/// current name), and the count's start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub text: String,
    pub kind: &'static str,
    pub start: i64,
}

#[derive(Debug, Clone)]
pub struct Proposal {
    pub shape: Shape,
    /// The steps and, when numbers count, the counters.
    pub recipe: Recipe,
    pub notes: Vec<Note>,
    /// Words typed that stand in the current name but are the same for every
    /// file here.
    pub missed: usize,
}

/// Splits a wanted name into its stem and the extension typed with it: the
/// file's own (in any case), or another one it changes to. None for a file
/// without one, and when the typed name ends without an extension.
fn split<'a>(wanted: &'a str, ext: &str) -> (&'a str, Option<&'a str>) {
    if ext.is_empty() {
        return (wanted, None);
    }
    let own = wanted.len().checked_sub(ext.len() + 1).and_then(|at| wanted.split_at_checked(at));
    if let Some((stem, end)) = own
        && !stem.is_empty()
        && end.strip_prefix('.').is_some_and(|e| e.eq_ignore_ascii_case(ext))
    {
        return (stem, Some(&end[1..]));
    }
    match wanted.rsplit_once('.') {
        Some((stem, e)) if !stem.is_empty() && looks_like_extension(e) => (stem, Some(e)),
        _ => (wanted, None),
    }
}

/// "jpeg", "MP3" and "7z" do; the ends of "v1.5" and "Mr.Smith" don't.
fn looks_like_extension(e: &str) -> bool {
    let letters = || e.chars().filter(|c| c.is_alphabetic());
    e.len() <= 5
        && e.chars().all(char::is_alphanumeric)
        && letters().next().is_some()
        && (letters().all(char::is_lowercase) || letters().all(char::is_uppercase))
}

/// The whole name meant by `typed`: without an extension, the file keeps its own.
pub fn full_name(typed: &str, ext: &str) -> String {
    let typed = typed.trim();
    if typed.is_empty() || ext.is_empty() || split(typed, ext).1.is_some() {
        typed.to_owned()
    } else {
        format!("{typed}.{ext}")
    }
}

/// The wanted name, as one way to take the current name apart explains it.
struct Way {
    layout: Layout,
    segs: Vec<Seg>,
}

/// The ways to match the typed name against the current one that differ,
/// likeliest first.
fn ways(facts: &Facts, wanted: &str) -> Vec<Way> {
    // A number at the start of a name is one of its own only where most
    // names have it.
    let numbered = facts.siblings.iter().filter(|s| s.starts_with(|c: char| c.is_ascii_digit())).count() * 2
        >= facts.siblings.len();
    let layout = |split| {
        let mut layout = Layout::new(&facts.stem, split, numbered);
        layout.learn(&facts.siblings.iter().map(|s| Layout::new(s, split, numbered)).collect::<Vec<_>>());
        layout
    };
    let runs = layout(Split::Runs);
    let mut ways: Vec<Way> = Vec::new();
    for mode in [Mode::Loose, Mode::Strict, Mode::Base] {
        let segs = segments(facts, wanted, &runs, mode);
        if ways.iter().all(|w| w.segs != segs) {
            ways.push(Way { layout: runs.clone(), segs });
        }
        // The current name stands in the typed one, whole and apart from
        // any number: there is nothing to read another way.
        let first = &ways[0].segs;
        let kept = first
            .iter()
            .enumerate()
            .any(|(i, s)| matches!(s, Seg::Is(Part::Stem(_))) && !matches!(first.get(i + 1), Some(Seg::Number { .. })));
        if kept {
            return ways;
        }
    }
    // The finer ones only add something where they find a piece of the
    // current name.
    let finer = |split| {
        let layout = layout(split);
        let segs = segments(facts, wanted, &layout, Mode::Strict);
        segs.iter().any(Seg::takes_from_name).then_some(Way { layout, segs })
    };
    if let Some(fields) = finer(Split::Fields) {
        let at = if fields.layout.has_anchor() { 0 } else { ways.len() };
        ways.insert(at, fields);
    }
    if !has_id(&facts.stem) {
        ways.extend(finer(Split::Words));
    }
    ways
}

/// Recipes that could turn the example file's name into `wanted`, likeliest
/// first: guided steps where the name allows them, then one template per
/// reading of the numbers in it.
pub fn propose(facts: &Facts, wanted: &str) -> Vec<Proposal> {
    let wanted = wanted.trim();
    let current = if facts.ext.is_empty() { facts.stem.clone() } else { format!("{}.{}", facts.stem, facts.ext) };
    if wanted.is_empty() || wanted == current {
        return Vec::new();
    }
    let (stem, ext) = split(wanted, &facts.ext);
    // A changed extension is a step of its own, after the name.
    let ext_step = match ext {
        Some(e) if e != facts.ext && e.eq_ignore_ascii_case(&facts.ext) => {
            let case = if e.chars().any(char::is_uppercase) { "upper" } else { "lower" };
            step(&format!("type = \"extension\"\ncase = \"{case}\""))
        }
        Some(e) if !e.eq_ignore_ascii_case(&facts.ext) => step(&format!("type = \"extension\"\nset = {}", quoted(e))),
        _ => None,
    };
    let finish = |mut recipe: Recipe| {
        recipe.steps.extend(ext_step.clone());
        recipe
    };
    let mut out = Vec::new();
    if stem == facts.stem {
        // Only the extension changes.
        if let Some(e) = ext_step.clone() {
            let mut recipe = Recipe::new("x");
            recipe.steps = vec![e];
            out.push(Proposal { shape: Shape::Steps, recipe, notes: Vec::new(), missed: 0 });
        }
        return out;
    }
    // The readings of the different ways take turns, so that the likeliest
    // of each come early.
    let ways = ways(facts, stem);
    let per_way: Vec<Vec<Vec<usize>>> = ways.iter().map(|w| readings(&w.segs)).collect();
    let longest = per_way.iter().map(Vec::len).max().unwrap_or(0);
    let turns = (0..longest).flat_map(|i| (0..ways.len()).map(move |w| (w, i)));
    let respace = respace(&facts.stem, stem);
    let mut stepped = false;
    for (way, i) in turns {
        let Some(reading) = per_way[way].get(i) else { continue };
        let Way { layout, segs } = &ways[way];
        let (parts, notes) = decide(segs, reading, facts.index);
        let missed = missed(&facts.stem, &parts);
        // Guided steps for the likeliest reading that allows them.
        if !stepped && let Some(steps) = as_steps(facts.index, &parts) {
            stepped = true;
            let mut recipe = Recipe::new("x");
            recipe.steps = steps;
            out.push(Proposal { shape: Shape::Steps, recipe: finish(recipe), notes: notes.clone(), missed });
        }
        let kinds = || notes.iter().map(|n| n.kind);
        let fixed = kinds().any(|k| k == "fixed") && !kinds().any(|k| matches!(k, "name" | "count"));
        let shape = if fixed { Shape::FixedNumbers } else { Shape::Template };
        for grow in growths(layout, &parts) {
            if let Some(recipe) = as_template(facts.index, layout, &parts, grow, respace) {
                out.push(Proposal { shape, recipe: finish(recipe), notes: notes.clone(), missed });
            }
        }
    }
    out.sort_by_key(|p| p.missed);
    out
}

#[cfg(test)]
mod tests;
