//! The older IPTC records (IIM) that many pictures still carry beside or
//! instead of XMP: title, caption, creator, keywords and place. They sit in
//! a JPEG's Photoshop block as a flat list of tagged values.

use crate::xmp::{Xmp, find};

fn be16(b: &[u8], at: usize) -> Option<usize> {
    Some(usize::from(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?)))
}

/// The IPTC block (Photoshop resource 0x0404) inside `bytes`.
fn block(bytes: &[u8]) -> Option<&[u8]> {
    let mut b = &bytes[find(bytes, b"Photoshop 3.0\0")? + 14..];
    while b.starts_with(b"8BIM") {
        let id = be16(b, 4)?;
        // A Pascal name, padded to an even length, then the size.
        let name = usize::from(*b.get(6)?) + 1;
        let at = 6 + name + (name & 1);
        let size = u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize;
        let data = b.get(at + 4..at + 4 + size)?;
        if id == 0x0404 {
            return Some(data);
        }
        b = b.get(at + 4 + size + (size & 1)..)?;
    }
    None
}

/// Reads the records; an empty result when there are none.
pub fn parse(bytes: &[u8]) -> Xmp {
    let mut out = Xmp::default();
    let Some(mut b) = block(bytes) else { return out };
    let mut utf8 = false;
    while b.len() >= 5 && b[0] == 0x1C {
        let (record, dataset) = (b[1], b[2]);
        let Some(len) = be16(b, 3).filter(|l| l & 0x8000 == 0) else { break };
        let Some(data) = b.get(5..5 + len) else { break };
        b = &b[5 + len..];
        // 1:90 says the text is UTF-8 (ESC % G); otherwise it is Latin-1.
        if (record, dataset) == (1, 90) {
            utf8 = data == [0x1B, b'%', b'G'];
            continue;
        }
        if record != 2 {
            continue;
        }
        let text =
            if utf8 { String::from_utf8_lossy(data).into_owned() } else { data.iter().map(|c| *c as char).collect() };
        let text = text.trim().to_owned();
        if text.is_empty() {
            continue;
        }
        let first = |slot: &mut Option<String>| {
            if slot.is_none() {
                *slot = Some(text.clone());
            }
        };
        match dataset {
            5 => first(&mut out.title),
            120 => first(&mut out.description),
            80 => first(&mut out.creator),
            25 => out.keywords.push(text),
            90 => first(&mut out.city),
            95 => first(&mut out.region),
            101 => first(&mut out.country),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn fixture(utf8: bool) -> Vec<u8> {
        let rec = |record: u8, dataset: u8, data: &[u8]| {
            let mut v = vec![0x1C, record, dataset];
            v.extend((data.len() as u16).to_be_bytes());
            v.extend(data);
            v
        };
        let mut iptc = Vec::new();
        if utf8 {
            iptc.extend(rec(1, 90, &[0x1B, b'%', b'G']));
        }
        iptc.extend(rec(2, 5, if utf8 { "Elétrico 28".as_bytes() } else { b"El\xe9trico 28" }));
        iptc.extend(rec(2, 25, b"tram"));
        iptc.extend(rec(2, 25, b"street"));
        iptc.extend(rec(2, 80, b"Ana Sousa"));
        iptc.extend(rec(2, 90, b"Lisboa"));
        iptc.extend(rec(2, 101, b"Portugal"));
        let mut v = b"\xff\xd8\xff\xedXXPhotoshop 3.0\0".to_vec();
        // An unrelated resource first, with an odd-sized body (padded).
        v.extend(b"8BIM\x04\x25\0\0\0\0\0\x03abc\0");
        v.extend(b"8BIM\x04\x04\0\0");
        v.extend((iptc.len() as u32).to_be_bytes());
        v.extend(iptc);
        v
    }

    #[test]
    fn reads_records_in_utf8_and_latin1() {
        for utf8 in [true, false] {
            let x = parse(&fixture(utf8));
            assert_eq!(x.title.as_deref(), Some("Elétrico 28"), "utf8: {utf8}");
            assert_eq!(x.keywords, ["tram", "street"]);
            assert_eq!(x.creator.as_deref(), Some("Ana Sousa"));
            assert_eq!((x.city.as_deref(), x.country.as_deref()), (Some("Lisboa"), Some("Portugal")));
        }
    }

    #[test]
    fn missing_or_broken_blocks_give_nothing() {
        assert_eq!(parse(b"no photoshop block"), Xmp::default());
        assert_eq!(parse(b"Photoshop 3.0\08BIM\x04\x04\0\0\xff\xff\xff\xff"), Xmp::default());
        let mut cut = fixture(true);
        cut.truncate(cut.len() - 3);
        assert_eq!(parse(&cut), Xmp::default(), "a block that runs past the file is ignored");
    }
}
