//! Writes a recipe back into the text it was loaded from.

use std::cmp::Reverse;

use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, TableLike, Value};

use super::{Recipe, RecipeError, parse};

/// Writes `recipe` into `original` (the file's current text). Only values
/// that differ from what `original` already says are touched, so comments,
/// formatting, defaults left out by hand and keys unknown to this version
/// all survive. Steps, counters, parameters and lookup tables are recognised
/// by their content, so they keep their own text when they move. A setting
/// with its default value is only written where `original` has a line for it.
pub fn save(original: &str, recipe: &Recipe) -> Result<String, RecipeError> {
    let mut new = to_doc(recipe)?;
    if original.trim().is_empty() {
        return Ok(new.to_string());
    }
    unplace(new.as_table_mut());
    let mut doc: DocumentMut = original.parse().map_err(invalid)?;
    let mut old = to_doc(&parse(original)?.recipe)?;
    // Every recipe has these, written or not. With nothing to say they still
    // hold the place of unknown settings in the file.
    const ALWAYS: [&str; 2] = ["filter", "order"];
    for key in ALWAYS {
        for d in [&mut new, &mut old] {
            d.entry(key).or_insert_with(toml_edit::table);
        }
    }
    merge_table(doc.as_table_mut(), new.as_table(), old.as_table());
    for key in ALWAYS {
        let is_empty = |d: &DocumentMut| d.get(key).and_then(Item::as_table_like).is_some_and(|t| t.is_empty());
        if is_empty(&doc) && !is_empty(&old) {
            doc.remove(key);
        }
    }
    Ok(doc.to_string())
}

fn invalid(e: impl std::fmt::Display) -> RecipeError {
    RecipeError::Invalid(e.to_string())
}

/// The recipe as a document, without the settings that have their default value.
fn to_doc(recipe: &Recipe) -> Result<DocumentMut, RecipeError> {
    let mut doc: DocumentMut = toml::to_string(recipe).map_err(invalid)?.parse().map_err(invalid)?;
    let all = toml::Table::try_from(recipe).map_err(invalid)?;
    for (key, value) in &all {
        // Entries of a list don't depend on each other: each is loaded alone.
        let alone = |value| {
            let mut t = toml::Table::try_from(Recipe::new("")).ok()?;
            t.insert(key.clone(), value);
            reload(t)
        };
        match (doc.get_mut(key), value) {
            (Some(Item::Table(t)), toml::Value::Table(v)) => drop_defaults(t, v, |v| alone(v.into())),
            (Some(Item::ArrayOfTables(ts)), toml::Value::Array(vs)) => {
                for (t, v) in ts.iter_mut().zip(vs.iter().filter_map(toml::Value::as_table)) {
                    drop_defaults(t, v, |v| alone(vec![v].into()));
                }
            }
            _ => {}
        }
    }
    drop_defaults(doc.as_table_mut(), &all, reload);
    Ok(doc)
}

/// Everything a recipe says once its defaults are filled in.
fn reload(t: toml::Table) -> Option<toml::Table> {
    toml::Table::try_from(t.try_into::<Recipe>().ok()?).ok()
}

/// Removes each setting of `table` that `load` fills in with the same value.
/// `values` is what the table says.
fn drop_defaults(table: &mut Table, values: &toml::Table, load: impl Fn(toml::Table) -> Option<toml::Table>) {
    let Some(full) = load(values.clone()) else { return };
    for key in values.keys() {
        let mut rest = values.clone();
        rest.remove(key);
        if load(rest).as_ref() == Some(&full) {
            table.remove(key);
        }
    }
}

/// The content of an item, including tables nested in it.
fn content(item: &Item) -> String {
    item.clone().into_value().map(|v| v.to_string().trim().to_owned()).unwrap_or_default()
}

/// Applies the difference between `old` and `new` to `dst`.
fn merge_table(dst: &mut dyn TableLike, new: &Table, old: &Table) {
    for (key, item) in new {
        let old_item = old.get(key);
        if old_item.is_some_and(|o| content(o) == content(item)) {
            continue;
        }
        match (dst.get_mut(key), item, old_item) {
            (Some(Item::Table(d)), Item::Table(n), Some(Item::Table(o))) => merge_table(d, n, o),
            (Some(Item::Value(Value::InlineTable(d))), Item::Table(n), Some(Item::Table(o))) => merge_table(d, n, o),
            (Some(d), _, Some(Item::ArrayOfTables(o))) => {
                // `step = [{ … }]` becomes `[[step]]`.
                let mut entries = std::mem::take(d).into_array_of_tables().unwrap_or_default();
                let new: Vec<&Table> = item.as_array_of_tables().into_iter().flatten().collect();
                merge_entries(key, &mut entries, &new, &o.iter().collect::<Vec<_>>());
                *d = Item::ArrayOfTables(entries);
            }
            (Some(Item::Value(d)), _, _) if !item.is_array_of_tables() => {
                if let Ok(mut value) = item.clone().into_value() {
                    *value.decor_mut() = d.decor().clone();
                    *d = value;
                }
            }
            _ => {
                dst.insert(key, item.clone());
            }
        }
    }
    // Settings that are gone or have their default value again.
    for (key, _) in old {
        if !new.contains_key(key) {
            dst.remove(key);
        }
    }
}

/// Rebuilds the list `key` in the order of `new`: an entry that was in the
/// file keeps its text, with its changes merged in.
fn merge_entries(key: &str, dst: &mut ArrayOfTables, new: &[&Table], old: &[&Table]) {
    let place = dst.iter().filter_map(Table::position).min();
    let mut texts: Vec<Option<Table>> = std::mem::take(dst).into_iter().map(Some).collect();
    for (n, from) in new.iter().zip(pair(key, new, old)) {
        let kept = from.and_then(|i| Some((texts[i].take()?, old[i])));
        let mut table = match kept {
            Some((mut text, o)) => {
                merge_table(&mut text, n, o);
                text
            }
            None => (*n).clone(),
        };
        unplace(&mut table);
        table.set_position(place);
        dst.push(table);
    }
}

/// For each entry of `new`, the entry of `old` it came from. Equal entries
/// belong together first, then those with the same type, id or name (the
/// most similar one), then those at the same index. A step never comes from
/// a step of another type: the same key can have another default there.
fn pair(key: &str, new: &[&Table], old: &[&Table]) -> Vec<Option<usize>> {
    let fields = |tables: &[&Table]| -> Vec<Vec<(String, String)>> {
        tables.iter().map(|t| t.iter().map(|(k, v)| (k.to_owned(), content(v))).collect()).collect()
    };
    let (new, old) = (fields(new), fields(old));
    let identity = match key {
        "step" => "type",
        "param" => "id",
        _ => "name",
    };
    let id = |t: &[(String, String)]| t.iter().find(|(k, _)| k == identity).map(|(_, v)| v.clone());
    let mut from: Vec<Option<usize>> = vec![None; new.len()];
    let mut free: Vec<usize> = (0..old.len()).collect();
    let mut claim = |pick: &dyn Fn(usize, &[usize]) -> Option<usize>| {
        for (n, slot) in from.iter_mut().enumerate().filter(|(_, slot)| slot.is_none()) {
            *slot = pick(n, &free);
            free.retain(|o| Some(*o) != *slot);
        }
    };
    claim(&|n, free| free.iter().copied().find(|&o| old[o] == new[n]));
    claim(&|n, free| {
        let alike = |o: usize| old[o].iter().filter(|f| new[n].contains(f)).count();
        free.iter().copied().filter(|&o| id(&old[o]) == id(&new[n])).max_by_key(|&o| (alike(o), Reverse(o)))
    });
    if key != "step" {
        claim(&|n, free| free.iter().copied().find(|&o| o == n));
    }
    from
}

/// Clears the document positions of a table and those nested in it, so they
/// are written right after the table that holds them.
fn unplace(table: &mut Table) {
    table.set_position(None);
    for (_, item) in table.iter_mut() {
        match item {
            Item::Table(t) => unplace(t),
            Item::ArrayOfTables(a) => a.iter_mut().for_each(unplace),
            Item::Value(_) | Item::None => {}
        }
    }
}
