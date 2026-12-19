use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use edict_engine::files::open_regular;

/// A regular file opened for its metadata. Parsers take a failed read for
/// the end of the file; [`Source::finish`] tells the two apart.
pub struct Source {
    file: File,
    failed: Option<io::Error>,
}

impl Source {
    /// `None` for anything but a regular file.
    pub fn open(path: &Path) -> io::Result<Option<Self>> {
        Ok(open_regular(path)?.map(|file| Self { file, failed: None }))
    }

    pub fn len(&self) -> Option<u64> {
        Some(self.file.metadata().ok()?.len())
    }

    /// The bytes at `at`, at most `len`: fewer where the file ends.
    pub fn read_at(&mut self, at: u64, len: usize) -> Option<Vec<u8>> {
        self.seek(SeekFrom::Start(at)).ok()?;
        let mut out = Vec::new();
        self.take(len as u64).read_to_end(&mut out).ok()?;
        Some(out)
    }

    /// The first read error, if there was one.
    pub fn finish(self) -> io::Result<()> {
        self.failed.map_or(Ok(()), Err)
    }
}

impl Read for Source {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.file.read(buf).inspect_err(|e| {
            if e.kind() != io::ErrorKind::Interrupted && self.failed.is_none() {
                self.failed = Some(e.raw_os_error().map_or_else(|| e.kind().into(), io::Error::from_raw_os_error));
            }
        })
    }
}

impl Seek for Source {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.file.seek(pos)
    }
}

/// A reader that reports end of file after `left` bytes have been read.
/// Seeking is passed through (it reads nothing), so parsers can still jump
/// to a `moov` box at the end of a large video.
pub struct Capped<R> {
    inner: R,
    left: u64,
}

impl<R> Capped<R> {
    pub fn new(inner: R, cap: u64) -> Self {
        Self { inner, left: cap }
    }
}

impl<R: Read> Read for Capped<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 {
            return Ok(0);
        }
        let max = usize::try_from(self.left).unwrap_or(usize::MAX).min(buf.len());
        let n = self.inner.read(&mut buf[..max])?;
        self.left -= n as u64;
        Ok(n)
    }
}

impl<R: Seek> Seek for Capped<R> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.inner.seek(pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stops_at_the_cap() {
        let mut r = Capped::new(io::Cursor::new(vec![7u8; 100]), 10);
        let mut out = Vec::new();
        r.read_to_end(&mut out).unwrap();
        assert_eq!(out.len(), 10);
    }

    /// Reading a directory fails after it was opened, like a bad disk block.
    #[cfg(unix)]
    #[test]
    fn a_failed_read_is_not_the_end_of_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Source { file: File::open(dir.path()).unwrap(), failed: None };
        assert_eq!(s.read_at(0, 10), None);
        assert_eq!(s.finish().unwrap_err().kind(), io::ErrorKind::IsADirectory);
    }
}
