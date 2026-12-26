//! Run journal: one JSON-lines file per run.
//!
//! Layout: header, the complete op list, `ready` (fsynced before the first
//! filesystem change), then progress markers, then `end`. Progress markers are
//! informational; recovery verifies the filesystem itself.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::fs::{Fs, Identity, RealFs};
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
    /// Stopped or skipped ops: not every change is applied, maybe none.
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
    /// Files renamed, moved, copied or removed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renames: Option<usize>,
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
    /// A copy or transfer is in place at its target.
    Applied {
        i: usize,
        #[serde(flatten)]
        copied: Copied,
    },
    Skip {
        i: usize,
        error: String,
    },
    Revert {
        i: usize,
        /// The file that taking back a move to another drive or a deleted copy
        /// made: a new one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        restored: Option<Identity>,
    },
    Rollback,
    End {
        status: EndStatus,
    },
}

/// A finished copy step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Copied {
    /// The new file at the target.
    pub created: Identity,
    /// The original when the copy began.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Identity>,
}

pub struct Writer {
    out: BufWriter<File>,
    path: PathBuf,
    /// Skipped ops are written but may not be on disk.
    skips_unsynced: bool,
}

impl Writer {
    /// Creates the journal and makes header + op list durable. On failure no
    /// file is left behind.
    pub fn create(path: &Path, header: &Header, ops: &[Op]) -> io::Result<Self> {
        let file = OpenOptions::new().write(true).create_new(true).open(path)?;
        let mut w = Self { out: BufWriter::new(file), path: path.to_path_buf(), skips_unsynced: false };
        if let Err(e) = w.write_ops(header, ops) {
            drop(w);
            let _ = std::fs::remove_file(path);
            return Err(e);
        }
        if let Some(dir) = path.parent() {
            let _ = RealFs.sync_dir(dir);
        }
        Ok(w)
    }

    fn write_ops(&mut self, header: &Header, ops: &[Op]) -> io::Result<()> {
        self.line(&Line::Header(header.clone()))?;
        for (i, op) in ops.iter().enumerate() {
            self.line(&Line::Op { i, op: op.clone() })?;
        }
        self.line(&Line::Ready)?;
        self.sync()
    }

    /// Reopens a journal for appending (resume / rollback after a crash).
    /// A torn tail is cut off first, so new lines stay readable.
    pub fn append(journal: &Journal) -> io::Result<Self> {
        // Windows only lets a file opened for writing, not for appending, shrink.
        let mut file = OpenOptions::new().write(true).open(&journal.path)?;
        file.set_len(journal.valid_len)?;
        file.seek(SeekFrom::End(0))?;
        Ok(Self { out: BufWriter::new(file), path: journal.path.clone(), skips_unsynced: false })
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
        self.skips_unsynced = false;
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

    pub fn applied(&mut self, i: usize, copied: &Copied) -> io::Result<()> {
        self.line(&Line::Applied { i, copied: copied.clone() })?;
        self.sync()
    }

    /// Not on disk before the next sync: a series of skipped ops needs only
    /// one ([`Writer::sync_skips`]).
    pub fn skip(&mut self, i: usize, error: &str) -> io::Result<()> {
        self.line(&Line::Skip { i, error: error.to_owned() })?;
        self.skips_unsynced = true;
        self.out.flush()
    }

    pub fn sync_skips(&mut self) -> io::Result<()> {
        if self.skips_unsynced { self.sync() } else { Ok(()) }
    }

    pub fn revert(&mut self, i: usize, restored: Option<Identity>) -> io::Result<()> {
        self.line(&Line::Revert { i, restored })?;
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

fn unreadable(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

fn check_format(header: &Header) -> io::Result<()> {
    if header.format > FORMAT { Err(unreadable("journal written by a newer version")) } else { Ok(()) }
}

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
    /// Reverted moves to another drive and deletions of copies, with the file
    /// each brought back.
    pub restored: BTreeMap<usize, Identity>,
    pub rolled_back: bool,
    pub end: Option<EndStatus>,
    /// Copies and transfers that began creating their temp file.
    pub started: BTreeSet<usize>,
    /// Copies and transfers whose new file is in place.
    pub results: BTreeMap<usize, Copied>,
    /// Bytes up to the end of the last intact line.
    valid_len: u64,
}

impl Journal {
    pub fn read(path: &Path) -> io::Result<Self> {
        let mut reader = BufReader::new(File::open(path)?);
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
                renames: None,
            },
            ops: Vec::new(),
            ready: false,
            done_upto: 0,
            skipped: BTreeSet::new(),
            reverted: BTreeSet::new(),
            restored: BTreeMap::new(),
            rolled_back: false,
            end: None,
            started: BTreeSet::new(),
            results: BTreeMap::new(),
            valid_len: 0,
        };
        let mut line = Vec::new();
        loop {
            line.clear();
            let len = reader.read_until(b'\n', &mut line)?;
            // A torn last line (crash mid-write) is ignored.
            if !line.ends_with(b"\n") {
                break;
            }
            let Ok(parsed) = serde_json::from_slice::<Line>(&line) else { break };
            j.valid_len += len as u64;
            match parsed {
                Line::Header(h) => {
                    check_format(&h)?;
                    header = Some(h);
                }
                Line::Op { op, .. } => j.ops.push(op),
                Line::Ready => j.ready = true,
                Line::Done { upto } => j.done_upto = j.done_upto.max(upto),
                Line::Started { i } => {
                    j.started.insert(i);
                }
                Line::Applied { i, copied } => {
                    j.results.insert(i, copied);
                }
                Line::Skip { i, .. } => {
                    j.skipped.insert(i);
                }
                Line::Revert { i, restored } => {
                    j.reverted.insert(i);
                    j.restored.extend(restored.map(|file| (i, file)));
                }
                Line::Rollback => j.rolled_back = true,
                Line::End { status } => j.end = Some(status),
            }
        }
        j.header = header.ok_or_else(|| unreadable("journal has no header"))?;
        if j.ready && j.ops.len() != j.header.op_count {
            return Err(unreadable("journal op list is incomplete"));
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
}

/// Whether `op` renames, moves, copies or removes a file or folder that was
/// there before.
pub(crate) fn changes_a_file(op: &Op) -> bool {
    !matches!(op, Op::Mkdir { .. } | Op::Rmdir { .. })
}

/// Files that `ops` rename, move, copy or remove.
pub fn rename_count(ops: &[Op]) -> usize {
    ops.iter().filter(|o| changes_a_file(o)).count()
}

/// Whether a journal has ops that make new files or delete copies, found
/// without parsing it. Quotes inside names are escaped, so no name can look
/// like a key.
pub(crate) fn has_copies(path: &Path) -> io::Result<bool> {
    let text = std::fs::read_to_string(path)?;
    Ok(text.contains("\"temp\":") || text.contains("\"op\":\"uncopy\""))
}

/// How a run began and ended, read without its op list.
#[derive(Debug, Clone)]
pub struct Info {
    pub path: PathBuf,
    pub header: Header,
    /// `None` for a run that was interrupted or never started.
    pub end: Option<EndStatus>,
    done_upto: usize,
}

impl Info {
    /// Reads the first line and the last two (`done` and `end`).
    pub fn read(path: &Path) -> io::Result<Self> {
        const TAIL: u64 = 512;
        let mut reader = BufReader::new(File::open(path)?);
        let mut first = Vec::new();
        reader.read_until(b'\n', &mut first)?;
        let Ok(Line::Header(header)) = serde_json::from_slice(&first) else {
            return Err(unreadable("journal has no header"));
        };
        check_format(&header)?;
        let len = reader.get_ref().metadata()?.len();
        reader.seek(SeekFrom::Start(len.saturating_sub(TAIL)))?;
        let mut tail = Vec::new();
        reader.read_to_end(&mut tail)?;
        let mut last = tail.split(|b| *b == b'\n').rev().filter(|l| !l.is_empty()).map(serde_json::from_slice::<Line>);
        let (end, done_upto) = match (last.next(), last.next()) {
            // A torn last line: the end did not reach the disk.
            _ if !tail.ends_with(b"\n") => (None, 0),
            (Some(Ok(Line::End { status })), Some(Ok(Line::Done { upto }))) => (Some(status), upto),
            (Some(Ok(Line::End { status })), _) => (Some(status), 0),
            _ => (None, 0),
        };
        Ok(Self { path: path.to_path_buf(), header, end, done_upto })
    }

    /// Whether the run left changes behind.
    pub fn in_effect(&self) -> bool {
        self.done_upto > 0 && matches!(self.end, Some(EndStatus::Complete | EndStatus::Partial))
    }

    /// Files renamed, moved, copied or removed by the run.
    pub fn rename_count(&self) -> usize {
        self.header
            .renames
            .unwrap_or_else(|| Journal::read(&self.path).map_or(self.header.op_count, |j| rename_count(&j.ops)))
    }
}
