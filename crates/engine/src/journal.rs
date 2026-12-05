//! Run journal: one JSON-lines file per run.
//!
//! Layout: header, the complete op list, `ready` (fsynced before the first
//! filesystem change), then progress markers, then `end`. Progress markers are
//! informational; recovery verifies the filesystem itself.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::fs::Identity;
use crate::plan::Op;

/// 2: per-op `started` / `applied` lines for copies and transfers.
pub const FORMAT: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunKind {
    Run,
    Undo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndStatus {
    /// Every op ran (none skipped).
    Complete,
    /// Stopped or skipped ops: some changes are applied, some not.
    Partial,
    /// Everything that ran was reverted.
    RolledBack,
    /// The op list was never completed, so nothing ran.
    Abandoned,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Header {
    pub format: u32,
    pub run_id: String,
    pub kind: RunKind,
    pub created: jiff::Timestamp,
    #[serde(default)]
    pub undo_of: Option<String>,
    #[serde(default)]
    pub recipe: Option<serde_json::Value>,
    #[serde(default)]
    pub params: BTreeMap<String, String>,
    pub op_count: usize,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Line {
    Header(Header),
    Op {
        i: usize,
        op: Op,
    },
    Ready,
    Done {
        upto: usize,
    },
    /// About to create the temp file of a copy or transfer.
    Started {
        i: usize,
    },
    /// A copy or transfer created `created` at its target.
    Applied {
        i: usize,
        created: Identity,
    },
    Skip {
        i: usize,
        error: String,
    },
    Revert {
        i: usize,
    },
    Rollback,
    End {
        status: EndStatus,
    },
}

pub struct Writer {
    out: BufWriter<File>,
    path: PathBuf,
}

impl Writer {
    /// Creates the journal and makes header + op list durable.
    pub fn create(path: &Path, header: &Header, ops: &[Op]) -> io::Result<Self> {
        let file = OpenOptions::new().write(true).create_new(true).open(path)?;
        let mut w = Self { out: BufWriter::new(file), path: path.to_path_buf() };
        w.line(&Line::Header(header.clone()))?;
        for (i, op) in ops.iter().enumerate() {
            w.line(&Line::Op { i, op: op.clone() })?;
        }
        w.line(&Line::Ready)?;
        w.sync()?;
        sync_parent(path);
        Ok(w)
    }

    /// Reopens an existing journal for appending (resume / rollback after a crash).
    pub fn append(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new().append(true).open(path)?;
        Ok(Self { out: BufWriter::new(file), path: path.to_path_buf() })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn line(&mut self, line: &Line) -> io::Result<()> {
        serde_json::to_writer(&mut self.out, line)?;
        self.out.write_all(b"\n")
    }

    fn sync(&mut self) -> io::Result<()> {
        self.out.flush()?;
        self.out.get_ref().sync_data()
    }

    pub fn done(&mut self, upto: usize) -> io::Result<()> {
        self.line(&Line::Done { upto })?;
        self.out.flush()
    }

    pub fn started(&mut self, i: usize) -> io::Result<()> {
        self.line(&Line::Started { i })?;
        self.sync()
    }

    pub fn applied(&mut self, i: usize, created: &Identity) -> io::Result<()> {
        self.line(&Line::Applied { i, created: created.clone() })?;
        self.sync()
    }

    pub fn skip(&mut self, i: usize, error: &str) -> io::Result<()> {
        self.line(&Line::Skip { i, error: error.to_owned() })?;
        self.sync()
    }

    pub fn revert(&mut self, i: usize) -> io::Result<()> {
        self.line(&Line::Revert { i })?;
        self.out.flush()
    }

    pub fn rollback(&mut self) -> io::Result<()> {
        self.line(&Line::Rollback)?;
        self.sync()
    }

    pub fn end(&mut self, status: EndStatus) -> io::Result<()> {
        self.line(&Line::End { status })?;
        self.sync()
    }
}

#[cfg(unix)]
fn sync_parent(path: &Path) {
    if let Some(parent) = path.parent()
        && let Ok(dir) = File::open(parent)
    {
        let _ = dir.sync_all();
    }
}

#[cfg(not(unix))]
fn sync_parent(_path: &Path) {}

/// A journal as read back from disk.
#[derive(Debug, Clone)]
pub struct Journal {
    pub path: PathBuf,
    pub header: Header,
    pub ops: Vec<Op>,
    /// Op list complete and synced: execution may have started.
    pub ready: bool,
    pub done_upto: usize,
    pub skipped: BTreeSet<usize>,
    pub reverted: BTreeSet<usize>,
    pub rolled_back: bool,
    pub end: Option<EndStatus>,
    /// Copies and transfers that began creating their temp file.
    pub started: BTreeSet<usize>,
    /// What copies and transfers created.
    pub results: BTreeMap<usize, Identity>,
}

impl Journal {
    pub fn read(path: &Path) -> io::Result<Self> {
        let reader = BufReader::new(File::open(path)?);
        let mut header = None;
        let mut j = Journal {
            path: path.to_path_buf(),
            header: Header {
                format: FORMAT,
                run_id: String::new(),
                kind: RunKind::Run,
                created: jiff::Timestamp::UNIX_EPOCH,
                undo_of: None,
                recipe: None,
                params: BTreeMap::new(),
                op_count: 0,
            },
            ops: Vec::new(),
            ready: false,
            done_upto: 0,
            skipped: BTreeSet::new(),
            reverted: BTreeSet::new(),
            rolled_back: false,
            end: None,
            started: BTreeSet::new(),
            results: BTreeMap::new(),
        };
        for line in reader.lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            // A torn last line (crash mid-write) is ignored.
            let Ok(parsed) = serde_json::from_str::<Line>(&line) else { break };
            match parsed {
                Line::Header(h) => {
                    if h.format > FORMAT {
                        return Err(io::Error::new(io::ErrorKind::InvalidData, "journal written by a newer version"));
                    }
                    header = Some(h);
                }
                Line::Op { op, .. } => j.ops.push(op),
                Line::Ready => j.ready = true,
                Line::Done { upto } => j.done_upto = j.done_upto.max(upto),
                Line::Started { i } => {
                    j.started.insert(i);
                }
                Line::Applied { i, created } => {
                    j.results.insert(i, created);
                }
                Line::Skip { i, .. } => {
                    j.skipped.insert(i);
                }
                Line::Revert { i } => {
                    j.reverted.insert(i);
                }
                Line::Rollback => j.rolled_back = true,
                Line::End { status } => j.end = Some(status),
            }
        }
        j.header = header.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "journal has no header"))?;
        if j.ready && j.ops.len() != j.header.op_count {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "journal op list is incomplete"));
        }
        Ok(j)
    }

    /// Indices of ops that were applied and are still in effect, for a
    /// journal that ended normally.
    pub fn applied(&self) -> Vec<usize> {
        if self.end == Some(EndStatus::RolledBack) || self.end == Some(EndStatus::Abandoned) {
            return Vec::new();
        }
        (0..self.done_upto.min(self.ops.len()))
            .filter(|i| !self.skipped.contains(i) && !self.reverted.contains(i))
            .filter(|&i| !self.ops[i].creates() || self.results.contains_key(&i))
            .collect()
    }

    /// Files renamed, moved, copied or removed by the run.
    pub fn rename_count(&self) -> usize {
        self.ops.iter().filter(|o| !matches!(o, Op::Mkdir { .. } | Op::Rmdir { .. })).count()
    }
}
