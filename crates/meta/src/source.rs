use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use edict_engine::files::open_regular;

/// Fewest and most bytes fetched from the disk for a small read.
const FETCH: std::ops::RangeInclusive<usize> = 512..=32 * 1024;

/// Bytes kept from before the ones fetched next, for a parser that goes back
/// to the start of what it has read in part.
const NEAR: usize = 2048;

/// A regular file opened for its metadata. Parsers take a failed read for
/// the end of the file; [`Source::finish`] tells the two apart.
///
/// Parsers jump back and forth between small reads, so the bytes fetched last
/// are kept across a seek. How many are fetched at a time grows while a
/// parser goes on through the file, and falls back when it jumps.
pub struct Source<'a> {
    file: File,
    /// Ends every later read with an error.
    cancel: &'a AtomicBool,
    pos: u64,
    window: Vec<u8>,
    window_at: u64,
    /// How many bytes were fetched last.
    fetches: usize,
    /// Bytes that may still be fetched.
    left: u64,
    failed: Option<io::Error>,
}

impl<'a> Source<'a> {
    /// `None` for anything but a regular file.
    pub fn open(path: &Path, cancel: &'a AtomicBool) -> io::Result<Option<Self>> {
        Ok(open_regular(path)?.map(|file| Self::new(file, cancel)))
    }

    fn new(file: File, cancel: &'a AtomicBool) -> Self {
        Self { file, cancel, pos: 0, window: Vec::new(), window_at: 0, fetches: 0, left: u64::MAX, failed: None }
    }

    pub fn len(&self) -> Option<u64> {
        Some(self.file.metadata().ok()?.len())
    }

    /// Back to the start, with `bytes` to read from there on. After them
    /// the file seems to end. Seeking is free, so parsers can still jump to
    /// a `moov` box at the end of a large video.
    pub fn restart(&mut self, bytes: u64) {
        self.pos = 0;
        self.left = bytes;
    }

    /// Whether the bytes given to [`Source::restart`] are used up.
    pub fn spent(&self) -> bool {
        self.left == 0
    }

    /// The bytes at `at`, at most `len`: fewer where the file ends.
    pub fn read_at(&mut self, at: u64, len: usize) -> Option<Vec<u8>> {
        self.pos = at;
        let mut out = Vec::new();
        self.take(len as u64).read_to_end(&mut out).ok()?;
        Some(out)
    }

    /// The first read error, if there was one, or that the reading was
    /// cancelled.
    pub fn finish(self) -> io::Result<()> {
        self.failed.map_or(Ok(()), Err)
    }

    /// Reads from the disk, whatever the current position is.
    fn fetch(&mut self, at: u64, buf: &mut [u8]) -> io::Result<usize> {
        let max = usize::try_from(self.left).unwrap_or(usize::MAX).min(buf.len());
        if max == 0 {
            return Ok(0);
        }
        let read = if self.cancel.load(Ordering::Relaxed) {
            Err(io::Error::other("cancelled"))
        } else {
            self.file.seek(SeekFrom::Start(at)).and_then(|_| self.file.read(&mut buf[..max]))
        };
        match &read {
            Ok(n) => self.left -= *n as u64,
            Err(e) if e.kind() == io::ErrorKind::Interrupted || self.failed.is_some() => {}
            Err(e) => {
                self.failed = Some(e.raw_os_error().map_or_else(|| e.kind().into(), io::Error::from_raw_os_error));
            }
        }
        read
    }

    /// The kept bytes from the current position on.
    fn kept(&self) -> &[u8] {
        let from = self.pos.checked_sub(self.window_at).and_then(|n| usize::try_from(n).ok());
        from.and_then(|n| self.window.get(n..)).unwrap_or_default()
    }

    /// Fetches the bytes around the current position, which is outside the
    /// window. `false` at the end of the file.
    fn fill_window(&mut self) -> io::Result<bool> {
        let end = self.window_at + self.window.len() as u64;
        let goes_on = (self.window_at..=end + self.fetches as u64).contains(&self.pos);
        self.fetches = if goes_on { self.fetches * 2 } else { 0 }.clamp(*FETCH.start(), *FETCH.end());
        // A small gap is read through, as the parser may come back to it.
        let gap = self.pos.checked_sub(end).filter(|n| *n <= NEAR as u64);
        let kept = gap.map_or(0, |_| self.window.len().min(NEAR));
        let from = if gap.is_some() { end } else { self.pos };
        let mut window = self.window.split_off(self.window.len() - kept);
        window.resize(kept + gap.unwrap_or(0) as usize + self.fetches, 0);
        let read = self.fetch(from, &mut window[kept..]);
        window.truncate(kept + read.as_ref().unwrap_or(&0));
        self.window = window;
        self.window_at = from - kept as u64;
        Ok(read? > 0)
    }
}

impl Read for Source<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.kept().is_empty() {
            if buf.len() >= *FETCH.end() {
                let n = self.fetch(self.pos, buf)?;
                self.pos += n as u64;
                return Ok(n);
            }
            if !self.fill_window()? {
                return Ok(0);
            }
        }
        let n = self.kept().read(buf)?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for Source<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let to = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::Current(by) => self.pos.checked_add_signed(by),
            SeekFrom::End(_) => Some(self.file.seek(to)?),
        };
        self.pos = to.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.pos)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    static GO_ON: AtomicBool = AtomicBool::new(false);

    /// A file that holds `bytes`.
    pub(crate) fn source(bytes: &[u8]) -> Source<'static> {
        let mut file = tempfile::tempfile().unwrap();
        io::Write::write_all(&mut file, bytes).unwrap();
        Source::new(file, &GO_ON)
    }

    fn rest(s: &mut Source) -> Vec<u8> {
        let mut out = Vec::new();
        s.read_to_end(&mut out).unwrap();
        out
    }

    #[test]
    fn stops_at_the_cap() {
        let mut s = source(&[7; 100]);
        s.restart(10);
        assert_eq!((rest(&mut s).len(), s.spent()), (10, true));
        s.restart(200);
        assert_eq!((rest(&mut s).len(), s.spent()), (100, false));
    }

    #[test]
    fn reads_are_right_wherever_they_jump_to() {
        let bytes: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let mut s = source(&bytes);
        let mut at = 7usize;
        for step in 1..2000usize {
            at = (at * 31 + step * 977) % (bytes.len() + 100);
            let near = (at + step % 700).min(bytes.len());
            for (from, len) in [(at.min(bytes.len()), step % 900), (near, 50_000 * (step % 2) + 3)] {
                let end = (from + len).min(bytes.len());
                assert_eq!(s.read_at(from as u64, len).unwrap(), bytes[from..end], "{len} at {from}");
            }
        }
        s.seek(SeekFrom::End(-3)).unwrap();
        s.seek(SeekFrom::Current(1)).unwrap();
        assert_eq!(rest(&mut s), bytes[bytes.len() - 2..]);
        assert!(s.seek(SeekFrom::Current(-300_000)).is_err());
    }

    /// Small reads close together fetch a part of the file once.
    #[test]
    fn a_jump_back_and_forth_fetches_nothing_twice() {
        let mut s = source(&[7; 100_000]);
        s.restart(150_000);
        for at in (0..99_000).step_by(300) {
            for _ in 0..20 {
                assert_eq!(s.read_at(at, 7).unwrap().len(), 7);
                assert_eq!(s.read_at(at + 200, 4).unwrap().len(), 4);
            }
        }
        // Far apart, only what surrounds each read.
        let mut s = source(&[7; 100_000]);
        s.restart(5 * 512);
        for at in [0, 20_000, 40_000, 60_000, 80_000] {
            assert_eq!(s.read_at(at, 8).unwrap().len(), 8);
        }
    }

    #[test]
    fn a_cancelled_read_is_an_error() {
        let cancel = AtomicBool::new(false);
        let mut s = Source { cancel: &cancel, ..source(&[7; 100_000]) };
        assert_eq!(s.read_at(0, 10).unwrap().len(), 10);
        cancel.store(true, Ordering::Relaxed);
        assert_eq!(s.read_at(50_000, 10), None);
        assert!(s.finish().is_err());
    }

    /// Reading a directory fails after it was opened, like a bad disk block.
    #[cfg(unix)]
    #[test]
    fn a_failed_read_is_not_the_end_of_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Source::new(File::open(dir.path()).unwrap(), &GO_ON);
        assert_eq!(s.read_at(0, 10), None);
        assert_eq!(s.finish().unwrap_err().kind(), io::ErrorKind::IsADirectory);
    }
}
