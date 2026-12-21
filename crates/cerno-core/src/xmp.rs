//! Reads and edits the marks in an XMP sidecar's text (D-16). An edit changes only Cerno's own
//! fields and `xmp:Rating`, and leaves every other byte as it was (D-85).

use std::io;
use std::ops::Range;

use quick_xml::XmlVersion;
use quick_xml::escape::{escape, unescape};
use quick_xml::events::{BytesStart, Event};
use quick_xml::reader::Reader;

/// The `cerno:` namespace (D-83).
pub const CERNO_NS: &str = "https://github.com/hwwilliams/cerno/xmp/1.0/";
const XMP_NS: &str = "http://ns.adobe.com/xap/1.0/";
const RDF_NS: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";

/// A photo's mark (D-16). A photo has at most one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mark {
    /// `xmp:Rating -1`, the standard "rejected" rating.
    Delete,
    /// `cerno:MoveTarget`: the target's folder as written in Settings, such as `./picks` (D-41).
    Move(String),
}

/// The fields Cerno reads and writes, by namespace and local name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Rating,
    MoveTarget,
    RatingBefore,
    Created,
}

impl Field {
    const ALL: [Field; 4] = [
        Field::Rating,
        Field::MoveTarget,
        Field::RatingBefore,
        Field::Created,
    ];

    fn ns(self) -> &'static str {
        match self {
            Field::Rating => XMP_NS,
            _ => CERNO_NS,
        }
    }

    fn local(self) -> &'static str {
        match self {
            Field::Rating => "Rating",
            Field::MoveTarget => "MoveTarget",
            Field::RatingBefore => "RatingBefore",
            Field::Created => "Created",
        }
    }

    fn find(ns: &str, local: &str) -> Option<Field> {
        Field::ALL
            .into_iter()
            .find(|f| f.ns() == ns && f.local() == local)
    }
}

/// One place a field is written: as an attribute of an `rdf:Description`, or as a child
/// element holding only text.
#[derive(Debug)]
struct Found {
    field: Field,
    value: String,
    /// The bytes that hold the value, still escaped.
    value_at: Range<usize>,
    /// The bytes to cut to remove the field, with the white space before it.
    whole: Range<usize>,
}

/// What a sidecar holds, as far as Cerno cares.
#[derive(Debug)]
struct Doc {
    found: Vec<Found>,
    /// Properties that belong to other apps, other than `xmp:Rating`.
    others: usize,
    /// Where a new attribute goes: the end of the first `rdf:Description`'s attributes.
    insert_at: usize,
    /// The prefixes bound where new attributes go, innermost last.
    bindings: Vec<(String, String)>,
    /// `xmlns:` attributes on a top-level `rdf:Description` that bind the `cerno:` namespace,
    /// with the white space before them.
    cerno_declared: Vec<Range<usize>>,
}

impl Doc {
    fn get(&self, field: Field) -> Option<&str> {
        self.found
            .iter()
            .find(|f| f.field == field)
            .map(|f| f.value.as_str())
    }

    fn mark(&self) -> Option<Mark> {
        // A move mark wins over a stray rejected rating, since applying a move loses nothing
        // (D-87).
        if let Some(target) = self.get(Field::MoveTarget) {
            return Some(Mark::Move(target.to_owned()));
        }
        (self.get(Field::Rating).map(str::trim) == Some("-1")).then_some(Mark::Delete)
    }
}

/// The mark in a sidecar's text, if it has one.
pub fn mark(xml: &str) -> io::Result<Option<Mark>> {
    Ok(parse(xml)?.mark())
}

fn invalid(what: impl std::fmt::Display) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("not a usable XMP sidecar: {what}"),
    )
}

/// The byte range `part` takes up in `whole`. Events read from a string borrow from it, so
/// their names and values are slices of it.
fn range_in(whole: &str, part: &str) -> Range<usize> {
    let start = (part.as_ptr() as usize).wrapping_sub(whole.as_ptr() as usize);
    assert!(
        start + part.len() <= whole.len(),
        "the slice is outside the text"
    );
    start..start + part.len()
}

/// Steps back from `at` over white space.
fn space_before(xml: &str, at: usize) -> usize {
    at - (xml[..at].len() - xml[..at].trim_end().len())
}

fn parse(xml: &str) -> io::Result<Doc> {
    let mut reader = Reader::from_str(xml);
    let mut scopes: Vec<Vec<(String, String)>> = Vec::new();
    // How deep the open elements are, and the depth of the `rdf:Description` being read.
    let mut depth = 0;
    let mut description: Option<usize> = None;
    let mut doc = Doc {
        found: Vec::new(),
        others: 0,
        insert_at: 0,
        bindings: Vec::new(),
        cerno_declared: Vec::new(),
    };
    let mut seen_description = false;
    loop {
        let before = reader.buffer_position() as usize;
        let event = reader.read_event().map_err(invalid)?;
        let after = reader.buffer_position() as usize;
        match event {
            Event::Start(ref tag) | Event::Empty(ref tag) => {
                let empty = matches!(event, Event::Empty(_));
                scopes.push(declarations(tag)?);
                let name = tag.name();
                let (ns, local) = resolve(&scopes, name.as_ref(), true);
                depth += 1;
                if description.is_some_and(|d| depth == d + 1) {
                    // A property written as a child element.
                    match Field::find(&ns, local) {
                        Some(field) if !empty => {
                            let (value_at, end) = text_until_end(&mut reader)?;
                            let value = unescape(&xml[value_at.clone()]).map_err(invalid)?;
                            doc.found.push(Found {
                                field,
                                value: value.into_owned(),
                                value_at,
                                whole: space_before(xml, before)..end,
                            });
                            scopes.pop();
                            depth -= 1;
                            continue;
                        }
                        Some(_) => {}
                        None => doc.others += 1,
                    }
                } else if description.is_none() && ns == RDF_NS && local == "Description" {
                    // A top-level description. One inside another app's property is part of
                    // that property's value, and its parent counts it already.
                    if !seen_description {
                        seen_description = true;
                        let close = if empty { after - 2 } else { after - 1 };
                        doc.insert_at = space_before(xml, close);
                        doc.bindings = scopes.iter().flatten().cloned().collect();
                    }
                    read_attributes(xml, &scopes, tag, &mut doc)?;
                    if !empty {
                        description = Some(depth);
                    }
                }
                if empty {
                    scopes.pop();
                    depth -= 1;
                }
            }
            Event::End(_) => {
                if description == Some(depth) {
                    description = None;
                }
                scopes.pop();
                depth -= 1;
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if !seen_description {
        return Err(invalid("it has no rdf:Description"));
    }
    Ok(doc)
}

/// The namespaces a start tag declares, as prefix and URI. The default namespace has an empty
/// prefix.
fn declarations(tag: &BytesStart) -> io::Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    for attr in tag.attributes() {
        let attr = attr.map_err(invalid)?;
        let key = attr.key.as_ref();
        let prefix = match key {
            "xmlns" => "",
            _ => match key.strip_prefix("xmlns:") {
                Some(p) => p,
                None => continue,
            },
        };
        out.push((prefix.to_owned(), value(&attr)?));
    }
    Ok(out)
}

/// Splits a name into its namespace URI and local name. An attribute with no prefix has no
/// namespace, while an element takes the default one.
fn resolve<'n>(
    scopes: &[Vec<(String, String)>],
    name: &'n str,
    element: bool,
) -> (String, &'n str) {
    let (prefix, local) = match name.split_once(':') {
        Some(split) => split,
        None if element => ("", name),
        None => return (String::new(), name),
    };
    let uri = scopes
        .iter()
        .rev()
        .flatten()
        .find(|(p, _)| p == prefix)
        .map(|(_, uri)| uri.clone())
        .unwrap_or_default();
    (uri, local)
}

/// An attribute's value, with its entities replaced.
fn value(attr: &quick_xml::events::attributes::Attribute) -> io::Result<String> {
    Ok(attr
        .normalized_value(XmlVersion::Implicit1_0)
        .map_err(invalid)?
        .into_owned())
}

/// Reads the attributes of an `rdf:Description`: Cerno's fields, and how many belong to others.
fn read_attributes(
    xml: &str,
    scopes: &[Vec<(String, String)>],
    tag: &BytesStart,
    doc: &mut Doc,
) -> io::Result<()> {
    for attr in tag.attributes() {
        let attr = attr.map_err(invalid)?;
        let key = attr.key.as_ref();
        if key == "xmlns" || key.starts_with("xmlns:") {
            if key.starts_with("xmlns:") && value(&attr)? == CERNO_NS {
                let start = space_before(xml, range_in(xml, key).start);
                doc.cerno_declared
                    .push(start..range_in(xml, &attr.value).end + 1);
            }
            continue;
        }
        let (ns, local) = resolve(scopes, key, false);
        if ns == RDF_NS {
            continue;
        }
        let Some(field) = Field::find(&ns, local) else {
            doc.others += 1;
            continue;
        };
        let value_at = range_in(xml, &attr.value);
        // Past the closing quote.
        let end = value_at.end + 1;
        let start = space_before(xml, range_in(xml, key).start);
        doc.found.push(Found {
            field,
            value: value(&attr)?,
            value_at,
            whole: start..end,
        });
    }
    Ok(())
}

/// Reads a property element's text up to its end tag. Returns the text's bytes and where the
/// end tag ends. Cerno's fields and `xmp:Rating` only ever hold text.
fn text_until_end(reader: &mut Reader<&[u8]>) -> io::Result<(Range<usize>, usize)> {
    let start = reader.buffer_position() as usize;
    loop {
        let before = reader.buffer_position() as usize;
        match reader.read_event().map_err(invalid)? {
            Event::Text(_) | Event::GeneralRef(_) => {}
            Event::End(_) => return Ok((start..before, reader.buffer_position() as usize)),
            _ => {
                return Err(invalid(format!(
                    "the field at byte {before} holds more than text"
                )));
            }
        }
    }
}

/// A sidecar's text with `mark` in place of its old mark, or `None` when Cerno should delete
/// the file. `xml` is the sidecar's text, or `None` when there's no sidecar yet.
///
/// A delete mark keeps another app's rating in `cerno:RatingBefore`, and clearing it puts the
/// rating back (D-84). A sidecar Cerno creates carries `cerno:Created`, and is deleted once
/// nothing else is left in it (D-42, D-88).
pub fn with_mark(xml: Option<&str>, mark: Option<&Mark>) -> io::Result<Option<String>> {
    let Some(xml) = xml else {
        if mark.is_none() {
            return Ok(None);
        }
        return with_mark_in(NEW_SIDECAR, true, mark).map(Some);
    };
    let created = parse(xml)?.get(Field::Created).is_some();
    let new = with_mark_in(xml, created, mark)?;
    if created && mark.is_none() {
        let left = parse(&new)?;
        if left.others == 0 && left.found.is_empty() {
            return Ok(None);
        }
    }
    Ok(Some(new))
}

/// The sidecar Cerno writes when a photo has none, before its fields go in.
const NEW_SIDECAR: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""/>
 </rdf:RDF>
</x:xmpmeta>
"#;

fn with_mark_in(xml: &str, created: bool, mark: Option<&Mark>) -> io::Result<String> {
    let doc = parse(xml)?;
    let rating = doc.get(Field::Rating).map(str::to_owned);
    let before = doc.get(Field::RatingBefore).map(str::to_owned);
    let rejected = rating.as_deref().map(str::trim) == Some("-1");
    // The rating without a delete mark: the one kept from before it, or none.
    let unmarked = if rejected {
        before.clone()
    } else {
        rating.clone()
    };
    let (rating, before, target) = match mark {
        None => (unmarked, None, None),
        Some(Mark::Delete) if rejected => (rating, before, None),
        Some(Mark::Delete) => (Some("-1".to_owned()), unmarked, None),
        Some(Mark::Move(t)) => (unmarked, None, Some(t.clone())),
    };
    // `cerno:Created` stays only while the photo has a mark, like Cerno's other fields.
    let mut values = [
        (
            Field::Created,
            (created && mark.is_some()).then(|| "True".to_owned()),
        ),
        (Field::Rating, rating),
        (Field::RatingBefore, before),
        (Field::MoveTarget, target),
    ];
    // With no `cerno:` field left, the namespace declaration goes too.
    let cerno_left = values
        .iter()
        .any(|(f, v)| f.ns() == CERNO_NS && v.is_some());
    // A field written the same way stays untouched, so an edit changes as little as it can.
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    if !cerno_left {
        edits.extend(
            doc.cerno_declared
                .iter()
                .map(|at| (at.clone(), String::new())),
        );
    }
    let mut inserts = String::new();
    let mut declared: Vec<(String, String)> = doc.bindings.clone();
    for (field, value) in &mut values {
        let mut found = doc.found.iter().filter(|f| f.field == *field);
        match (found.next(), value.take()) {
            (Some(first), Some(v)) => {
                if first.value != v {
                    edits.push((first.value_at.clone(), escape(&v).into_owned()));
                }
            }
            (Some(first), None) => edits.push((first.whole.clone(), String::new())),
            (None, Some(v)) => {
                let prefix = prefix_for(field.ns(), &mut declared, &mut inserts);
                inserts.push_str(&format!(
                    "\n   {prefix}:{}=\"{}\"",
                    field.local(),
                    escape(&v)
                ));
            }
            (None, None) => {}
        }
        // Only the first copy of a field counts. Any others go.
        edits.extend(found.map(|f| (f.whole.clone(), String::new())));
    }
    if !inserts.is_empty() {
        edits.push((doc.insert_at..doc.insert_at, inserts));
    }
    edits.sort_by_key(|(at, _)| std::cmp::Reverse(at.start));
    let mut out = xml.to_owned();
    for (at, text) in edits {
        out.replace_range(at, &text);
    }
    Ok(out)
}

/// The prefix bound to `ns` where new attributes go. Declares one when there's none, using the
/// usual prefix unless something else holds it.
fn prefix_for(ns: &str, declared: &mut Vec<(String, String)>, inserts: &mut String) -> String {
    if let Some((p, _)) = declared
        .iter()
        .rev()
        .find(|(p, uri)| uri == ns && !p.is_empty())
    {
        return p.clone();
    }
    let usual = if ns == XMP_NS { "xmp" } else { "cerno" };
    let taken = |p: &str| declared.iter().any(|(q, _)| q == p);
    let prefix = std::iter::once(usual.to_owned())
        .chain((1..).map(|n| format!("{usual}{n}")))
        .find(|p| !taken(p))
        .expect("some prefix is free");
    inserts.push_str(&format!("\n   xmlns:{prefix}=\"{ns}\""));
    declared.push((prefix.clone(), ns.to_owned()));
    prefix
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shaped like a sidecar from Adobe Bridge: a packet wrapper, attributes on separate lines,
    /// and structured values, one with a description of its own.
    const BRIDGE: &str = r#"<?xpacket begin="﻿" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="Adobe XMP Core 7.0">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:xmpMM="http://ns.adobe.com/xap/1.0/mm/"
    xmlns:stEvt="http://ns.adobe.com/xap/1.0/sType/ResourceEvent#"
    xmlns:dc="http://purl.org/dc/elements/1.1/"
   xmp:Rating="3"
   xmp:ModifyDate="2026-12-20T13:25:48+01:00">
   <xmpMM:History>
    <rdf:Seq>
     <rdf:li>
      <rdf:Description stEvt:action="saved" stEvt:when="2026-12-20T13:30:00+01:00"/>
     </rdf:li>
    </rdf:Seq>
   </xmpMM:History>
   <dc:subject>
    <rdf:Bag>
     <rdf:li>harbour</rdf:li>
    </rdf:Bag>
   </dc:subject>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>
"#;

    /// Shaped like a sidecar from digiKam: properties as child elements, the rating after
    /// structured values, one with a description of its own.
    fn digikam(rating: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="XMP Core 4.4.0-Exiv2">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:digiKam="http://www.digikam.org/ns/1.0/"
    xmlns:xmpMM="http://ns.adobe.com/xap/1.0/mm/"
    xmlns:stEvt="http://ns.adobe.com/xap/1.0/sType/ResourceEvent#">
   <xmpMM:History>
    <rdf:Seq>
     <rdf:li>
      <rdf:Description>
       <stEvt:action>saved</stEvt:action>
      </rdf:Description>
     </rdf:li>
    </rdf:Seq>
   </xmpMM:History>
   <digiKam:TagsList>
    <rdf:Seq>
     <rdf:li>Places/Harbour</rdf:li>
    </rdf:Seq>
   </digiKam:TagsList>
   <xmp:Rating>{rating}</xmp:Rating>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
"#
        )
    }

    fn mark_of(xml: &str) -> Option<Mark> {
        mark(xml).unwrap()
    }

    fn set(xml: &str, m: Option<Mark>) -> Option<String> {
        with_mark(Some(xml), m.as_ref()).unwrap()
    }

    fn moved(target: &str) -> Option<Mark> {
        Some(Mark::Move(target.into()))
    }

    #[test]
    fn reads_a_move_mark_written_by_cerno() {
        let xml = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:cerno="https://github.com/hwwilliams/cerno/xmp/1.0/"
    cerno:Created="True"
    cerno:MoveTarget="./picks"/>
 </rdf:RDF>
</x:xmpmeta>"#;
        assert_eq!(mark_of(xml), moved("./picks"));
    }

    #[test]
    fn reads_a_rejected_rating_written_as_an_element() {
        assert_eq!(mark_of(&digikam("-1")), Some(Mark::Delete));
        assert_eq!(mark_of(&digikam("2")), None);
    }

    #[test]
    fn reads_a_rating_under_the_old_xap_prefix() {
        let xml = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:xap="http://ns.adobe.com/xap/1.0/" xap:Rating="-1"/></rdf:RDF></x:xmpmeta>"#;
        assert_eq!(mark_of(xml), Some(Mark::Delete));
    }

    #[test]
    fn another_apps_rating_is_no_mark() {
        assert_eq!(mark_of(BRIDGE), None);
    }

    #[test]
    fn a_move_mark_wins_over_a_rejected_rating() {
        let both = BRIDGE.replace(
            r#"xmp:Rating="3""#,
            r#"xmp:Rating="-1" xmlns:cerno="https://github.com/hwwilliams/cerno/xmp/1.0/" cerno:MoveTarget="./picks""#,
        );
        assert_eq!(mark_of(&both), moved("./picks"));
    }

    #[test]
    fn text_that_isnt_a_sidecar_is_an_error() {
        for xml in ["<x:xmpmeta/>", "<rdf:Description", "not xml at all"] {
            let err = mark(xml).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{xml}");
        }
    }

    #[test]
    fn no_mark_and_no_sidecar_makes_no_sidecar() {
        assert_eq!(with_mark(None, None).unwrap(), None);
    }

    #[test]
    fn a_new_sidecar_holds_the_mark_and_goes_once_it_is_cleared() {
        for m in [Mark::Delete, Mark::Move("./picks".into())] {
            let xml = with_mark(None, Some(&m)).unwrap().unwrap();
            assert!(xml.contains(r#"cerno:Created="True""#), "{xml}");
            assert_eq!(mark_of(&xml), Some(m));
            assert_eq!(set(&xml, None), None);
        }
    }

    #[test]
    fn marking_then_clearing_gives_back_another_apps_bytes() {
        for original in [BRIDGE.to_owned(), digikam("2")] {
            for m in [Mark::Delete, Mark::Move("./picks".into())] {
                let marked = set(&original, Some(m.clone())).unwrap();
                assert_eq!(mark_of(&marked), Some(m));
                assert!(!marked.contains("cerno:Created"), "{marked}");
                assert_eq!(set(&marked, None).as_deref(), Some(original.as_str()));
            }
        }
    }

    #[test]
    fn a_delete_mark_keeps_the_old_rating_and_a_move_mark_puts_it_back() {
        let deleted = set(BRIDGE, Some(Mark::Delete)).unwrap();
        assert!(deleted.contains(r#"xmp:Rating="-1""#), "{deleted}");
        assert!(deleted.contains(r#"cerno:RatingBefore="3""#), "{deleted}");
        let moved_to = set(&deleted, moved("./picks")).unwrap();
        assert!(moved_to.contains(r#"xmp:Rating="3""#), "{moved_to}");
        assert!(!moved_to.contains("RatingBefore"), "{moved_to}");
        assert_eq!(mark_of(&moved_to), moved("./picks"));
    }

    #[test]
    fn clearing_another_apps_rejected_rating_keeps_its_sidecar() {
        let rejected = digikam("-1");
        let cleared = set(&rejected, None).unwrap();
        assert!(!cleared.contains("xmp:Rating"), "{cleared}");
        assert!(cleared.contains("Places/Harbour"), "{cleared}");
        assert_eq!(mark_of(&cleared), None);
    }

    #[test]
    fn a_sidecar_cerno_made_stays_once_another_app_adds_to_it() {
        let ours = with_mark(None, moved("./picks").as_ref()).unwrap().unwrap();
        let shared = ours.replace(
            r#"rdf:about="""#,
            r#"rdf:about="" xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/" photoshop:Urgency="1""#,
        );
        let cleared = set(&shared, None).unwrap();
        assert!(cleared.contains(r#"photoshop:Urgency="1""#), "{cleared}");
        assert!(!cleared.contains("cerno"), "{cleared}");
    }

    #[test]
    fn values_are_escaped_and_read_back() {
        let target = "./a & <b> \"c\"";
        let xml = with_mark(None, moved(target).as_ref()).unwrap().unwrap();
        assert_eq!(mark_of(&xml), moved(target));
    }

    #[test]
    fn a_field_written_twice_keeps_one_copy() {
        let xml = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"
   xmlns:cerno="https://github.com/hwwilliams/cerno/xmp/1.0/">
  <rdf:Description rdf:about="" cerno:MoveTarget="./a"/>
  <rdf:Description rdf:about="">
   <cerno:MoveTarget>./b</cerno:MoveTarget>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#;
        assert_eq!(mark_of(xml), moved("./a"));
        let changed = set(xml, moved("./c")).unwrap();
        assert_eq!(changed.matches("MoveTarget").count(), 1, "{changed}");
        assert_eq!(mark_of(&changed), moved("./c"));
    }
}
