//! `edict tokens`: the values of one file.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use clap::Args;
use edict_engine::fs::RealFs;
use edict_engine::metadata::Family;
use edict_engine::steps::Batch;
use edict_engine::tokens::{TOKENS, TokenInfo};
use edict_engine::value::Value;
use edict_engine::{Item, ItemKind};
use serde::Serialize;

use crate::Format;
use crate::output::{plain, show};

#[derive(Args)]
pub struct TokensArgs {
    file: PathBuf,
    /// Also list the values the file doesn't have
    #[arg(long)]
    all: bool,
    /// Also work out the checksums, which reads the whole file
    #[arg(long)]
    hash: bool,
    #[arg(long, value_enum, default_value_t = Format::Table)]
    format: Format,
}

/// The object `--format json` prints. A change that breaks readers raises
/// `version`.
#[derive(Serialize)]
struct TokensJson<'a> {
    version: u32,
    #[serde(with = "edict_engine::pathenc")]
    path: PathBuf,
    values: BTreeMap<&'a str, serde_json::Value>,
}

pub fn run(args: &TokensArgs) -> Result<u8> {
    let path = &args.file;
    let abs = std::path::absolute(path)?;
    let meta = std::fs::symlink_metadata(&abs).with_context(|| format!("cannot read {}", show(path)))?;
    let kind = if meta.is_dir() { ItemKind::Dir } else { ItemKind::File };
    let root = abs.parent().map(Path::to_path_buf).unwrap_or_else(|| abs.clone());
    let item = Item::new(abs, root, kind);
    let fs: Arc<RealFs> = Arc::new(RealFs);
    let batch = Batch { meta: Some(Arc::new(edict_meta::MetaCache::new(fs.clone()))), fs, ..Default::default() };
    let tokens = batch.tokens(&item);
    let tz = jiff::tz::TimeZone::system();
    let values: Vec<(&TokenInfo, Value)> = TOKENS
        .iter()
        .filter(|t| args.hash || !matches!(t.family, Family::Hash(_)))
        .map(|t| (t, tokens.resolve(t.name, None, &tz)))
        .filter(|(_, v)| args.all || !v.is_missing())
        .collect();
    match args.format {
        Format::Table => table(&values),
        Format::Json => {
            let values = values.iter().map(|(t, v)| (t.name, json(v))).collect();
            out!("{}", serde_json::to_string_pretty(&TokensJson { version: 1, path: path.clone(), values })?);
        }
    }
    if let Some(problem) = tokens.read_problem() {
        anyhow::bail!("cannot read {}: {problem}", show(path));
    }
    if args.format == Format::Table && !(args.all && args.hash) {
        err!("note: --all also lists the values this file doesn't have, --hash the checksums");
    }
    Ok(0)
}

fn table(values: &[(&TokenInfo, Value)]) {
    let width = values.iter().map(|(t, _)| t.name.len()).max().unwrap_or(0);
    let mut family = None;
    for (t, v) in values {
        let title = t.family.title();
        if family != Some(title) {
            out!("{}{title}", if family.is_some() { "\n" } else { "" });
            family = Some(title);
        }
        let shown = match v {
            Value::Missing => "(missing)".to_owned(),
            Value::DateTime(z) => z.strftime("%Y-%m-%d %H:%M:%S %Z").to_string(),
            other => other.to_string(),
        };
        out!("{:<width$}  {}", t.name, plain(&shown));
    }
}

fn json(v: &Value) -> serde_json::Value {
    match v {
        Value::Str(s) => s.as_str().into(),
        Value::Int(n) => (*n).into(),
        Value::Float(f) => (*f).into(),
        Value::DateTime(z) => z.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string().into(),
        Value::Missing => serde_json::Value::Null,
    }
}
