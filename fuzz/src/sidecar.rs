//! What the sidecar fuzz test checks: Cerno reads a mark and a turn from any text, and writes them
//! into it so they read back the same. Every byte outside Cerno's own fields stays as it was
//! (D-85), and a sidecar that was valid XML still is.
//!
//! roxmltree checks the last two, as a second XML reader that Cerno doesn't use. It is strict
//! about XML, so those two checks cover only text that it reads.

use std::ops::Range;

use cerno_core::Mark;
use cerno_core::xmp::{CERNO_NS, mark_and_orientation, with_mark, with_orientation};
use roxmltree::{Document, Node, ParsingOptions};

const XMP_NS: &str = "http://ns.adobe.com/xap/1.0/";
const TIFF_NS: &str = "http://ns.adobe.com/tiff/1.0/";
const RDF_NS: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const BOM: char = '\u{feff}';

/// The namespaces of Cerno's fields, which `is_cernos` lists.
const CERNOS_NAMESPACES: [&str; 3] = [CERNO_NS, XMP_NS, TIFF_NS];

/// Move targets to write, with characters an attribute has to escape and white space it would
/// otherwise lose.
const TARGETS: [&str; 4] = [
    "./picks",
    " a & b <\"'> ",
    "tab\there\nnext line",
    "été/üppig",
];

/// Checks Cerno's reading and editing of the sidecar text in `data`. Its first byte picks the
/// mark and the turn to write, and the rest is the text.
pub fn check(data: &[u8]) {
    let Some((&pick, text)) = data.split_first() else {
        return;
    };
    // Cerno refuses a sidecar that isn't UTF-8 before it reads one.
    let Ok(text) = std::str::from_utf8(text) else {
        return;
    };
    let (mark, turn) = picked(pick);
    let Ok((_, before_turn)) = mark_and_orientation(text) else {
        assert!(
            with_mark(Some(text), mark.as_ref()).is_err(),
            "a sidecar Cerno can't read is left alone"
        );
        return;
    };
    let marked = with_mark(Some(text), mark.as_ref()).expect("a sidecar Cerno reads takes a mark");
    let kept = without_cernos_fields(text);
    let (after, kept) = read_back(kept.as_deref(), marked.as_deref());
    assert_eq!(
        after,
        (mark.clone(), before_turn),
        "the new mark reads back, and the turn stays"
    );

    let Some(marked) = marked else { return };
    let turned = with_orientation(Some(&marked), turn).expect("a sidecar Cerno wrote takes a turn");
    let (after, _) = read_back(kept.as_deref(), turned.as_deref());
    assert_eq!(
        after,
        (mark, turn),
        "the new turn reads back, and the mark stays"
    );
}

/// The mark and the turn that the byte `pick` picks: no mark, a delete mark or a move to one of
/// the targets, and no turn or an orientation from 1 to 8.
fn picked(pick: u8) -> (Option<Mark>, Option<u16>) {
    let mark = match usize::from(pick % 6) {
        0 => None,
        1 => Some(Mark::Delete),
        n => Some(Mark::Move(TARGETS[n - 2].to_owned())),
    };
    let turn = match (pick / 6) % 9 {
        0 => None,
        n => Some(u16::from(n)),
    };
    (mark, turn)
}

/// What the edited sidecar reads as, and its text without Cerno's fields. `kept` is the text
/// before the edit without Cerno's fields, when it was valid XML. None as the edit's result means
/// Cerno deletes the sidecar.
fn read_back(
    kept: Option<&str>,
    after: Option<&str>,
) -> ((Option<Mark>, Option<u16>), Option<String>) {
    let Some(after) = after else {
        return ((None, None), None);
    };
    let read = mark_and_orientation(after).expect("Cerno reads the sidecar it wrote");
    let left = without_cernos_fields(after);
    if let Some(kept) = kept {
        let left = left
            .as_deref()
            .expect("a sidecar that was valid XML still is");
        assert_eq!(
            left, kept,
            "every byte outside Cerno's fields stays as it was"
        );
    }
    (read, left)
}

/// Whether `ns` and `local` name one of the fields Cerno writes.
fn is_cernos(ns: &str, local: &str) -> bool {
    match ns {
        XMP_NS => local == "Rating",
        TIFF_NS => local == "Orientation",
        CERNO_NS => [
            "MoveTarget",
            "RatingBefore",
            "Created",
            "AddedXmp",
            "AddedTiff",
        ]
        .contains(&local),
        _ => false,
    }
}

fn is_description(node: &Node) -> bool {
    node.is_element()
        && node.tag_name().namespace() == Some(RDF_NS)
        && node.tag_name().name() == "Description"
}

/// The sidecar's text without Cerno's fields and the namespaces they use, each with the white space
/// before it. Cerno's fields are the attributes and child elements of each `rdf:Description` that
/// isn't inside another. None when roxmltree finds the text isn't valid XML.
pub fn without_cernos_fields(xml: &str) -> Option<String> {
    let (bom, body) = match xml.strip_prefix(BOM) {
        Some(body) => (true, body),
        None => (false, xml),
    };
    let options = ParsingOptions {
        allow_dtd: true,
        ..ParsingOptions::default()
    };
    let doc = Document::parse_with_options(body, options).ok()?;
    let mut cuts: Vec<Range<usize>> = Vec::new();
    let top =
        |node: &Node| is_description(node) && !node.ancestors().skip(1).any(|a| is_description(&a));
    for description in doc.descendants().filter(top) {
        for attribute in description.attributes() {
            if is_cernos(attribute.namespace().unwrap_or_default(), attribute.name()) {
                cuts.push(attribute.range());
            }
        }
        for (range, prefix) in declarations(body, description.range().start) {
            let uri = description.lookup_namespace_uri(prefix);
            if uri.is_some_and(|uri| CERNOS_NAMESPACES.contains(&uri)) {
                cuts.push(range);
            }
        }
        for child in description.children().filter(Node::is_element) {
            let name = child.tag_name();
            if is_cernos(name.namespace().unwrap_or_default(), name.name()) {
                cuts.push(child.range());
            }
        }
    }
    cuts.sort_by_key(|cut| cut.start);
    let mut out = String::with_capacity(body.len() + BOM.len_utf8());
    if bom {
        out.push(BOM);
    }
    let mut from = 0;
    for cut in cuts {
        let start = body[..cut.start]
            .trim_end_matches([' ', '\t', '\r', '\n'])
            .len();
        out.push_str(&body[from..start.max(from)]);
        from = cut.end;
    }
    out.push_str(&body[from..]);
    Some(out)
}

/// The namespace declarations in the start tag at `start` of `xml`, each as its bytes and its
/// prefix. None is the default namespace. roxmltree doesn't give their places, so they're found
/// here. The tag is valid XML already, which keeps this simple.
fn declarations(xml: &str, start: usize) -> Vec<(Range<usize>, Option<&str>)> {
    let bytes = xml.as_bytes();
    let is_space = |b: u8| matches!(b, b' ' | b'\t' | b'\r' | b'\n');
    let mut at = start + 1;
    // Past the element's name.
    while !is_space(bytes[at]) && !matches!(bytes[at], b'>' | b'/') {
        at += 1;
    }
    let mut out = Vec::new();
    loop {
        while is_space(bytes[at]) {
            at += 1;
        }
        if matches!(bytes[at], b'>' | b'/') {
            return out;
        }
        let name_start = at;
        while !is_space(bytes[at]) && bytes[at] != b'=' {
            at += 1;
        }
        let name = &xml[name_start..at];
        while bytes[at] != b'\'' && bytes[at] != b'"' {
            at += 1;
        }
        let quote = bytes[at];
        at += 1;
        while bytes[at] != quote {
            at += 1;
        }
        at += 1;
        let prefix = match name {
            "xmlns" => Some(None),
            _ => name.strip_prefix("xmlns:").map(Some),
        };
        if let Some(prefix) = prefix {
            out.push((name_start..at, prefix));
        }
    }
}

/// Sidecars shaped like other apps' for the fuzz test to start from, made here.
///
/// Shaped like Adobe Bridge's: a byte order mark, a packet wrapper, Cerno's fields as attributes and
/// as an element, and a namespace declared on the element that uses it.
pub(crate) const BRIDGE: &str =
    "\u{feff}<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>
<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">
 <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">
  <rdf:Description rdf:about=\"\"
    xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\"
   xmp:Rating=\"3\"
   xmp:CreatorTool=\"Bridge\">
   <tiff:Orientation xmlns:tiff=\"http://ns.adobe.com/tiff/1.0/\">6</tiff:Orientation>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
<?xpacket end=\"w\"?>";

/// Shaped like digiKam's: fields as child elements, CRLF line ends, and a description inside another
/// app's property, whose rating isn't Cerno's.
pub(crate) const DIGIKAM: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\r
<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\r
 <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\r
  <rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmlns:cerno=\"https://github.com/hwwilliams/cerno/xmp/1.0/\" xmlns:dk=\"http://www.digikam.org/ns/1.0/\">\r
   <xmp:Rating>-1</xmp:Rating>\r
   <cerno:RatingBefore><![CDATA[4]]></cerno:RatingBefore>\r
   <dk:History>\r
    <rdf:Description xmp:Rating=\"5\"/>\r
   </dk:History>\r
  </rdf:Description>\r
 </rdf:RDF>\r
</x:xmpmeta>\r
";

/// Shaped like one Cerno made, with a move mark and a turn.
pub(crate) const CERNOS: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
   xmlns:cerno="https://github.com/hwwilliams/cerno/xmp/1.0/"
   cerno:Created="True"
   cerno:MoveTarget="./picks"
   xmlns:tiff="http://ns.adobe.com/tiff/1.0/"
   cerno:AddedTiff="True"
   tiff:Orientation="6"/>
 </rdf:RDF>
</x:xmpmeta>
"#;

/// The seeds, each with the byte that picks the mark and the turn: a delete mark, a move mark with a
/// turn, and no mark.
pub(crate) const SEEDS: [(&str, u8, &str); 3] = [
    ("bridge.xmp", 1, BRIDGE),
    ("digikam.xmp", 0x29, DIGIKAM),
    ("cernos.xmp", 0, CERNOS),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cernos_fields_and_their_namespaces_are_cut_out() {
        let left = without_cernos_fields(BRIDGE).unwrap();
        assert!(left.starts_with(BOM));
        assert!(!left.contains("Rating") && !left.contains("Orientation"));
        // The xmp namespace goes, though another app's field uses it, since Cerno may have added it.
        assert!(left.contains("xmp:CreatorTool=\"Bridge\">\n  </rdf:Description>"));
        assert!(left.contains("<rdf:Description rdf:about=\"\"\n   xmp:CreatorTool"));
    }

    #[test]
    fn a_text_that_isnt_xml_has_nothing_to_compare() {
        assert_eq!(without_cernos_fields("<a><b></a>"), None);
    }

    #[test]
    fn every_mark_and_turn_passes_on_each_seed() {
        for (_, _, xml) in SEEDS {
            // Both readers take it, so every check runs.
            mark_and_orientation(xml).unwrap();
            without_cernos_fields(xml).unwrap();
            for pick in 0..=u8::MAX {
                check(&[[pick].as_slice(), xml.as_bytes()].concat());
            }
        }
    }

    #[test]
    #[should_panic(expected = "every byte outside Cerno's fields stays as it was")]
    fn a_changed_byte_elsewhere_fails() {
        let kept = without_cernos_fields(BRIDGE);
        read_back(kept.as_deref(), Some(&BRIDGE.replace("Bridge", "Bridgf")));
    }

    /// The fuzz test starts from a sidecar that's there. Each mark goes in a new one here.
    #[test]
    fn each_mark_reads_back_from_a_new_sidecar() {
        for pick in 0..6 {
            let (mark, _) = picked(pick);
            let new = with_mark(None, mark.as_ref()).unwrap();
            let read = new.as_deref().map(|xml| mark_and_orientation(xml).unwrap());
            assert_eq!(read.unwrap_or_default(), (mark, None));
        }
    }
}
