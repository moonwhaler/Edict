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

/// The character an entity such as `&amp;` or `&#xFC;` at the start of `s`
/// stands for, and the entity's length.
fn entity(s: &str) -> Option<(char, usize)> {
    let end = s.bytes().take(12).position(|b| b == b';')?;
    let c = match &s[1..end] {
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "amp" => '&',
        name => {
            let digits = name.strip_prefix('#')?;
            let code = match digits.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16),
                None => digits.parse(),
            };
            char::from_u32(code.ok()?)?
        }
    };
    Some((c, end + 1))
}

/// Character data with its entities and CDATA sections resolved. `None` when
/// it holds elements.
fn text(xml: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = xml;
    while let Some(at) = rest.find(['&', '<']) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        if let Some(cdata) = rest.strip_prefix("<![CDATA[") {
            let (raw, after) = cdata.split_once("]]>")?;
            out.push_str(raw);
            rest = after;
        } else if rest.starts_with('<') {
            return None;
        } else {
            let (c, len) = entity(rest).unwrap_or(('&', 1));
            out.push(c);
            rest = &rest[len..];
        }
    }
    out.push_str(rest);
    Some(out.trim().to_owned())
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
            out.extend(text(&after[open + 1..close]).filter(|t| !t.is_empty()));
        }
        rest = &after[close + 9..];
    }
    out
}

/// The raw value of the first attribute `name`, in either kind of quotes.
fn attribute<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    xml.match_indices(name).find_map(|(at, _)| {
        if !xml[..at].ends_with(|c: char| c.is_ascii_whitespace()) {
            return None;
        }
        let value = xml[at + name.len()..].trim_start().strip_prefix('=')?.trim_start();
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        value[1..].split_once(quote).map(|(v, _)| v)
    })
}

/// A property written as an element (plain text or a list: the first item)
/// or as an attribute.
pub(crate) fn property(xml: &str, name: &str) -> Option<String> {
    let filled = |t: &String| !t.is_empty();
    element(xml, name)
        .and_then(|inner| text(inner).or_else(|| items(inner).into_iter().next()))
        .filter(filled)
        .or_else(|| attribute(xml, name).and_then(text).filter(filled))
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
    fn entities_cdata_and_both_kinds_of_quotes() {
        let title = |s: &str| property(&format!("<dc:title>{s}</dc:title>"), "dc:title");
        assert_eq!(title("M&#252;nchen &#x2013; &lt;Gr&#xFC;&#XDF;e&gt;").as_deref(), Some("München – <Grüße>"));
        assert_eq!(title("&amp;lt; R&D &nope; &#xD800; &").as_deref(), Some("&lt; R&D &nope; &#xD800; &"));
        assert_eq!(title("A <![CDATA[<b> &amp; ]]>&amp; C").as_deref(), Some("A <b> &amp; & C"));
        assert_eq!(title("<![CDATA[open"), None);
        let list = "<rdf:Alt><rdf:li><![CDATA[First]]></rdf:li><rdf:li>Second</rdf:li></rdf:Alt>";
        assert_eq!(title(list).as_deref(), Some("First"));
        let path = |s: &str| property(s, "full-path");
        assert_eq!(path("<rootfile full-path='a.opf'/>").as_deref(), Some("a.opf"));
        assert_eq!(path("<rootfile x-full-path=\"no\" full-path = \"it's.opf\"/>").as_deref(), Some("it's.opf"));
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
