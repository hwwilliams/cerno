//! What the sidecar fuzz test checks: Cerno reads a mark, turn, crop and border from any text, and
//! writes them into it so they read back the same. Every byte outside Cerno's own fields stays as
//! it was (D-85), and a sidecar that was valid XML still is.
//!
//! roxmltree checks the last two. It is strict about XML, so those two checks cover only text that
//! it reads. Cerno reads only such text too, since roxmltree checks each sidecar before quick-xml
//! reads it. quick-xml still finds the bytes that Cerno's edit changes, which these checks test.

use std::ops::Range;
use std::sync::LazyLock;

use cerno_core::xmp::{CERNO_NS, fields, with_border, with_crop, with_mark, with_orientation};
use cerno_core::{Border, BorderLayout, BorderShape, BorderText, Crop, Fields, Mark, SavedCrop};
use roxmltree::{Document, ExpandedName, Node, ParsingOptions};

const XMP_NS: &str = "http://ns.adobe.com/xap/1.0/";
const TIFF_NS: &str = "http://ns.adobe.com/tiff/1.0/";
const CRS_NS: &str = "http://ns.adobe.com/camera-raw-settings/1.0/";
const RDF_NS: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const BOM: char = '\u{feff}';

/// Move targets to write, with characters an attribute has to escape and white space it would
/// otherwise lose.
const TARGETS: [&str; 4] = [
    "./picks",
    " a & b <\"'> ",
    "tab\there\nnext line",
    "été/üppig",
];

const CROP_FIELDS: [&str; 6] = [
    "HasCrop",
    "CropLeft",
    "CropTop",
    "CropRight",
    "CropBottom",
    "CropAngle",
];

const BORDER_FIELDS: [&str; 5] = [
    "BorderColour",
    "BorderWidth",
    "BorderShape",
    "BorderLayout",
    "BorderText",
];

/// Crops to write: one at the photo's edges, one with every decimal, and the smallest.
const CROPS: [[f64; 4]; 3] = [
    [0.0, 0.0, 1.0, 0.5],
    [0.123_456, 0.05, 0.8, 0.950_001],
    [0.999_999, 0.0, 1.0, 0.000_001],
];

/// Checks Cerno's reading and editing of the sidecar text in `data`. Its first byte picks the
/// mark, turn and crop to write. An optional second byte picks the border to write. It occupies
/// the UTF-8 continuation byte range, so it can't be the start of a sidecar in an older seed.
pub fn check(data: &[u8]) {
    let Some((&pick, text)) = data.split_first() else {
        return;
    };
    let (border, text) = match text.split_first() {
        Some((&pick @ 0x80..=0xbf, text)) => (picked_border(pick - 0x80), text),
        _ => (None, text),
    };
    // Cerno refuses a sidecar that isn't UTF-8 before it reads one.
    let Ok(text) = std::str::from_utf8(text) else {
        return;
    };
    let (mark, turn, crop) = picked(pick);
    let Ok(before) = fields(text) else {
        assert!(
            with_mark(Some(text), mark.as_ref()).is_err()
                && with_crop(Some(text), crop).is_err()
                && with_border(Some(text), border).is_err(),
            "a sidecar Cerno can't read is left alone"
        );
        return;
    };
    if let Some(bordered) = edited(text, with_border(Some(text), border)) {
        assert_eq!(
            read_back(text, bordered.as_deref(), border.is_none()),
            Fields {
                border,
                ..before.clone()
            },
            "the new border reads back, and the mark, turn and crop stay"
        );
        if let Some(bordered) = bordered.as_deref() {
            assert_eq!(
                crop_fields(bordered),
                crop_fields(text),
                "a border leaves the crop"
            );
            if border.is_none() {
                assert!(
                    border_fields(Some(bordered)).is_empty(),
                    "a clear removes all border fields"
                );
            }
        }
    }
    let border_before = border_fields(Some(text));
    let Some(marked) = edited(text, with_mark(Some(text), mark.as_ref())) else {
        return;
    };
    assert_eq!(
        border_fields(marked.as_deref()),
        border_before,
        "a mark leaves the border"
    );
    let mut expected = Fields {
        mark: mark.clone(),
        ..before
    };
    assert_eq!(
        read_back(text, marked.as_deref(), mark.is_none()),
        expected,
        "the new mark reads back, and the turn, crop and border stay"
    );

    let Some(marked) = marked else { return };
    let crop_before = crop_fields(text);
    assert_eq!(crop_fields(&marked), crop_before, "a mark leaves the crop");
    let Some(turned) = edited(&marked, with_orientation(Some(&marked), turn)) else {
        return;
    };
    assert_eq!(
        border_fields(turned.as_deref()),
        border_before,
        "a turn leaves the border"
    );
    expected.orientation = turn;
    expected.unreadable_turn = false;
    assert_eq!(
        read_back(&marked, turned.as_deref(), turn.is_none()),
        expected,
        "the new turn reads back, and the mark, crop and border stay"
    );

    let Some(turned) = turned else { return };
    assert_eq!(crop_fields(&turned), crop_before, "a turn leaves the crop");
    let result = with_crop(Some(&turned), crop);
    if expected.crop == Some(SavedCrop::Tilted) {
        assert!(result.is_err(), "a tilted crop is left alone");
        return;
    }
    let Some(cropped) = edited(&turned, result) else {
        return;
    };
    assert_eq!(
        border_fields(cropped.as_deref()),
        border_before,
        "a crop leaves the border"
    );
    expected.crop = crop.map(SavedCrop::Straight);
    assert_eq!(
        read_back(&turned, cropped.as_deref(), crop.is_none()),
        expected,
        "the new crop reads back, and the mark, turn and border stay"
    );
}

/// The crop's fields in a sidecar's text as they're written, with a tilted crop's too, whose edges and
/// angle `fields` doesn't give.
fn crop_fields(xml: &str) -> Option<[Option<String>; 6]> {
    let seen = Seen::read(xml)?;
    Some(CROP_FIELDS.map(|field| seen.first(CRS_NS, field)))
}

/// The bytes of each border field, including duplicates and damaged fields.
fn border_fields(xml: Option<&str>) -> Vec<&str> {
    let Some(seen) = xml.and_then(Seen::read) else {
        return Vec::new();
    };
    let mut fields = Vec::new();
    for description in seen.descriptions() {
        for attr in description.attributes() {
            if attr.namespace() == Some(CERNO_NS) && BORDER_FIELDS.contains(&attr.name()) {
                fields.push(&seen.body[attr.range()]);
            }
        }
        for child in description.children().filter(Node::is_element) {
            let name = child.tag_name();
            let border = name.namespace() == Some(CERNO_NS) && BORDER_FIELDS.contains(&name.name());
            if border && holds_text(&child) {
                fields.push(&seen.body[child.range()]);
            }
        }
    }
    fields
}

/// The result of an edit of the sidecar `text` that Cerno reads, or None when Cerno refuses it. The
/// only refusal allowed is an edit that would join `]]` and `>` into `]]>` by taking out a field.
fn edited(text: &str, result: std::io::Result<Option<String>>) -> Option<Option<String>> {
    match result {
        Ok(new) => Some(new),
        Err(e) => {
            let why = e.to_string();
            assert!(
                why.contains("the edit would break it") && text.contains("]]"),
                "a sidecar Cerno reads takes an edit: {why}"
            );
            None
        }
    }
}

/// The mark, the turn and the crop that the byte `pick` picks: no mark, a delete mark or a move to one
/// of the targets, no turn or an orientation from 1 to 8, and no crop or one of `CROPS`.
fn picked(pick: u8) -> (Option<Mark>, Option<u16>, Option<Crop>) {
    let mark = match usize::from(pick % 6) {
        0 => None,
        1 => Some(Mark::Delete),
        n => Some(Mark::Move(TARGETS[n - 2].to_owned())),
    };
    let turn = match (pick / 6) % 9 {
        0 => None,
        n => Some(u16::from(n)),
    };
    let crop = match usize::from(pick / 54) % 4 {
        0 => None,
        n => Some(Crop::new(CROPS[n - 1]).expect("the crops can be written")),
    };
    (mark, turn, crop)
}

/// The border that the second byte picks, with zero clearing it.
fn picked_border(pick: u8) -> Option<Border> {
    let bit = |i: u32| pick & (1 << i) != 0;
    (pick != 0).then(|| {
        Border::new(
            [pick, 0, 255 - pick],
            [0.0, 0.12, 0.04, 0.073_021][usize::from(pick / 16)],
            BorderShape::ALL[usize::from(pick % 4)],
            BorderLayout::ALL[usize::from(pick / 4 % 4)],
            BorderText {
                camera: bit(0),
                exposure: bit(1),
                recipe_name: bit(2),
                film: bit(3),
                recipe_settings: bit(4),
                date: bit(5),
                file_name: bit(0) && bit(5),
            },
        )
        .expect("the borders can be written")
    })
}

/// What the edited sidecar reads as, after checking it against the text `before` the edit. None
/// as the edit's result means Cerno deletes the sidecar. `clears` says the edit took a mark, a
/// turn, crop or border away.
fn read_back(before: &str, after: Option<&str>, clears: bool) -> Fields {
    let old = Seen::read(before);
    let Some(after) = after else {
        if let Some(old) = old {
            assert!(
                old.flag("Created") && old.made_and_empty(&old.added()),
                "Cerno deletes only a sidecar it made that has nothing else in it (D-42)"
            );
        }
        return Fields::default();
    };
    let read = fields(after).expect("Cerno reads the sidecar it wrote");
    if let Some(old) = old {
        let new = Seen::read(after).expect("a sidecar that was valid XML still is");
        let has_border_fields = !border_fields(Some(after)).is_empty();
        assert!(
            !has_border_fields || !old.flag("Created") || new.flag("Created"),
            "Cerno keeps Created while any border field stays"
        );
        let left_empty =
            read == Fields::default() && !has_border_fields && new.made_and_empty(&[CERNO_NS]);
        assert!(
            !(clears && old.flag("Created") && left_empty),
            "Cerno deletes a sidecar it made once nothing else is in it (D-88)"
        );
        let mut added = old.added();
        added.extend(new.added());
        assert_eq!(new.bom, old.bom, "a byte order mark stays as it was");
        assert_eq!(
            new.without_cernos_fields(&added),
            old.without_cernos_fields(&added),
            "every byte outside Cerno's fields stays as it was"
        );
        assert_eq!(
            new.rating(),
            old.rating(),
            "another app's rating stays, also under a delete mark (D-84)"
        );
    }
    read
}

/// A sidecar Cerno made, without Cerno's fields.
static EMPTY: LazyLock<String> = LazyLock::new(|| {
    let made = with_mark(None, Some(&Mark::Delete)).unwrap().unwrap();
    let seen = Seen::read(&made).expect("Cerno's own sidecar is valid XML");
    seen.without_cernos_fields(&seen.added())
});

/// Whether `ns` and `local` name one of the fields Cerno writes.
fn is_cernos(ns: &str, local: &str) -> bool {
    match ns {
        XMP_NS => local == "Rating",
        TIFF_NS => local == "Orientation",
        CRS_NS => CROP_FIELDS.contains(&local),
        CERNO_NS => {
            [
                "MoveTarget",
                "RatingBefore",
                "Created",
                "AddedXmp",
                "AddedTiff",
                "AddedCrs",
            ]
            .contains(&local)
                || BORDER_FIELDS.contains(&local)
        }
        _ => false,
    }
}

/// Whether a field holds nothing but text. Cerno takes no field that holds elements for its own.
fn holds_text(field: &Node) -> bool {
    !field.children().any(|child| child.is_element())
}

fn is_description(node: &Node) -> bool {
    node.is_element()
        && node.tag_name().namespace() == Some(RDF_NS)
        && node.tag_name().name() == "Description"
}

/// A sidecar's text as roxmltree reads it.
struct Seen<'a> {
    bom: bool,
    /// The text after any byte order mark.
    body: &'a str,
    doc: Document<'a>,
}

impl<'a> Seen<'a> {
    /// None when roxmltree finds the text isn't valid XML.
    fn read(xml: &'a str) -> Option<Seen<'a>> {
        let (bom, body) = match xml.strip_prefix(BOM) {
            Some(body) => (true, body),
            None => (false, xml),
        };
        let options = ParsingOptions {
            allow_dtd: true,
            ..ParsingOptions::default()
        };
        let doc = Document::parse_with_options(body, options).ok()?;
        Some(Seen { bom, body, doc })
    }

    /// Each `rdf:Description` that isn't inside another, in order. These hold Cerno's fields.
    fn descriptions(&self) -> impl Iterator<Item = Node<'_, 'a>> {
        let top = |node: &Node| {
            is_description(node) && !node.ancestors().skip(1).any(|a| is_description(&a))
        };
        self.doc.descendants().filter(top)
    }

    /// The value of the first copy of the field `local` in `ns`, the only one Cerno reads. A
    /// description's attributes come before its child elements.
    fn first(&self, ns: &str, local: &str) -> Option<String> {
        self.descriptions().find_map(|description| {
            let is = |name: ExpandedName| name.namespace() == Some(ns) && name.name() == local;
            let attribute = description
                .attributes()
                .find(|a| a.namespace() == Some(ns) && a.name() == local);
            if let Some(attribute) = attribute {
                return Some(attribute.value().to_owned());
            }
            let element = description
                .children()
                .find(|c| c.is_element() && is(c.tag_name()))?;
            // A comment's text isn't part of the value, but `text` gives that as well.
            let texts = element.children().filter(Node::is_text);
            Some(texts.filter_map(|c| c.text()).collect())
        })
    }

    /// Whether Cerno's flag `local` is on, such as `Created`.
    fn flag(&self, local: &str) -> bool {
        self.first(CERNO_NS, local)
            .is_some_and(|v| v.trim() == "True")
    }

    /// The namespaces whose declarations Cerno may remove: its own, and those it says it added.
    fn added(&self) -> Vec<&'static str> {
        let mut added = vec![CERNO_NS];
        added.extend(self.flag("AddedXmp").then_some(XMP_NS));
        added.extend(self.flag("AddedTiff").then_some(TIFF_NS));
        added.extend(self.flag("AddedCrs").then_some(CRS_NS));
        added
    }

    /// Whether the text without Cerno's fields and the declarations of `added` is the sidecar
    /// Cerno makes, apart from white space.
    fn made_and_empty(&self, added: &[&str]) -> bool {
        let unspaced = |s: &str| {
            s.chars()
                .filter(|c| !c.is_ascii_whitespace())
                .collect::<String>()
        };
        unspaced(&self.without_cernos_fields(added)) == unspaced(&EMPTY)
    }

    /// The photo's rating from other apps: the rating, or the one kept under a delete mark. A
    /// blank one is none, and so is a kept -1.
    fn rating(&self) -> Option<String> {
        let get = |ns, local| self.first(ns, local).filter(|v| !v.trim().is_empty());
        let rating = get(XMP_NS, "Rating");
        match rating.as_deref().map(str::trim) {
            Some("-1") => get(CERNO_NS, "RatingBefore").filter(|v| v.trim() != "-1"),
            _ => rating,
        }
    }

    /// The text after any byte order mark, without Cerno's fields and without the declarations of
    /// the namespaces in `added`, each with the white space before it. Cerno declares xmp, tiff and
    /// crs only on the first description, and its own namespace on any.
    fn without_cernos_fields(&self, added: &[&str]) -> String {
        let mut cuts: Vec<Range<usize>> = Vec::new();
        for (n, description) in self.descriptions().enumerate() {
            for attribute in description.attributes() {
                if is_cernos(attribute.namespace().unwrap_or_default(), attribute.name()) {
                    cuts.push(attribute.range());
                }
            }
            for (range, prefix) in declarations(self.body, description.range().start) {
                let uri = description.lookup_namespace_uri(prefix).unwrap_or_default();
                if added.contains(&uri) && (n == 0 || uri == CERNO_NS) {
                    cuts.push(range);
                }
            }
            for child in description.children().filter(Node::is_element) {
                let name = child.tag_name();
                let cernos = is_cernos(name.namespace().unwrap_or_default(), name.name());
                if cernos && holds_text(&child) {
                    cuts.push(child.range());
                }
            }
        }
        cuts.sort_by_key(|cut| cut.start);
        let mut out = String::with_capacity(self.body.len());
        let mut from = 0;
        for cut in cuts {
            let start = self.body[..cut.start]
                .trim_end_matches([' ', '\t', '\r', '\n'])
                .len();
            out.push_str(&self.body[from..start.max(from)]);
            from = cut.end;
        }
        out.push_str(&self.body[from..]);
        out
    }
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

/// Shaped like Lightroom's: a tilted crop among other settings, and a look inside with settings of its
/// own, which aren't the photo's. An angle of 0 makes it a crop that Cerno can change.
pub(crate) const LIGHTROOM: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:tiff="http://ns.adobe.com/tiff/1.0/"
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
   tiff:Orientation="8"
   crs:Exposure2012="+0.35"
   crs:CropTop="0.064286"
   crs:CropLeft="0.125"
   crs:CropBottom="0.935714"
   crs:CropRight="0.75"
   crs:CropAngle="1.25"
   crs:HasCrop="True"
   crs:HasSettings="True">
   <crs:Look>
    <rdf:Description crs:Name="Provia" crs:HasCrop="False"/>
   </crs:Look>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
"#;

/// A sidecar that Cerno made for a border.
const BORDERED: &str = r##"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
   xmlns:cerno="https://github.com/hwwilliams/cerno/xmp/1.0/"
   cerno:Created="True"
   cerno:BorderColour="#ffffff"
   cerno:BorderWidth="0.04"
   cerno:BorderShape="4:5"
   cerno:BorderLayout="card"
   cerno:BorderText="camera exposure recipe film settings date file"/>
 </rdf:RDF>
</x:xmpmeta>
"##;

/// A border with a layout that Cerno doesn't know, and with one field that holds elements.
const DAMAGED: &str = r##"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
   xmlns:cerno="https://github.com/hwwilliams/cerno/xmp/1.0/"
   cerno:Created="True"
   cerno:BorderColour="#000000"
   cerno:BorderLayout="unknown">
   <cerno:BorderWidth>0.12</cerno:BorderWidth>
   <cerno:BorderShape>even</cerno:BorderShape>
   <cerno:BorderText><rdf:Bag><rdf:li>film</rdf:li></rdf:Bag></cerno:BorderText>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
"##;

/// The seeds, each with the bytes that pick what to write: a delete mark, a move mark with a turn, no
/// mark, a crop alone, no border, and another border.
pub(crate) const SEEDS: [(&str, &[u8], &str); 6] = [
    ("bridge.xmp", &[1], BRIDGE),
    ("digikam.xmp", &[0x29], DIGIKAM),
    ("cernos.xmp", &[0], CERNOS),
    ("lightroom.xmp", &[108], LIGHTROOM),
    ("bordered.xmp", &[1, 0x80], BORDERED),
    ("damaged-border.xmp", &[0, 0x95], DAMAGED),
];

/// Files that broke the fuzz test, by their issue, each with the byte that picks what to
/// write first. Each goes in the corpus, so a run starts from the bugs found before. The unit tests
/// in `cerno-core` hold the smallest file for each bug.
pub(crate) const FOUND: [(&str, &[u8]); 3] = [
    (
        "215-xmlns-prefix.xmp",
        include_bytes!("../found/sidecar/215-xmlns-prefix.xmp"),
    ),
    (
        "215-xml-prefix.xmp",
        include_bytes!("../found/sidecar/215-xml-prefix.xmp"),
    ),
    (
        "216-no-space.xmp",
        include_bytes!("../found/sidecar/216-no-space.xmp"),
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn without_cernos_fields(xml: &str) -> Option<String> {
        let seen = Seen::read(xml)?;
        Some(seen.without_cernos_fields(&seen.added()))
    }

    #[test]
    fn cernos_fields_are_cut_out_and_another_apps_namespace_stays() {
        let left = without_cernos_fields(BRIDGE).unwrap();
        assert!(
            !left.contains("Rating") && !left.contains("Orientation"),
            "{left}"
        );
        // No cerno:AddedXmp says Cerno declared it.
        let attributes = "rdf:about=\"\"\n    xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\"\n   xmp:CreatorTool=\"Bridge\">\n  </rdf:Description>";
        assert!(left.contains(attributes), "{left}");
    }

    #[test]
    fn a_namespace_cerno_added_is_cut_out() {
        let made = with_mark(None, Some(&Mark::Delete)).unwrap().unwrap();
        assert!(!without_cernos_fields(&made).unwrap().contains("xmlns:xmp"));
    }

    #[test]
    fn another_apps_rating_is_read_under_a_delete_mark() {
        assert_eq!(Seen::read(BRIDGE).unwrap().rating().as_deref(), Some("3"));
        assert_eq!(Seen::read(DIGIKAM).unwrap().rating().as_deref(), Some("4"));
    }

    /// Cerno leaves a comment out of a value, so the check has to as well.
    #[test]
    fn a_comment_in_a_rating_isnt_part_of_it() {
        let xml = DIGIKAM.replace("<![CDATA[4]]>", "<![CDATA[4]]><!--four-->");
        assert_ne!(xml, DIGIKAM);
        for pick in 0..=u8::MAX {
            check(&[[pick].as_slice(), xml.as_bytes()].concat());
        }
        assert_eq!(Seen::read(&xml).unwrap().rating().as_deref(), Some("4"));
    }

    #[test]
    fn a_text_that_isnt_xml_has_nothing_to_compare() {
        assert!(Seen::read("<a><b></a>").is_none());
    }

    #[test]
    fn every_mark_turn_crop_and_border_passes_on_each_seed() {
        let straight = LIGHTROOM.replace("CropAngle=\"1.25\"", "CropAngle=\"0\"");
        assert_ne!(straight, LIGHTROOM);
        for xml in SEEDS
            .map(|(_, _, xml)| xml)
            .into_iter()
            .chain([straight.as_str()])
        {
            // Both readers take it, so every check runs.
            fields(xml).unwrap();
            without_cernos_fields(xml).unwrap();
            for pick in 0..=u8::MAX {
                let picks = [pick, 0x80 | (pick / 4)];
                check(&[picks.as_slice(), xml.as_bytes()].concat());
            }
        }
    }

    #[test]
    fn a_turn_that_cant_be_read_stays_until_a_new_one_is_written() {
        let xml = BRIDGE.replace(">6</tiff:Orientation>", ">6'</tiff:Orientation>");
        assert_ne!(xml, BRIDGE);
        assert!(fields(&xml).unwrap().unreadable_turn);
        for pick in 0..=u8::MAX {
            check(&[[pick].as_slice(), xml.as_bytes()].concat());
        }
    }

    #[test]
    fn each_file_found_before_passes() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/found/sidecar");
        let mut files: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        files.sort();
        let mut listed: Vec<&str> = FOUND.iter().map(|(name, _)| *name).collect();
        listed.sort();
        assert_eq!(files, listed, "FOUND lists every file in {dir}");
        for (name, data) in FOUND {
            let text = std::str::from_utf8(&data[1..]).expect(name);
            // Cerno refuses each one, so the check's write is refused too.
            assert!(fields(text).is_err(), "{name}");
            check(data);
        }
    }

    #[test]
    #[should_panic(expected = "every byte outside Cerno's fields stays as it was")]
    fn a_changed_byte_elsewhere_fails() {
        read_back(BRIDGE, Some(&BRIDGE.replace("Bridge", "Bridgf")), false);
    }

    #[test]
    #[should_panic(expected = "another app's rating stays")]
    fn a_lost_rating_fails() {
        // A delete mark that doesn't keep the rating it replaced.
        read_back(
            BRIDGE,
            Some(&BRIDGE.replace("xmp:Rating=\"3\"", "xmp:Rating=\"-1\"")),
            false,
        );
    }

    #[test]
    #[should_panic(expected = "Cerno deletes a sidecar it made once nothing else is in it")]
    fn keeping_an_empty_sidecar_cerno_made_fails() {
        let made = with_mark(None, Some(&Mark::Delete)).unwrap().unwrap();
        let seen = Seen::read(&made).unwrap();
        let cleared = seen.without_cernos_fields(&seen.added());
        read_back(&made, Some(&cleared), true);
    }

    #[test]
    #[should_panic(expected = "Cerno deletes only a sidecar it made that has nothing else in it")]
    fn deleting_another_apps_bare_sidecar_fails() {
        let made = with_mark(None, Some(&Mark::Delete)).unwrap().unwrap();
        read_back(&made.replace("cerno:Created=\"True\"", ""), None, true);
    }

    #[test]
    #[should_panic(expected = "Cerno deletes only a sidecar it made that has nothing else in it")]
    fn deleting_another_apps_sidecar_fails() {
        read_back(BRIDGE, None, true);
    }

    /// The fuzz test starts from a sidecar that's there. Each mark goes in a new one here.
    #[test]
    fn each_mark_reads_back_from_a_new_sidecar() {
        for pick in 0..6 {
            let (mark, ..) = picked(pick);
            let new = with_mark(None, mark.as_ref()).unwrap();
            let read = new.as_deref().map(|xml| fields(xml).unwrap());
            let expected = Fields {
                mark,
                ..Fields::default()
            };
            assert_eq!(read.unwrap_or_default(), expected);
        }
    }
}
