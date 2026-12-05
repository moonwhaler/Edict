//! Reads the few XMP properties that matter for names (title, caption,
//! keywords, rating, creator, place) out of an XMP packet. XMP is XML
//! embedded as plain text in JPEG, TIFF, PNG, HEIC, PDF and others; this
//! scans for the packet and picks properties out by name, without a full
//! XML parser, and never reads past the bytes it is given.

/// What a packet says, as far as names are concerned.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Xmp {
    pub title: Option<String>,
    pub description: Option<String>,
    pub creator: Option<String>,
    pub keywords: Vec<String>,
    pub rating: Option<i64>,
    pub city: Option<String>,
    pub region: Option<String>,
    pub country: Option<String>,
}

pub(crate) fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// The XMP packet inside `bytes`, if there is one and it is valid UTF-8.
pub fn packet(bytes: &[u8]) -> Option<&str> {
    let start = find(bytes, b"<x:xmpmeta")?;
    let len = find(&bytes[start..], b"</x:xmpmeta>")?;
    std::str::from_utf8(&bytes[start..start + len]).ok()
}

fn decode(s: &str) -> String {
    s.trim()
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

/// The inside of the first `<name …>…</name>` element.
fn element<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}");
    let mut from = 0;
    loop {
        let at = from + xml[from..].find(&open)?;
        let after = &xml[at + open.len()..];
        // "<dc:title" must not match "<dc:titles".
        if after.starts_with(['>', ' ', '\n', '\r', '\t']) {
            let body = &after[after.find('>')? + 1..];
            return Some(&body[..body.find(&format!("</{name}>"))?]);
        }
        from = at + open.len();
    }
}

/// The texts of the `<rdf:li>` items in a list property.
fn items(inner: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = inner;
    while let Some(at) = rest.find("<rdf:li") {
        let after = &rest[at..];
        let (Some(open), Some(close)) = (after.find('>'), after.find("</rdf:li>")) else { break };
        if open < close {
            let text = decode(&after[open + 1..close]);
            if !text.is_empty() {
                out.push(text);
            }
        }
        rest = &after[close + 9..];
    }
    out
}

/// A property written as an element (plain text or a list: the first item)
/// or as an attribute.
pub(crate) fn property(xml: &str, name: &str) -> Option<String> {
    if let Some(inner) = element(xml, name) {
        let list = items(inner);
        let text = if inner.contains('<') { list.into_iter().next() } else { Some(decode(inner)) };
        if let Some(t) = text.filter(|t| !t.is_empty()) {
            return Some(t);
        }
    }
    let key = format!("{name}=\"");
    let at = xml.find(&key)? + key.len();
    let value = decode(&xml[at..at + xml[at..].find('"')?]);
    (!value.is_empty()).then_some(value)
}

/// Picks the properties out of a packet.
pub fn parse(xml: &str) -> Xmp {
    Xmp {
        title: property(xml, "dc:title"),
        description: property(xml, "dc:description"),
        creator: property(xml, "dc:creator"),
        keywords: element(xml, "dc:subject").map(items).unwrap_or_default(),
        rating: property(xml, "xmp:Rating").and_then(|r| r.parse().ok()).filter(|r| (0..=5).contains(r)),
        city: property(xml, "photoshop:City"),
        region: property(xml, "photoshop:State"),
        country: property(xml, "photoshop:Country"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PACKET: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF>
 <rdf:Description rdf:about="" xmp:Rating="4" photoshop:City="Lisboa" photoshop:Country="Portugal">
  <dc:title><rdf:Alt><rdf:li xml:lang="x-default">Tram 28 &amp; friends</rdf:li></rdf:Alt></dc:title>
  <dc:description><rdf:Alt><rdf:li xml:lang="x-default">Morning in Alfama</rdf:li></rdf:Alt></dc:description>
  <dc:creator><rdf:Seq><rdf:li>Ana Sousa</rdf:li></rdf:Seq></dc:creator>
  <dc:subject><rdf:Bag><rdf:li>tram</rdf:li><rdf:li>street</rdf:li></rdf:Bag></dc:subject>
 </rdf:Description></rdf:RDF></x:xmpmeta>"#;

    #[test]
    fn reads_elements_lists_and_attributes() {
        let mut file = b"\xff\xd8junk".to_vec();
        file.extend(PACKET.as_bytes());
        file.extend(b"more junk");
        let x = parse(packet(&file).unwrap());
        assert_eq!(x.title.as_deref(), Some("Tram 28 & friends"));
        assert_eq!(x.description.as_deref(), Some("Morning in Alfama"));
        assert_eq!(x.creator.as_deref(), Some("Ana Sousa"));
        assert_eq!(x.keywords, ["tram", "street"]);
        assert_eq!(x.rating, Some(4));
        assert_eq!(
            (x.city.as_deref(), x.region.as_deref(), x.country.as_deref()),
            (Some("Lisboa"), None, Some("Portugal"))
        );
    }

    #[test]
    fn element_form_plain_text_and_garbage() {
        let x =
            parse("<x:xmpmeta><photoshop:City>Porto</photoshop:City><xmp:Rating>9</xmp:Rating><dc:title></dc:title>");
        assert_eq!(x.city.as_deref(), Some("Porto"));
        assert_eq!(x.rating, None, "ratings are 0 to 5");
        assert_eq!(x.title, None);
        assert_eq!(packet(b"no packet here"), None);
        assert_eq!(parse("<dc:title><rdf:li>unclosed"), Xmp::default());
        assert_eq!(parse("<dc:titles>x</dc:titles>").title, None);
    }
}
