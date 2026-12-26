//! Title, author, page count and creation date of a PDF, found the way a
//! viewer finds them: the cross-reference table named at the end of the file
//! says where each object is, and its trailer names the Info dictionary and
//! the catalogue, which leads to the page tree and the XMP packet. An
//! encrypted file, or one whose table leads nowhere, gives nothing.

use std::collections::HashSet;
use std::io::Read;

use crate::document::{Doc, clean, date};
use crate::source::Source;
use crate::xmp;

/// Most bytes read and unpacked for one file.
const BUDGET: usize = 16 * 1024 * 1024;
/// Most bytes of one object, without its stream.
const OBJECT: usize = 1024 * 1024;
/// Deepest nesting of arrays and dictionaries.
const DEPTH: usize = 32;

// ---- Objects -----------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Obj {
    Int(i64),
    Name(Vec<u8>),
    Str(Vec<u8>),
    Array(Vec<Obj>),
    Dict(Dict),
    Ref(u32),
    /// Real numbers, `true`, `false`, `null`.
    Other,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Dict(Vec<(Vec<u8>, Obj)>);

impl Dict {
    fn get(&self, key: &str) -> Option<&Obj> {
        self.0.iter().find(|(k, _)| k == key.as_bytes()).map(|(_, v)| v)
    }

    fn int(&self, key: &str) -> Option<i64> {
        match self.get(key)? {
            Obj::Int(n) => Some(*n),
            _ => None,
        }
    }

    fn is_type(&self, name: &str) -> bool {
        matches!(self.get("Type"), Some(Obj::Name(n)) if n == name.as_bytes())
    }
}

/// Reads objects from the start of `b`. Every method gives `None` when the
/// bytes end too early or are no PDF syntax.
struct Parser<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Parser<'a> {
    fn new(b: &'a [u8]) -> Self {
        Self { b, at: 0 }
    }

    fn rest(&self) -> &'a [u8] {
        &self.b[self.at..]
    }

    fn next(&mut self) -> Option<u8> {
        let c = *self.b.get(self.at)?;
        self.at += 1;
        Some(c)
    }

    fn eat(&mut self, token: &[u8]) -> bool {
        let found = self.rest().starts_with(token);
        if found {
            self.at += token.len();
        }
        found
    }

    /// Skips white space and comments.
    fn space(&mut self) {
        while let Some(c) = self.rest().first() {
            match c {
                0 | b'\t' | b'\n' | 12 | b'\r' | b' ' => self.at += 1,
                b'%' => self.at += self.rest().iter().take_while(|c| !matches!(c, b'\n' | b'\r')).count(),
                _ => break,
            }
        }
    }

    /// A run of characters that are neither white space nor delimiters.
    fn word(&mut self) -> &'a [u8] {
        let rest = self.rest();
        let end = rest.iter().position(|c| b"\0\t\n\x0C\r ()<>[]{}/%".contains(c)).unwrap_or(rest.len());
        self.at += end;
        &rest[..end]
    }

    fn int(&mut self) -> Option<i64> {
        self.space();
        std::str::from_utf8(self.word()).ok()?.parse().ok()
    }

    /// `N G obj`: gives N.
    fn header(&mut self) -> Option<i64> {
        let number = self.int()?;
        self.int()?;
        self.space();
        self.eat(b"obj").then_some(number)
    }

    fn object(&mut self, depth: usize) -> Option<Obj> {
        self.space();
        if depth > DEPTH {
            return None;
        }
        match self.rest().first()? {
            b'/' => self.name().map(Obj::Name),
            b'(' => self.literal().map(Obj::Str),
            b'[' => {
                self.at += 1;
                let mut items = Vec::new();
                loop {
                    self.space();
                    if self.eat(b"]") {
                        return Some(Obj::Array(items));
                    }
                    items.push(self.object(depth + 1)?);
                }
            }
            b'<' if self.eat(b"<<") => {
                let mut entries = Vec::new();
                loop {
                    self.space();
                    if self.eat(b">>") {
                        return Some(Obj::Dict(Dict(entries)));
                    }
                    entries.push((self.name()?, self.object(depth + 1)?));
                }
            }
            b'<' => self.hex().map(Obj::Str),
            _ => self.number(),
        }
    }

    /// A number, a reference (`N G R`) or a keyword.
    fn number(&mut self) -> Option<Obj> {
        let word = std::str::from_utf8(self.word()).ok().filter(|w| !w.is_empty())?;
        let Ok(n) = word.parse::<i64>() else { return Some(Obj::Other) };
        let end = self.at;
        if self.int().is_some() {
            self.space();
            if self.word() == b"R" {
                return u32::try_from(n).ok().map(Obj::Ref);
            }
        }
        self.at = end;
        Some(Obj::Int(n))
    }

    fn name(&mut self) -> Option<Vec<u8>> {
        if !self.eat(b"/") {
            return None;
        }
        let mut raw = self.word().iter().copied();
        let mut out = Vec::new();
        while let Some(c) = raw.next() {
            // "#20" is a character by its number.
            out.push(if c == b'#' { (hex_digit(raw.next()?)? << 4) | hex_digit(raw.next()?)? } else { c });
        }
        Some(out)
    }

    /// `<48 65 6C>`; a missing last digit is 0.
    fn hex(&mut self) -> Option<Vec<u8>> {
        self.at += 1;
        let len = self.rest().iter().position(|c| *c == b'>')?;
        let digits: Vec<u8> = self.rest()[..len].iter().filter_map(|c| hex_digit(*c)).collect();
        self.at += len + 1;
        Some(digits.chunks(2).map(|p| (p[0] << 4) | p.get(1).unwrap_or(&0)).collect())
    }

    /// `(text)` with balanced brackets and backslash escapes.
    fn literal(&mut self) -> Option<Vec<u8>> {
        self.at += 1;
        let mut out = Vec::new();
        let mut open = 1;
        loop {
            let c = self.next()?;
            match c {
                b'(' => open += 1,
                b')' => open -= 1,
                _ => {}
            }
            if open == 0 {
                return Some(out);
            }
            if c != b'\\' {
                out.push(c);
                continue;
            }
            match self.next()? {
                b'n' => out.push(b'\n'),
                b'r' => out.push(b'\r'),
                b't' => out.push(b'\t'),
                b'b' => out.push(8),
                b'f' => out.push(12),
                // A backslash at the end of a line continues it.
                b'\n' => {}
                b'\r' => {
                    self.eat(b"\n");
                }
                d @ b'0'..=b'7' => {
                    let mut v = u32::from(d - b'0');
                    for _ in 0..2 {
                        let Some(d @ b'0'..=b'7') = self.rest().first() else { break };
                        v = v * 8 + u32::from(d - b'0');
                        self.at += 1;
                    }
                    out.push(v as u8);
                }
                other => out.push(other),
            }
        }
    }
}

fn hex_digit(c: u8) -> Option<u8> {
    char::from(c).to_digit(16).map(|d| d as u8)
}

/// A text string: UTF-16 or UTF-8 with a byte order mark, else
/// PDFDocEncoding (Latin-1 but for some punctuation).
fn text(raw: &[u8]) -> String {
    const LOW: [char; 8] = ['˘', 'ˇ', 'ˆ', '˙', '˝', '˛', '˚', '˜'];
    const HIGH: [char; 33] = [
        '•',
        '†',
        '‡',
        '…',
        '—',
        '–',
        'ƒ',
        '⁄',
        '‹',
        '›',
        '−',
        '‰',
        '„',
        '“',
        '”',
        '‘',
        '’',
        '‚',
        '™',
        'ﬁ',
        'ﬂ',
        'Ł',
        'Œ',
        'Š',
        'Ÿ',
        'Ž',
        'ı',
        'ł',
        'œ',
        'š',
        'ž',
        char::REPLACEMENT_CHARACTER,
        '€',
    ];
    if let Some(utf16) = raw.strip_prefix(&[0xFE, 0xFF]) {
        let units: Vec<u16> = utf16.as_chunks::<2>().0.iter().map(|p| u16::from_be_bytes(*p)).collect();
        return String::from_utf16_lossy(&units);
    }
    if let Some(utf8) = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(utf8).into_owned();
    }
    raw.iter()
        .map(|&b| match b {
            0x18..=0x1F => LOW[usize::from(b) - 0x18],
            0x80..=0xA0 => HIGH[usize::from(b) - 0x80],
            _ => char::from(b),
        })
        .collect()
}

/// `D:20240714102233+02'00'` as `2024-07-14T10:22:33+02:00`.
fn iso_date(s: &str) -> Option<String> {
    let s = s.trim_start_matches("D:");
    let (d, zone) = s.split_at(s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len()));
    if d.len() < 8 {
        return None;
    }
    let part = |at: usize| d.get(at..at + 2).unwrap_or("00");
    let zone = match zone.chars().next() {
        Some('Z') => "Z".to_owned(),
        Some(sign @ ('+' | '-')) => {
            let digits: String = zone.chars().filter(char::is_ascii_digit).collect();
            format!("{sign}{}:{}", digits.get(..2).unwrap_or("00"), digits.get(2..4).unwrap_or("00"))
        }
        _ => String::new(),
    };
    Some(format!("{}-{}-{}T{}:{}:{}{zone}", &d[..4], &d[4..6], &d[6..8], part(8), part(10), part(12)))
}

// ---- File structure ----------------------------------------------------

/// Where an object is.
enum Place {
    At(u64),
    /// Inside the object stream with this number.
    Packed(u32),
}

/// A run of object numbers in a cross-reference table, or a cross-reference
/// stream with its runs.
enum Section {
    Table { first: u64, count: u64, at: u64 },
    Stream { runs: Vec<(u64, u64)>, widths: [usize; 3], rows: Vec<u8> },
}

struct Pdf<'a, 'b> {
    src: &'a mut Source<'b>,
    budget: usize,
    /// Newest first: an update of the file comes before what it replaces.
    sections: Vec<Section>,
}

impl<'a, 'b> Pdf<'a, 'b> {
    /// Opens a file and gives its trailer.
    fn open(src: &'a mut Source<'b>) -> Option<(Self, Dict)> {
        if src.read_at(0, 4)? != b"%PDF" {
            return None;
        }
        let from = src.len()?.saturating_sub(2048);
        let end = src.read_at(from, 2048)?;
        let at = end.windows(9).rposition(|w| w == b"startxref")?;
        let start = u64::try_from(Parser::new(&end[at + 9..]).int()?).ok()?;
        let mut pdf = Self { src, budget: BUDGET, sections: Vec::new() };
        let mut next = vec![start];
        let mut seen = HashSet::new();
        let mut newest = None;
        while let Some(at) = next.pop() {
            if !seen.insert(at) {
                continue;
            }
            let Some(trailer) = pdf.section(at) else { break };
            if trailer.get("Encrypt").is_some() {
                return None;
            }
            next.extend(["Prev", "XRefStm"].iter().filter_map(|k| u64::try_from(trailer.int(k)?).ok()));
            newest.get_or_insert(trailer);
        }
        newest.map(|t| (pdf, t))
    }

    /// Fewer bytes than asked for at the end of the file and of the budget.
    fn read(&mut self, at: u64, len: usize) -> Option<Vec<u8>> {
        let bytes = self.src.read_at(at, len.min(self.budget))?;
        // A small read costs more than its bytes.
        self.budget = self.budget.saturating_sub(bytes.len().max(256));
        Some(bytes)
    }

    /// Runs `parse` on what is at `at`, with more bytes while it fails. Gives
    /// its result and where it ended.
    fn parse<T>(&mut self, at: u64, parse: impl Fn(&mut Parser<'_>) -> Option<T>) -> Option<(T, u64)> {
        let mut len = 1024;
        loop {
            let bytes = self.read(at, len)?;
            let mut p = Parser::new(&bytes);
            if let Some(v) = parse(&mut p) {
                return Some((v, at + p.at as u64));
            }
            if bytes.len() < len || len >= OBJECT {
                return None;
            }
            len *= 4;
        }
    }

    /// Reads the cross-reference section at `at` and gives its trailer.
    fn section(&mut self, at: u64) -> Option<Dict> {
        let (is_table, start) = self.parse(at, |p| {
            p.space();
            Some(p.eat(b"xref"))
        })?;
        if is_table { self.table(start) } else { self.xref_stream(at) }
    }

    fn table(&mut self, mut at: u64) -> Option<Dict> {
        loop {
            let (run, start) = self.parse(at, |p| {
                p.space();
                if p.eat(b"trailer") {
                    return Some(None);
                }
                let run = (u64::try_from(p.int()?).ok()?, u64::try_from(p.int()?).ok()?);
                p.space();
                Some(Some(run))
            })?;
            let Some((first, count)) = run else {
                return match self.parse(start, |p| p.object(0))?.0 {
                    Obj::Dict(d) => Some(d),
                    _ => None,
                };
            };
            self.sections.push(Section::Table { first, count, at: start });
            at = start.checked_add(count.checked_mul(20)?)?;
        }
    }

    fn xref_stream(&mut self, at: u64) -> Option<Dict> {
        let (dict, end) = self.parse(at, |p| {
            p.header()?;
            p.object(0)
        })?;
        let Obj::Dict(dict) = dict else { return None };
        if !dict.is_type("XRef") {
            return None;
        }
        let numbers = |key| -> Option<Vec<u64>> {
            let Obj::Array(items) = dict.get(key)? else { return None };
            items.iter().map(|o| if let Obj::Int(n) = o { u64::try_from(*n).ok() } else { None }).collect()
        };
        let widths = <[u64; 3]>::try_from(numbers("W")?).ok()?;
        if widths.iter().any(|w| *w > 8) {
            return None;
        }
        let runs = match numbers("Index") {
            Some(index) => index.as_chunks::<2>().0.iter().map(|[first, count]| (*first, *count)).collect(),
            None => vec![(0, u64::try_from(dict.int("Size")?).ok()?)],
        };
        let rows = self.stream(&dict, end)?;
        self.sections.push(Section::Stream { runs, widths: widths.map(|w| w as usize), rows });
        Some(dict)
    }

    fn locate(&mut self, n: u32) -> Option<Place> {
        let n = u64::from(n);
        for i in 0..self.sections.len() {
            match &self.sections[i] {
                Section::Table { first, count, at } => {
                    let Some(row) = n.checked_sub(*first).filter(|row| row < count) else { continue };
                    let entry = at + row * 20;
                    let entry = self.read(entry, 20)?;
                    if entry.get(17) == Some(&b'n') {
                        return Some(Place::At(std::str::from_utf8(&entry[..10]).ok()?.parse().ok()?));
                    }
                }
                Section::Stream { runs, widths, rows } => {
                    let Some((kind, value)) = stream_entry(n, runs, *widths, rows) else { continue };
                    match kind {
                        1 => return Some(Place::At(value)),
                        2 => return Some(Place::Packed(u32::try_from(value).ok()?)),
                        _ => {}
                    }
                }
            }
        }
        None
    }

    /// An object that stands on its own in the file, and where it ends.
    fn plain(&mut self, n: u32) -> Option<(Obj, u64)> {
        let Place::At(at) = self.locate(n)? else { return None };
        self.parse(at, |p| if p.header()? == i64::from(n) { p.object(0) } else { None })
    }

    fn object(&mut self, n: u32) -> Option<Obj> {
        let Place::Packed(stream) = self.locate(n)? else { return self.plain(n).map(|(o, _)| o) };
        let (dict, data) = self.stream_object(stream)?;
        // Pairs of object number and offset from /First, then the objects.
        let mut index = Parser::new(&data);
        for _ in 0..dict.int("N")? {
            let (number, offset) = (index.int()?, index.int()?);
            if number == i64::from(n) {
                let at = usize::try_from(dict.int("First")?.checked_add(offset)?).ok()?;
                return Parser::new(data.get(at..)?).object(0);
            }
        }
        None
    }

    fn stream_object(&mut self, n: u32) -> Option<(Dict, Vec<u8>)> {
        let (Obj::Dict(dict), end) = self.plain(n)? else { return None };
        let data = self.stream(&dict, end)?;
        Some((dict, data))
    }

    /// The unpacked data of the stream whose dictionary ends at `at`.
    fn stream(&mut self, dict: &Dict, at: u64) -> Option<Vec<u8>> {
        let ((), start) = self.parse(at, |p| {
            p.space();
            (p.eat(b"stream") && (p.eat(b"\r\n") || p.eat(b"\n"))).then_some(())
        })?;
        let len = match dict.get("Length")? {
            Obj::Ref(n) => self.plain(*n)?.0,
            other => other.clone(),
        };
        let Obj::Int(len) = len else { return None };
        let len = usize::try_from(len).ok()?;
        let raw = self.read(start, len)?;
        if raw.len() < len {
            return None;
        }
        match single(dict.get("Filter")) {
            None => return Some(raw),
            Some(Obj::Name(f)) if f == b"FlateDecode" => {}
            _ => return None,
        }
        let mut data = Vec::new();
        // A damaged end keeps what came before it.
        let _ = flate2::read::ZlibDecoder::new(&raw[..]).take(self.budget as u64).read_to_end(&mut data);
        self.budget -= data.len();
        let Some(Obj::Dict(parms)) = single(dict.get("DecodeParms")) else { return Some(data) };
        match parms.int("Predictor") {
            None | Some(1) => Some(data),
            Some(10..=15) => unpredict(&data, usize::try_from(parms.int("Columns").unwrap_or(1)).ok()?),
            _ => None,
        }
    }

    /// The value of `key`, followed to its object when it is a reference.
    fn value(&mut self, dict: &Dict, key: &str) -> Option<Obj> {
        match dict.get(key)? {
            Obj::Ref(n) => self.object(*n),
            other => Some(other.clone()),
        }
    }

    fn dict(&mut self, dict: &Dict, key: &str) -> Option<Dict> {
        match self.value(dict, key)? {
            Obj::Dict(d) => Some(d),
            _ => None,
        }
    }

    fn text(&mut self, dict: &Dict, key: &str) -> Option<String> {
        match self.value(dict, key)? {
            Obj::Str(raw) => Some(text(&raw)),
            _ => None,
        }
    }
}

/// The entry of object `n` in a cross-reference stream: its kind and value.
fn stream_entry(n: u64, runs: &[(u64, u64)], widths: [usize; 3], rows: &[u8]) -> Option<(u64, u64)> {
    let mut before = 0u64;
    let row = runs.iter().find_map(|(first, count)| {
        let row = n.checked_sub(*first).filter(|row| row < count).map(|row| before.saturating_add(row));
        before = before.saturating_add(*count);
        row
    })?;
    let size = widths.iter().sum();
    let start = usize::try_from(row).ok()?.checked_mul(size)?;
    let (kind, rest) = rows.get(start..start.checked_add(size)?)?.split_at(widths[0]);
    let number = |b: &[u8]| b.iter().fold(0u64, |a, x| (a << 8) | u64::from(*x));
    Some((if kind.is_empty() { 1 } else { number(kind) }, number(&rest[..widths[1]])))
}

/// A stream's filter or its settings, which may stand in a list of one.
fn single(o: Option<&Obj>) -> Option<&Obj> {
    match o {
        Some(Obj::Array(a)) if a.len() == 1 => a.first(),
        other => other,
    }
}

/// Undoes the PNG row filters (one byte per pixel) of packed table rows.
fn unpredict(data: &[u8], columns: usize) -> Option<Vec<u8>> {
    if !(1..=64).contains(&columns) {
        return None;
    }
    let mut out: Vec<u8> = Vec::with_capacity(data.len());
    let mut above = vec![0u8; columns];
    for line in data.chunks_exact(columns + 1) {
        let mut row = line[1..].to_vec();
        for i in 0..columns {
            let up = above[i];
            let (left, corner) = if i > 0 { (row[i - 1], above[i - 1]) } else { (0, 0) };
            let guess = match line[0] {
                0 => 0,
                1 => left,
                2 => up,
                3 => left.midpoint(up),
                4 => {
                    let p = i16::from(left) + i16::from(up) - i16::from(corner);
                    [left, up, corner].into_iter().min_by_key(|v| (p - i16::from(*v)).abs())?
                }
                _ => return None,
            };
            row[i] = row[i].wrapping_add(guess);
        }
        out.extend(&row);
        above = row;
    }
    Some(out)
}

/// Reads a PDF. What its XMP packet says goes before the Info dictionary.
pub fn read(src: &mut Source) -> Option<Doc> {
    let (mut pdf, trailer) = Pdf::open(src)?;
    let info = pdf.dict(&trailer, "Info").unwrap_or_default();
    let root = pdf.dict(&trailer, "Root").unwrap_or_default();
    let tree = pdf.dict(&root, "Pages").unwrap_or_default();
    let packet = match root.get("Metadata") {
        Some(Obj::Ref(n)) => pdf.stream_object(*n).map(|(_, data)| data),
        _ => None,
    };
    let packet = packet.as_deref().and_then(xmp::packet);
    let from_xmp = |name: &str| packet.and_then(|x| xmp::property(x, name));
    let by_ghostscript =
        [from_xmp("pdf:Producer"), pdf.text(&info, "Producer")].iter().flatten().any(|p| p.contains("Ghostscript"));
    // Ghostscript calls a document without a title 'Untitled', with the quotes.
    let real = |title: &String| !(by_ghostscript && title.trim_matches('\'') == "Untitled");
    Some(Doc {
        title: clean(from_xmp("dc:title").filter(real).or_else(|| pdf.text(&info, "Title").filter(real))),
        author: clean(from_xmp("dc:creator").or_else(|| pdf.text(&info, "Author"))),
        pages: tree.int("Count").filter(|n| *n > 0),
        date: from_xmp("xmp:CreateDate").or_else(|| iso_date(&pdf.text(&info, "CreationDate")?)).and_then(|d| date(&d)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(b: &[u8]) -> Option<Obj> {
        Parser::new(b).object(0)
    }

    #[test]
    fn objects_of_every_kind() {
        let Some(Obj::Dict(d)) =
            object(b"<< /A 12 /B 3 0 R % note\n /C [1 2 0 R (x)] /D#20E -1.5 /F true /G <</H /I>> >>")
        else {
            panic!("no dictionary")
        };
        assert_eq!(d.int("A"), Some(12));
        assert_eq!(d.get("B"), Some(&Obj::Ref(3)));
        assert_eq!(d.get("C"), Some(&Obj::Array(vec![Obj::Int(1), Obj::Ref(2), Obj::Str(b"x".to_vec())])));
        assert_eq!((d.get("D E"), d.get("F")), (Some(&Obj::Other), Some(&Obj::Other)));
        assert_eq!(d.get("G"), Some(&Obj::Dict(Dict(vec![(b"H".to_vec(), Obj::Name(b"I".to_vec()))]))));
        for broken in ["<< /A", "<< 1 2 >>", "(open", "<41", "[1", ")", "", &"[".repeat(100_000)] {
            assert_eq!(object(broken.as_bytes()), None, "{broken:.20}");
        }
    }

    #[test]
    fn strings_in_every_encoding() {
        let read = |b: &[u8]| match object(b) {
            Some(Obj::Str(raw)) => text(&raw),
            other => panic!("{other:?}"),
        };
        assert_eq!(read(b"(Annual \\(final\\) (v2) Re\\\nport\\0411)"), "Annual (final) (v2) Report!1");
        assert_eq!(read(b"<FEFF0041 006E0061>"), "Ana");
        assert_eq!(read(b"(\xEF\xBB\xBFE\xC3\xA7a)"), "Eça");
        assert_eq!(read(b"(It\x90s 2019\x852020 \xFC\xA0)"), "It’s 2019–2020 ü€");
        assert_eq!(read(b"<414>"), "A@");
    }

    #[test]
    fn dates_as_iso() {
        let iso = |s: &str| iso_date(s).unwrap();
        assert_eq!(iso("D:20240714102233+02'00'"), "2024-07-14T10:22:33+02:00");
        assert_eq!(iso("D:20240714023000Z00'00'"), "2024-07-14T02:30:00Z");
        assert_eq!(iso("20240714023000-0330"), "2024-07-14T02:30:00-03:30");
        assert_eq!(iso("D:20240714"), "2024-07-14T00:00:00");
        assert_eq!(iso_date("D:2024"), None);
    }

    /// The same rows, 1 2 and 2 4, in each filter.
    #[test]
    fn png_row_filters() {
        for rows in [
            [[0, 1, 2], [0, 2, 4]],
            [[1, 1, 1], [1, 2, 2]],
            [[2, 1, 2], [2, 1, 2]],
            [[3, 1, 2], [3, 2, 2]],
            [[4, 1, 1], [4, 1, 2]],
        ] {
            assert_eq!(unpredict(&rows.concat(), 2), Some(vec![1, 2, 2, 4]), "{rows:?}");
        }
        assert_eq!(unpredict(&[9, 1, 2], 2), None);
    }
}
