//! Reads and edits the mark (D-16), turn (D-105), crop (D-04) and border (D-56) in an XMP sidecar's
//! text. An edit changes only Cerno's own fields, `xmp:Rating`, `tiff:Orientation` and the crop's
//! `crs:` fields, and leaves every other byte as it was (D-85).

use std::io;
use std::ops::Range;

use quick_xml::XmlVersion;
use quick_xml::escape::{escape, unescape};
use quick_xml::events::{BytesStart, Event};
use quick_xml::reader::Reader;

use crate::border::Border;
use crate::crop::{Crop, SavedCrop};

/// The `cerno:` namespace (D-83).
pub const CERNO_NS: &str = "https://github.com/hwwilliams/cerno/xmp/1.0/";
const XMP_NS: &str = "http://ns.adobe.com/xap/1.0/";
const TIFF_NS: &str = "http://ns.adobe.com/tiff/1.0/";
/// Adobe Camera Raw's settings, which hold the crop.
const CRS_NS: &str = "http://ns.adobe.com/camera-raw-settings/1.0/";
const RDF_NS: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
/// The namespace the `xml` prefix always has, as in `xml:lang`.
const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
const BOM: char = '\u{feff}';

/// A photo's mark (D-16). A photo has at most one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mark {
    /// `xmp:Rating -1`, the standard "rejected" rating.
    Delete,
    /// `cerno:MoveTarget`: the target's folder as written in Settings, such as `./picks` (D-41).
    Move(String),
}

/// What Cerno reads from a sidecar.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Fields {
    pub mark: Option<Mark>,
    /// The photo's EXIF orientation, from 1 to 8 (D-105).
    pub orientation: Option<u16>,
    /// Whether the sidecar holds a `tiff:Orientation` that isn't a number from 1 to 8.
    pub unreadable_turn: bool,
    pub crop: Option<SavedCrop>,
    pub border: Option<Border>,
}

/// The fields Cerno reads and writes, by namespace and local name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Rating,
    MoveTarget,
    RatingBefore,
    Created,
    AddedXmp,
    AddedTiff,
    AddedCrs,
    Orientation,
    HasCrop,
    CropLeft,
    CropTop,
    CropRight,
    CropBottom,
    CropAngle,
    BorderColour,
    BorderWidth,
    BorderShape,
    BorderLayout,
    BorderText,
}

impl Field {
    const ALL: [Field; 19] = [
        Field::Rating,
        Field::MoveTarget,
        Field::RatingBefore,
        Field::Created,
        Field::AddedXmp,
        Field::AddedTiff,
        Field::AddedCrs,
        Field::Orientation,
        Field::HasCrop,
        Field::CropLeft,
        Field::CropTop,
        Field::CropRight,
        Field::CropBottom,
        Field::CropAngle,
        Field::BorderColour,
        Field::BorderWidth,
        Field::BorderShape,
        Field::BorderLayout,
        Field::BorderText,
    ];

    /// The crop's edges, in the order `Crop::edges` gives them.
    const EDGES: [Field; 4] = [
        Field::CropLeft,
        Field::CropTop,
        Field::CropRight,
        Field::CropBottom,
    ];

    /// Every field of the crop.
    const CROP: [Field; 6] = [
        Field::HasCrop,
        Field::CropLeft,
        Field::CropTop,
        Field::CropRight,
        Field::CropBottom,
        Field::CropAngle,
    ];

    /// The border's fields, in the order they are written.
    const BORDER: [Field; 5] = [
        Field::BorderColour,
        Field::BorderWidth,
        Field::BorderShape,
        Field::BorderLayout,
        Field::BorderText,
    ];

    fn ns(self) -> &'static str {
        match self {
            Field::Rating => XMP_NS,
            Field::Orientation => TIFF_NS,
            Field::HasCrop
            | Field::CropLeft
            | Field::CropTop
            | Field::CropRight
            | Field::CropBottom
            | Field::CropAngle => CRS_NS,
            Field::MoveTarget
            | Field::RatingBefore
            | Field::Created
            | Field::AddedXmp
            | Field::AddedTiff
            | Field::AddedCrs
            | Field::BorderColour
            | Field::BorderWidth
            | Field::BorderShape
            | Field::BorderLayout
            | Field::BorderText => CERNO_NS,
        }
    }

    fn local(self) -> &'static str {
        match self {
            Field::Rating => "Rating",
            Field::MoveTarget => "MoveTarget",
            Field::RatingBefore => "RatingBefore",
            Field::Created => "Created",
            Field::AddedXmp => "AddedXmp",
            Field::AddedTiff => "AddedTiff",
            Field::AddedCrs => "AddedCrs",
            Field::Orientation => "Orientation",
            Field::HasCrop => "HasCrop",
            Field::CropLeft => "CropLeft",
            Field::CropTop => "CropTop",
            Field::CropRight => "CropRight",
            Field::CropBottom => "CropBottom",
            Field::CropAngle => "CropAngle",
            Field::BorderColour => "BorderColour",
            Field::BorderWidth => "BorderWidth",
            Field::BorderShape => "BorderShape",
            Field::BorderLayout => "BorderLayout",
            Field::BorderText => "BorderText",
        }
    }

    fn find(ns: &str, local: &str) -> Option<Field> {
        Field::ALL
            .into_iter()
            .find(|f| f.local() == local && f.ns() == ns)
    }
}

/// The namespaces Cerno declares for the standard fields, each with the flag that says it did (D-90).
const ADDED: [(&str, Field); 3] = [
    (XMP_NS, Field::AddedXmp),
    (TIFF_NS, Field::AddedTiff),
    (CRS_NS, Field::AddedCrs),
];

/// One place a field is written: as an attribute of an `rdf:Description`, or as a child
/// element holding only text.
#[derive(Debug)]
struct Found {
    field: Field,
    value: String,
    /// The bytes that hold the value, still escaped. An empty element has none.
    value_at: Option<Range<usize>>,
    in_attribute: bool,
    /// Whether it's in the first description, where the namespaces Cerno declares reach.
    in_first: bool,
    /// The bytes to cut to remove the field, with the white space before it.
    whole: Range<usize>,
}

/// How many names use the namespace `ns`.
#[derive(Debug)]
struct Uses {
    ns: String,
    all: usize,
    /// Those in the first description and the elements inside it.
    in_first: usize,
}

/// What a sidecar holds, as far as Cerno cares. Offsets count from after any byte order mark.
#[derive(Debug)]
struct Doc {
    found: Vec<Found>,
    /// Where a new attribute goes: the end of the first `rdf:Description`'s attributes.
    insert_at: usize,
    /// The prefixes bound where new attributes go, innermost last.
    bindings: Vec<(String, String)>,
    /// `xmlns:` attributes that Cerno may have added, by namespace URI, with the white space before
    /// them: those on the first top-level description, and any other of its own namespace.
    declared: Vec<(String, Range<usize>)>,
    /// How many element and attribute names use each namespace, Cerno's fields included.
    uses: Vec<Uses>,
    /// The line end new lines take: the file's own.
    newline: &'static str,
}

impl Doc {
    /// The first copy of `field`, the only one that counts.
    fn first(&self, field: Field) -> Option<&Found> {
        self.found.iter().find(|f| f.field == field)
    }

    fn get(&self, field: Field) -> Option<&str> {
        self.first(field).map(|f| f.value.as_str())
    }

    fn mark(&self) -> Option<Mark> {
        // A move mark wins over a stray rejected rating, since applying a move loses nothing
        // (D-87).
        if let Some(target) = self.get(Field::MoveTarget).filter(|t| !t.trim().is_empty()) {
            return Some(Mark::Move(target.to_owned()));
        }
        (self.get(Field::Rating).map(str::trim) == Some("-1")).then_some(Mark::Delete)
    }

    fn orientation(&self) -> Option<u16> {
        let value = self.get(Field::Orientation)?.trim().parse().ok()?;
        (1..=8).contains(&value).then_some(value)
    }

    /// Whether another app has switched the crop off (`crs:HasCrop="False"`).
    fn crop_is_off(&self) -> bool {
        self.get(Field::HasCrop).map(str::trim) == Some("False")
    }

    /// The crop. One that another app has switched off counts as none.
    fn crop(&self) -> Option<SavedCrop> {
        let is_there = !self.crop_is_off() && self.has_any(&Field::CROP);
        is_there.then(|| self.readable_crop().unwrap_or(SavedCrop::Damaged))
    }

    /// The crop, when it can be read. A tilted one comes back as `Tilted`, which Cerno leaves as it is and
    /// doesn't apply (D-184).
    fn readable_crop(&self) -> Option<SavedCrop> {
        if !self.flag(Field::HasCrop) {
            return None;
        }
        let number = |field| {
            let number = self.get(field)?.trim().parse::<f64>().ok();
            number.filter(|number| number.is_finite())
        };
        let [left, top, right, bottom] = Field::EDGES.map(number);
        let edges = [left?, top?, right?, bottom?];
        // An app that doesn't tilt crops may leave the angle out. The edges aren't compared before this,
        // since they're two corners of a tilted crop, and a steep tilt can put either one on the left.
        if self.get(Field::CropAngle).is_some() && number(Field::CropAngle)? != 0.0 {
            return Some(SavedCrop::Tilted);
        }
        Crop::new(edges).map(SavedCrop::Straight)
    }

    /// Whether the sidecar holds something in these fields, whatever it is.
    fn has_any(&self, fields: &[Field]) -> bool {
        fields.iter().any(|field| self.get(*field).is_some())
    }

    fn border(&self) -> Option<Border> {
        let [colour, width, shape, layout, text] =
            Field::BORDER.map(|field| self.get(field).map(str::trim));
        Border::from_values([colour?, width?, shape?, layout?, text?])
    }

    fn fields(&self) -> Fields {
        let orientation = self.orientation();
        Fields {
            mark: self.mark(),
            orientation,
            unreadable_turn: self.get(Field::Orientation).is_some() && orientation.is_none(),
            crop: self.crop(),
            border: self.border(),
        }
    }

    /// Whether the flag `field` is set.
    fn flag(&self, field: Field) -> bool {
        self.get(field).map(str::trim) == Some("True")
    }

    /// Whether giving `field` a value takes a new attribute whose namespace has no prefix yet.
    fn declares(&self, field: Field) -> bool {
        self.first(field).is_none_or(|f| f.value_at.is_none())
            && bound_prefix(field.ns(), &self.bindings).is_none()
    }

    fn count_use(&mut self, ns: &str, in_first: bool) {
        let at = self.uses.iter().position(|uses| uses.ns == ns);
        let at = at.unwrap_or_else(|| {
            self.uses.push(Uses {
                ns: ns.to_owned(),
                all: 0,
                in_first: 0,
            });
            self.uses.len() - 1
        });
        self.uses[at].all += 1;
        self.uses[at].in_first += usize::from(in_first);
    }

    /// Names in `ns` other than the fields Cerno writes, where a declaration of Cerno's reaches. That's
    /// the first description, or any for its own namespace.
    fn other_uses(&self, ns: &str) -> usize {
        let anywhere = ns == CERNO_NS;
        let uses = self.uses.iter().find(|uses| uses.ns == ns);
        let uses = uses.map_or(0, |uses| if anywhere { uses.all } else { uses.in_first });
        let ours = self.found.iter().filter(|f| f.field.ns() == ns);
        uses.saturating_sub(ours.filter(|f| anywhere || f.in_first).count())
    }
}

/// Splits off a byte order mark. quick-xml skips one without counting it in its positions, so
/// the text it reads must start after it.
fn split_bom(xml: &str) -> (&str, &str) {
    match xml.strip_prefix(BOM) {
        Some(body) => (&xml[..BOM.len_utf8()], body),
        None => ("", xml),
    }
}

/// The mark in a sidecar's text, if it has one.
pub fn mark(xml: &str) -> io::Result<Option<Mark>> {
    Ok(parse(split_bom(xml).1)?.mark())
}

/// Everything Cerno reads from a sidecar's text.
pub fn fields(xml: &str) -> io::Result<Fields> {
    Ok(parse(split_bom(xml).1)?.fields())
}

/// The photo's EXIF orientation in a sidecar's text, from 1 to 8, if it has one (D-105).
pub fn orientation(xml: &str) -> io::Result<Option<u16>> {
    Ok(parse(split_bom(xml).1)?.orientation())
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
    let start = (part.as_ptr() as usize)
        .checked_sub(whole.as_ptr() as usize)
        .filter(|s| s.checked_add(part.len()).is_some_and(|e| e <= whole.len()))
        .expect("the slice lies inside the text");
    start..start + part.len()
}

/// Steps back from `at` over XML white space.
fn space_before(xml: &str, at: usize) -> usize {
    xml[..at].trim_end_matches([' ', '\t', '\r', '\n']).len()
}

fn parse(xml: &str) -> io::Result<Doc> {
    // The reader skips a byte order mark without counting its bytes, which would put every edit
    // in the wrong place. Only one may start the file, and the caller has taken it off.
    if xml.starts_with(BOM) {
        return Err(invalid("it has a second byte order mark"));
    }
    check_well_formed(xml)?;
    let mut reader = Reader::from_str(xml);
    let mut scopes: Vec<Vec<(String, String)>> = Vec::new();
    // How deep the open elements are, and the depth of the `rdf:Description` being read.
    let mut depth = 0;
    let mut description: Option<usize> = None;
    // Whether that's the first one.
    let mut in_first = false;
    let mut doc = Doc {
        found: Vec::new(),
        insert_at: 0,
        bindings: Vec::new(),
        declared: Vec::new(),
        uses: Vec::new(),
        newline: if xml.contains("\r\n") { "\r\n" } else { "\n" },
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
                let (ns, local) = resolve(&scopes, name.as_ref(), true)?;
                let is_description =
                    description.is_none() && ns == RDF_NS && local == "Description";
                in_first |= is_description && !seen_description;
                doc.count_use(&ns, in_first);
                count_attribute_uses(&scopes, tag, in_first, &mut doc)?;
                depth += 1;
                if description.is_some_and(|d| depth == d + 1) {
                    // A property written as a child element.
                    let field = Field::find(&ns, local).filter(|field| {
                        // A border field that holds elements isn't one that Cerno wrote. It stays as
                        // it is, and the rest of the sidecar is read.
                        empty
                            || !Field::BORDER.contains(field)
                            || text_until_end(&mut reader.clone(), xml).is_ok()
                    });
                    if let Some(field) = field {
                        let (value, value_at, end) = if empty {
                            (String::new(), None, after)
                        } else {
                            let (value, at, end) = text_until_end(&mut reader, xml)?;
                            (value, Some(at), end)
                        };
                        doc.found.push(Found {
                            field,
                            value,
                            value_at,
                            in_attribute: false,
                            in_first,
                            whole: space_before(xml, before)..end,
                        });
                        scopes.pop();
                        depth -= 1;
                        continue;
                    }
                } else if is_description {
                    // A top-level description. One inside another app's property is part of
                    // that property's value, and its parent counts it already.
                    let first = !seen_description;
                    if first {
                        seen_description = true;
                        let close = if empty { after - 2 } else { after - 1 };
                        doc.insert_at = space_before(xml, close);
                        doc.bindings = scopes.iter().flatten().cloned().collect();
                    }
                    read_attributes(xml, &scopes, tag, first, &mut doc)?;
                    if !empty {
                        description = Some(depth);
                    } else {
                        in_first = false;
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
                    in_first = false;
                }
                scopes.pop();
                depth -= 1;
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if depth != 0 {
        return Err(invalid("an element is never closed"));
    }
    if !seen_description {
        return Err(invalid("it has no rdf:Description"));
    }
    Ok(doc)
}

/// Refuses text that isn't well-formed XML. quick-xml reads some of it anyway, such as two
/// attributes with no space between them, and Cerno's edit could then leave a file that no reader
/// takes, Cerno included (#216). roxmltree is strict about XML, so the text has to pass it first.
///
/// It also refuses a DTD. The entities a DTD declares would expand for other readers, but not for
/// Cerno's, so the two could read different fields.
fn check_well_formed(xml: &str) -> io::Result<()> {
    roxmltree::Document::parse(xml)
        .map(drop)
        .map_err(|e| invalid(format_args!("it isn't well-formed XML: {e}")))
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
        if key != "xmlns" && !is_name_part(prefix) {
            return Err(invalid(format_args!("{key} declares no usable prefix")));
        }
        // XML never lets a sidecar declare the prefix `xmlns`, but roxmltree doesn't check it.
        // Cerno would write its fields with that prefix, and `xmlns:MoveTarget` reads as a
        // declaration, not a field (#215). roxmltree refuses XML's other reserved bindings.
        if prefix == "xmlns" {
            return Err(invalid("it declares the prefix xmlns, which XML reserves"));
        }
        out.push((prefix.to_owned(), value(&attr)?));
    }
    Ok(out)
}

/// Whether `part` can be a prefix or a local name: not empty, and with no colon in it. Cerno
/// writes its fields with the prefix a sidecar declares, so a prefix like `a:b` would give it
/// names it can't read back.
fn is_name_part(part: &str) -> bool {
    !part.is_empty() && !part.contains(':')
}

fn is_declaration(key: &str) -> bool {
    key == "xmlns" || key.starts_with("xmlns:")
}

/// Counts the namespaces a tag's attributes use.
fn count_attribute_uses(
    scopes: &[Vec<(String, String)>],
    tag: &BytesStart,
    in_first: bool,
    doc: &mut Doc,
) -> io::Result<()> {
    for attr in tag.attributes() {
        let attr = attr.map_err(invalid)?;
        if !is_declaration(attr.key.as_ref()) {
            doc.count_use(&resolve(scopes, attr.key.as_ref(), false)?.0, in_first);
        }
    }
    Ok(())
}

/// Splits a name into its namespace URI and local name. An attribute with no prefix has no
/// namespace, while an element takes the default one. A prefix nothing declares is an error:
/// declaring it later would give the name a namespace, and could make two attributes the same.
fn resolve<'n>(
    scopes: &[Vec<(String, String)>],
    name: &'n str,
    element: bool,
) -> io::Result<(String, &'n str)> {
    let (prefix, local) = match name.split_once(':') {
        Some((prefix, local)) if is_name_part(prefix) && is_name_part(local) => (prefix, local),
        Some(_) => return Err(invalid(format_args!("{name} isn't a usable name"))),
        None if element => ("", name),
        None => return Ok((String::new(), name)),
    };
    if prefix == "xml" {
        return Ok((XML_NS.to_owned(), local));
    }
    let uri = scopes.iter().rev().flatten().find(|(p, _)| p == prefix);
    match uri {
        Some((_, uri)) => Ok((uri.clone(), local)),
        // An element with no prefix and no default namespace has no namespace.
        None if prefix.is_empty() => Ok((String::new(), local)),
        None => Err(invalid(format_args!("the prefix of {name} isn't declared"))),
    }
}

/// An attribute's value, with its entities replaced.
fn value(attr: &quick_xml::events::attributes::Attribute) -> io::Result<String> {
    Ok(attr
        .normalized_value(XmlVersion::Implicit1_0)
        .map_err(invalid)?
        .into_owned())
}

/// Reads the attributes of an `rdf:Description`: Cerno's fields and the namespaces it declares.
/// `first` says it's the first one, where Cerno's go.
fn read_attributes(
    xml: &str,
    scopes: &[Vec<(String, String)>],
    tag: &BytesStart,
    first: bool,
    doc: &mut Doc,
) -> io::Result<()> {
    for attr in tag.attributes() {
        let attr = attr.map_err(invalid)?;
        let key = attr.key.as_ref();
        let start = space_before(xml, range_in(xml, key).start);
        let value_at = range_in(xml, &attr.value);
        // Past the closing quote.
        let whole = start..value_at.end + 1;
        if is_declaration(key) {
            let uri = value(&attr)?;
            // Cerno never declares a default namespace.
            if uri == CERNO_NS || (first && key != "xmlns") {
                doc.declared.push((uri, whole));
            }
            continue;
        }
        let (ns, local) = resolve(scopes, key, false)?;
        // RDF's structural attributes say which resource this is. Any other is a property,
        // such as `rdf:type`, and belongs to another app.
        if ns == RDF_NS && ["about", "ID", "nodeID", "parseType"].contains(&local) {
            continue;
        }
        let Some(field) = Field::find(&ns, local) else {
            continue;
        };
        doc.found.push(Found {
            field,
            value: value(&attr)?,
            value_at: Some(value_at),
            in_attribute: true,
            in_first: first,
            whole,
        });
    }
    Ok(())
}

/// Reads a property element's content up to its end tag. Returns the text, the bytes that
/// hold it, and where the end tag ends. The fields Cerno writes only ever hold text, which may come
/// in CDATA sections and around comments.
fn text_until_end(
    reader: &mut Reader<&[u8]>,
    xml: &str,
) -> io::Result<(String, Range<usize>, usize)> {
    let start = reader.buffer_position() as usize;
    let mut text = String::new();
    loop {
        let before = reader.buffer_position() as usize;
        let event = reader.read_event().map_err(invalid)?;
        let after = reader.buffer_position() as usize;
        match event {
            // Line ends are made LF before references are replaced, so `&#13;` stays a CR.
            Event::Text(_) | Event::GeneralRef(_) => {
                let raw = lf(&xml[before..after]);
                text.push_str(&unescape(&raw).map_err(invalid)?);
            }
            // The section's text, inside `<![CDATA[` and `]]>`.
            Event::CData(_) => text.push_str(&lf(&xml[before + 9..after - 3])),
            Event::Comment(_) | Event::PI(_) => {}
            Event::End(_) => return Ok((text, start..before, after)),
            _ => {
                return Err(invalid(format!(
                    "the field at byte {before} holds more than text"
                )));
            }
        }
    }
}

/// Text with its line ends made LF, as an XML reader sees them.
fn lf(raw: &str) -> String {
    raw.replace("\r\n", "\n").replace('\r', "\n")
}

/// Escapes a value for an attribute. Tabs and line ends are written as references, since a
/// reader turns them into spaces in an attribute.
fn escape_attribute(value: &str) -> String {
    escape(value)
        .replace('\t', "&#9;")
        .replace('\n', "&#10;")
        .replace('\r', "&#13;")
}

/// Escapes a value for an element's text.
fn escape_text(value: &str) -> String {
    escape(value).replace('\r', "&#13;")
}

/// A sidecar's text with `mark` in place of its old mark, or `None` when Cerno should delete
/// the file. `xml` is the sidecar's text, or `None` when there's no sidecar yet.
///
/// A delete mark keeps another app's rating in `cerno:RatingBefore`, and clearing it puts the
/// rating back (D-84). A sidecar Cerno creates carries `cerno:Created`, and is deleted once
/// nothing else is left in it (D-42, D-88).
pub fn with_mark(xml: Option<&str>, mark: Option<&Mark>) -> io::Result<Option<String>> {
    if let Some(Mark::Move(target)) = mark {
        check_target(target)?;
    }
    with_change(xml, Change::Mark(mark))
}

/// A sidecar's text with `orientation` in place of its old one, or without one, as `with_mark` does
/// for a mark. The orientation is an EXIF one, from 1 to 8 (D-105).
pub fn with_orientation(xml: Option<&str>, orientation: Option<u16>) -> io::Result<Option<String>> {
    if orientation.is_some_and(|o| !(1..=8).contains(&o)) {
        let why = "an orientation goes from 1 to 8";
        return Err(io::Error::new(io::ErrorKind::InvalidInput, why));
    }
    with_change(xml, Change::Orientation(orientation))
}

/// A sidecar's text with `crop` in place of its old one, or without one, as `with_mark` does for a
/// mark. A tilted crop from another app stays as it is, so changing it is an error (D-184).
pub fn with_crop(xml: Option<&str>, crop: Option<Crop>) -> io::Result<Option<String>> {
    with_change(xml, Change::Crop(crop))
}

/// A sidecar's text with `border` in place of its old one, or without one, as `with_mark` does
/// for a mark. Writing or clearing a border also replaces or removes damaged border fields.
pub fn with_border(xml: Option<&str>, border: Option<Border>) -> io::Result<Option<String>> {
    with_change(xml, Change::Border(border))
}

/// What an edit changes. The mark, turn, crop and border each leave the others as they are.
#[derive(Clone, Copy)]
enum Change<'a> {
    Mark(Option<&'a Mark>),
    Orientation(Option<u16>),
    Crop(Option<Crop>),
    Border(Option<Border>),
}

impl Change<'_> {
    fn clears(self) -> bool {
        matches!(
            self,
            Change::Mark(None)
                | Change::Orientation(None)
                | Change::Crop(None)
                | Change::Border(None)
        )
    }
}

fn with_change(xml: Option<&str>, change: Change) -> io::Result<Option<String>> {
    let Some(xml) = xml else {
        if change.clears() {
            return Ok(None);
        }
        return Ok(Some(edit(NEW_SIDECAR, &parse(NEW_SIDECAR)?, true, change)));
    };
    let (bom, body) = split_bom(xml);
    let doc = parse(body)?;
    if matches!(change, Change::Crop(_)) && doc.crop() == Some(SavedCrop::Tilted) {
        let why = "another app tilted its crop, and Cerno leaves a tilted crop as it is";
        return Err(io::Error::new(io::ErrorKind::InvalidInput, why));
    }
    if matches!(change, Change::Crop(None)) && doc.crop_is_off() {
        return Ok(Some(xml.to_owned()));
    }
    let created = doc.flag(Field::Created);
    let new = edit(body, &doc, created, change);
    // Nothing else is left only when the file is the one Cerno made, apart from white space. Another
    // app's comment, attribute or element outside the properties keeps it.
    let unspaced = |xml: &str| {
        xml.chars()
            .filter(|c| !c.is_ascii_whitespace())
            .collect::<String>()
    };
    if created && change.clears() && unspaced(&new) == unspaced(NEW_SIDECAR) {
        return Ok(None);
    }
    // Removing a field joins the text on either side of it, and `]]` before it with `>` after it
    // make `]]>`, which XML doesn't allow in text. Cerno leaves such a sidecar alone rather than
    // write one it can't read back.
    check_well_formed(&new).map_err(|e| invalid(format_args!("the edit would break it: {e}")))?;
    Ok(Some(format!("{bom}{new}")))
}

/// Refuses a move target that wouldn't read back: an empty one, which reads as no mark, or one
/// with a character XML 1.0 can't hold, such as a control character.
fn check_target(target: &str) -> io::Result<()> {
    let refuse = |why: &str| Err(io::Error::new(io::ErrorKind::InvalidInput, why.to_owned()));
    if target.trim().is_empty() {
        return refuse("a move target can't be empty");
    }
    if !can_hold(target) {
        return refuse("a move target can't hold a control character");
    }
    Ok(())
}

/// Whether XML 1.0 can hold every character in `text`. It can't hold a control character.
pub(crate) fn can_hold(text: &str) -> bool {
    text.chars().all(|c| {
        matches!(c, '\t' | '\n' | '\r') || (c >= ' ' && !matches!(c, '\u{fffe}' | '\u{ffff}'))
    })
}

/// The sidecar Cerno writes when a photo has none, before its fields go in.
pub(crate) const NEW_SIDECAR: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""/>
 </rdf:RDF>
</x:xmpmeta>
"#;

/// The fields a new mark changes, and what each holds after. None takes the field out.
fn mark_values(doc: &Doc, mark: Option<&Mark>) -> Vec<(Field, Option<String>)> {
    // An empty rating is no rating.
    let rating = doc
        .get(Field::Rating)
        .filter(|r| !r.trim().is_empty())
        .map(str::to_owned);
    // A rating kept from before a delete mark can't be a delete mark itself, or clearing the mark
    // would leave it in place. Another app or a hand edit may write one.
    let before = doc
        .get(Field::RatingBefore)
        .filter(|r| r.trim() != "-1")
        .map(str::to_owned);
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
    let added = doc.flag(Field::AddedXmp);
    let added = if rating.is_some() {
        added || doc.declares(Field::Rating)
    } else {
        added && doc.other_uses(XMP_NS) > 0
    };
    vec![
        (Field::AddedXmp, flag(mark.is_some() && added)),
        (Field::Rating, rating),
        (Field::RatingBefore, before),
        (Field::MoveTarget, target),
    ]
}

/// The fields a turn changes, and what each holds after. None takes the field out.
fn orientation_values(doc: &Doc, orientation: Option<u16>) -> Vec<(Field, Option<String>)> {
    let added = doc.flag(Field::AddedTiff) || doc.declares(Field::Orientation);
    vec![
        (Field::AddedTiff, flag(orientation.is_some() && added)),
        (Field::Orientation, orientation.map(|o| o.to_string())),
    ]
}

/// The fields a crop changes, and what each holds after. None takes the field out.
fn crop_values(doc: &Doc, crop: Option<Crop>) -> Vec<(Field, Option<String>)> {
    // There's no crop left to clear, and Cerno didn't add the crs namespace.
    if crop.is_none() && doc.crop().is_none() && !doc.flag(Field::AddedCrs) {
        return Vec::new();
    }
    let edges = crop.map(|crop| crop.edges().map(|edge| edge.to_string()));
    let mut values = vec![
        (Field::HasCrop, flag(crop.is_some())),
        (Field::CropAngle, crop.map(|_| "0".to_owned())),
    ];
    for (i, field) in Field::EDGES.into_iter().enumerate() {
        values.push((field, edges.as_ref().map(|edges| edges[i].clone())));
    }
    let added = doc.flag(Field::AddedCrs) || values.iter().any(|(field, _)| doc.declares(*field));
    values.insert(0, (Field::AddedCrs, flag(crop.is_some() && added)));
    values
}

/// The fields a border changes, and what each holds after. None takes the field out.
fn border_values(border: Option<Border>) -> Vec<(Field, Option<String>)> {
    let values = border.map_or_else(Default::default, |border| border.values().map(Some));
    Field::BORDER.into_iter().zip(values).collect()
}

/// A flag's value: a flag that's off isn't written.
fn flag(on: bool) -> Option<String> {
    on.then(|| "True".to_owned())
}

/// Whether `field` is there once `values` are written.
fn is_left(values: &[(Field, Option<String>)], doc: &Doc, field: Field) -> bool {
    match values.iter().find(|(f, _)| *f == field) {
        Some((_, value)) => value.is_some(),
        None => doc.get(field).is_some(),
    }
}

/// The text of `xml` with the fields that `change` is about changed.
fn edit(xml: &str, doc: &Doc, created: bool, change: Change) -> String {
    let mut after = doc.fields();
    let mut values = match change {
        Change::Mark(mark) => {
            after.mark = mark.cloned();
            mark_values(doc, mark)
        }
        Change::Orientation(orientation) => {
            after.orientation = orientation;
            after.unreadable_turn = false;
            orientation_values(doc, orientation)
        }
        Change::Crop(crop) => {
            after.crop = crop.map(SavedCrop::Straight);
            crop_values(doc, crop)
        }
        Change::Border(border) => {
            after.border = border;
            border_values(border)
        }
    };
    // Cerno's own fields stay while the photo has a mark, a turn, a crop or a border. They also stay
    // while it has one that can't be read, so clearing that one can delete the sidecar. A crop that can't be
    // read is already in the fields.
    let stays = {
        let left = |field: Field| is_left(&values, doc, field);
        after != Fields::default()
            || left(Field::Orientation)
            || Field::BORDER.into_iter().any(left)
    };
    values.insert(0, (Field::Created, flag(created && stays)));
    if !stays {
        // Another app may have removed the mark, the turn or the crop that these were for.
        for field in (ADDED.map(|(_, field)| field).into_iter()).chain([Field::RatingBefore]) {
            if values.iter().all(|(f, _)| *f != field) {
                values.push((field, None));
            }
        }
    }
    let there = |field: Field| is_left(&values, doc, field);
    // A declaration goes when nothing is left that uses it. Another namespace's goes only when Cerno
    // added it (D-90). When another app has declared it here too, they all stay, since nothing says
    // which one is Cerno's.
    let alone = |ns: &str| doc.declared.iter().filter(|(uri, _)| uri == ns).count() == 1;
    let goes = |ns: &str| {
        let ours = ns == CERNO_NS
            || ADDED
                .into_iter()
                .any(|(added, field)| added == ns && doc.flag(field) && alone(ns));
        ours && doc.other_uses(ns) == 0 && !Field::ALL.into_iter().any(|f| f.ns() == ns && there(f))
    };
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    for (ns, at) in &doc.declared {
        if goes(ns) {
            edits.push((at.clone(), String::new()));
        }
    }
    let mut inserts = String::new();
    let mut declared: Vec<(String, String)> = doc.bindings.clone();
    let mut insert = |text: String| {
        inserts.push_str(doc.newline);
        inserts.push_str("   ");
        inserts.push_str(&text);
    };
    for (field, value) in &mut values {
        let mut found = doc.found.iter().filter(|f| f.field == *field);
        match (found.next(), value.take()) {
            // A field written the same way stays untouched, so an edit changes as little as
            // it can.
            (Some(first), Some(v)) if first.value == v => {}
            (Some(first), Some(v)) => match &first.value_at {
                Some(at) if first.in_attribute => edits.push((at.clone(), escape_attribute(&v))),
                Some(at) => edits.push((at.clone(), escape_text(&v))),
                // An empty element gives way to an attribute.
                None => {
                    edits.push((first.whole.clone(), String::new()));
                    let prefix = prefix_for(field.ns(), &mut declared, &mut insert);
                    insert(format!(
                        "{prefix}:{}=\"{}\"",
                        field.local(),
                        escape_attribute(&v)
                    ));
                }
            },
            (Some(first), None) => edits.push((first.whole.clone(), String::new())),
            (None, Some(v)) => {
                let prefix = prefix_for(field.ns(), &mut declared, &mut insert);
                insert(format!(
                    "{prefix}:{}=\"{}\"",
                    field.local(),
                    escape_attribute(&v)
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
    out
}

/// A prefix bound to `ns` in `bindings`, innermost last. Only a prefix's innermost binding
/// counts, and the default namespace has no prefix to use.
fn bound_prefix(ns: &str, bindings: &[(String, String)]) -> Option<String> {
    let mut seen: Vec<&str> = Vec::new();
    for (p, uri) in bindings.iter().rev() {
        if seen.contains(&p.as_str()) {
            continue;
        }
        seen.push(p);
        if uri == ns && !p.is_empty() {
            return Some(p.clone());
        }
    }
    None
}

/// The prefix bound to `ns` where new attributes go. Declares one when there's none, using the
/// usual prefix unless something else holds it.
fn prefix_for(
    ns: &str,
    declared: &mut Vec<(String, String)>,
    insert: &mut impl FnMut(String),
) -> String {
    if let Some(p) = bound_prefix(ns, declared) {
        return p;
    }
    let usual = match ns {
        XMP_NS => "xmp",
        TIFF_NS => "tiff",
        CRS_NS => "crs",
        _ => "cerno",
    };
    let taken = |p: &str| declared.iter().any(|(q, _)| q == p);
    let prefix = std::iter::once(usual.to_owned())
        .chain((1..).map(|n| format!("{usual}{n}")))
        .find(|p| !taken(p))
        .expect("some prefix is free");
    insert(format!("xmlns:{prefix}=\"{ns}\""));
    declared.push((prefix.clone(), ns.to_owned()));
    prefix
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::border::{BorderLayout, BorderShape, BorderText};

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

    /// Another app's sidecar that declares no `xmp:` namespace.
    const NO_XMP: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/">
   <dc:subject><rdf:Bag><rdf:li>harbour</rdf:li></rdf:Bag></dc:subject>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
"#;

    /// A bare sidecar around one description's attributes and content.
    fn wrap(attributes: &str, content: &str) -> String {
        format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:cerno="https://github.com/hwwilliams/cerno/xmp/1.0/" {attributes}>{content}</rdf:Description></rdf:RDF></x:xmpmeta>"#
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
        let unclosed = wrap("", "").replace("</rdf:Description></rdf:RDF></x:xmpmeta>", "");
        for xml in [
            "<x:xmpmeta/>",
            "<rdf:Description",
            "not xml at all",
            &unclosed,
        ] {
            let err = mark(xml).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{xml}");
        }
    }

    #[test]
    fn a_prefix_nothing_declares_is_an_error() {
        // Declaring xmp for the new mark would have made a second xmp:Rating (#156).
        let undeclared = BRIDGE.replace(r#"xmlns:xmp="http://ns.adobe.com/xap/1.0/""#, "");
        assert!(!undeclared.contains("xmlns:xmp="));
        let err = with_mark(Some(&undeclared), Some(&Mark::Delete)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        let lang = wrap(
            r#"xmlns:dc="http://purl.org/dc/elements/1.1/""#,
            r#"<dc:title><rdf:Alt><rdf:li xml:lang="x-default">A</rdf:li></rdf:Alt></dc:title>"#,
        );
        assert!(mark(&lang).is_ok(), "the xml prefix needs no declaration");
    }

    #[test]
    fn a_second_byte_order_mark_is_an_error() {
        // The new mark went 3 bytes early, into the middle of another app's value (#156).
        let twice = format!("\u{feff}\u{feff}{BRIDGE}");
        let err = with_mark(Some(&twice), Some(&Mark::Delete)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn a_name_with_two_colons_is_an_error() {
        // Cerno wrote its fields with the prefix `tns:cerno`, which it couldn't read back (#156).
        let declared = wrap(
            r#"xmlns:tns:cerno="https://github.com/hwwilliams/cerno/xmp/1.0/""#,
            "",
        );
        let used = wrap(r#"xmp:a:Rating="3""#, "");
        for xml in [declared, used] {
            let err = with_mark(Some(&xml), Some(&Mark::Delete)).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{xml}");
        }
    }

    #[test]
    fn a_name_that_starts_with_a_colon_is_an_error() {
        // roxmltree takes such a name, so Cerno's own check has to refuse it.
        let attribute = wrap(r#":Rating="3""#, "");
        let element = wrap("", "<:Rating>3</:Rating>");
        for xml in [attribute, element] {
            assert!(roxmltree::Document::parse(&xml).is_ok(), "{xml}");
            let err = mark(&xml).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{xml}");
        }
    }

    #[test]
    fn a_reserved_prefix_or_namespace_is_an_error() {
        // Cerno wrote a move mark as `xmlns:MoveTarget`, which reads as a declaration (#215).
        let xmlns = wrap(r#"xmlns:xmlns="https://example.com/a/""#, "");
        let err = with_mark(Some(&xmlns), Some(&Mark::Delete)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("prefix xmlns"), "{err}");
        // A new rating didn't read back as one (#215). roxmltree refuses these.
        for declaration in [
            r#"xmlns:xml="http://ns.adobe.com/xap/1.0/""#,
            r#"xmlns:p="http://www.w3.org/XML/1998/namespace""#,
            r#"xmlns:p="http://www.w3.org/2000/xmlns/""#,
        ] {
            let xml = wrap(declaration, "");
            let err = with_mark(Some(&xml), Some(&Mark::Delete)).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{xml}");
            assert!(err.to_string().contains("well-formed"), "{err}");
        }
        let own = wrap(r#"xmlns:xml="http://www.w3.org/XML/1998/namespace""#, "");
        assert!(mark(&own).is_ok(), "xml may be bound to its own namespace");
    }

    #[test]
    fn an_edit_that_would_break_the_xml_is_refused() {
        // Taking the rating out would join `]]` and `>` into `]]>`.
        let xml = wrap("", "]]<xmp:Rating>-1</xmp:Rating>>");
        assert_eq!(mark_of(&xml), Some(Mark::Delete));
        let err = with_mark(Some(&xml), moved("./picks").as_ref()).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("the edit would break it"), "{err}");
    }

    #[test]
    fn attributes_with_no_space_between_them_are_an_error() {
        // Cerno wrote a sidecar it couldn't read back (#216).
        let xml = wrap(r#"cerno:Created="True"xmp:Label="a""#, "");
        let err = with_mark(Some(&xml), Some(&Mark::Delete)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("well-formed"), "{err}");
    }

    #[test]
    fn xml_that_isnt_well_formed_is_an_error() {
        for (what, attributes, content) in [
            (
                "a duplicate attribute",
                r#"xmp:Label="a" xmp:Label="b""#,
                "",
            ),
            ("an unclosed tag", "", "<xmp:Label>a"),
            ("< in an attribute", r#"xmp:Label="a<b""#, ""),
            ("an unknown entity", r#"xmp:Label="&bogus;""#, ""),
            ("a bare &", "", "<xmp:Label>a & b</xmp:Label>"),
            ("a control character", "", "<xmp:Label>&#1;</xmp:Label>"),
            ("-- in a comment", "", "<!-- a -- b -->"),
        ] {
            let xml = wrap(attributes, content);
            let err = with_mark(Some(&xml), Some(&Mark::Delete)).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{what}");
        }
        let after = format!("{}<a/>", wrap("", ""));
        let dtd = format!(r#"<!DOCTYPE x [<!ENTITY e "a">]>{}"#, wrap("", ""));
        for xml in [after, dtd] {
            let err = with_mark(Some(&xml), Some(&Mark::Delete)).unwrap_err();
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
        let samples = [
            BRIDGE.to_owned(),
            digikam("2"),
            digikam("\n  2\n"),
            NO_XMP.to_owned(),
            NO_XMP.replace(
                r#"xmlns:dc="#,
                r#"xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:dc="#,
            ),
            format!("\u{feff}{BRIDGE}"),
            BRIDGE.replace('\n', "\r\n"),
        ];
        for original in samples {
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
    fn a_sidecar_cerno_made_stays_when_another_app_adds_outside_the_properties() {
        let ours = with_mark(None, Some(&Mark::Delete)).unwrap().unwrap();
        let added = [
            ours.replace("<x:xmpmeta ", "<!-- theirs --><x:xmpmeta "),
            ours.replace("<x:xmpmeta ", r#"<x:xmpmeta x:xmptk="Their Toolkit" "#),
            ours.replace(" </rdf:RDF>", " </rdf:RDF>\n <theirs/>"),
        ];
        for theirs in added {
            let cleared = set(&theirs, None).expect("the file stays");
            assert_eq!(mark_of(&cleared), None);
            assert!(
                cleared.contains("theirs") || cleared.contains("Their"),
                "{cleared}"
            );
        }
    }

    #[test]
    fn a_kept_rating_of_minus_one_doesnt_bring_the_delete_mark_back() {
        let both = wrap(r#"xmp:Rating="-1" cerno:RatingBefore=" -1""#, "");
        let cleared = set(&both, None).unwrap();
        assert_eq!(mark_of(&cleared), None, "{cleared}");
        assert!(!cleared.contains("Rating"), "{cleared}");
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
        for target in ["./a & <b> \"c\"", " été/üppig "] {
            let xml = with_mark(None, moved(target).as_ref()).unwrap().unwrap();
            assert_eq!(mark_of(&xml), moved(target));
        }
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

    #[test]
    fn a_byte_order_mark_at_the_start_moves_nothing() {
        let rejected = format!("\u{feff}{}", digikam("-1"));
        assert_eq!(mark_of(&rejected), Some(Mark::Delete));
        let accented = format!("\u{feff}{}", wrap(r#"xmp:Rating="2" xmp:Label="éa""#, ""));
        let marked = set(&accented, Some(Mark::Delete)).unwrap();
        assert!(marked.starts_with('\u{feff}'));
        assert_eq!(mark_of(&marked), Some(Mark::Delete));
    }

    #[test]
    fn other_cerno_fields_keep_the_namespace() {
        let xml = wrap(
            r#"cerno:MoveTarget="./picks" cerno:BorderColour="white""#,
            "",
        );
        let cleared = set(&xml, None).unwrap();
        assert!(cleared.contains("xmlns:cerno"), "{cleared}");
        assert!(cleared.contains("cerno:BorderColour"), "{cleared}");
        assert_eq!(mark_of(&cleared), None);
    }

    #[test]
    fn a_prefix_bound_again_inside_isnt_used() {
        let xml = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/" xmlns:xmp="http://ns.adobe.com/xap/1.0/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:xmp="http://example.com/other/" xmp:Custom="1"/></rdf:RDF></x:xmpmeta>"#;
        let marked = set(xml, Some(Mark::Delete)).unwrap();
        assert_eq!(mark_of(&marked), Some(Mark::Delete), "{marked}");
    }

    #[test]
    fn empty_field_elements_are_fields_too() {
        let cleared = set(&wrap("", "<cerno:MoveTarget/>"), None).unwrap();
        assert!(!cleared.contains("MoveTarget"), "{cleared}");
        assert_eq!(mark_of(&cleared), None);
        let rated = set(&wrap("", "<xmp:Rating/>"), Some(Mark::Delete)).unwrap();
        assert_eq!(rated.matches("xmp:Rating").count(), 1, "{rated}");
        assert!(!rated.contains("RatingBefore"), "{rated}");
        assert_eq!(mark_of(&rated), Some(Mark::Delete));
    }

    #[test]
    fn fields_may_hold_cdata_and_comments() {
        assert_eq!(
            mark_of(&wrap("", "<xmp:Rating><![CDATA[-1]]></xmp:Rating>")),
            Some(Mark::Delete)
        );
        assert_eq!(
            mark_of(&wrap("", "<xmp:Rating><!-- r -->-1</xmp:Rating>")),
            Some(Mark::Delete)
        );
        let target = wrap(
            "",
            "<cerno:MoveTarget><![CDATA[./a & b]]></cerno:MoveTarget>",
        );
        assert_eq!(mark_of(&target), moved("./a & b"));
    }

    #[test]
    fn created_must_say_true() {
        let xml = wrap(r#"cerno:Created="False" cerno:MoveTarget="./picks""#, "");
        assert!(set(&xml, None).is_some());
    }

    #[test]
    fn tabs_and_line_ends_in_a_value_read_back() {
        let target = "./a\tb\nc";
        let xml = with_mark(None, moved(target).as_ref()).unwrap().unwrap();
        assert_eq!(mark_of(&xml), moved(target));
    }

    #[test]
    fn new_lines_take_the_files_line_ends() {
        let marked = set(&BRIDGE.replace('\n', "\r\n"), Some(Mark::Delete)).unwrap();
        assert!(!marked.replace("\r\n", "").contains('\n'), "{marked}");
    }

    #[test]
    fn a_delete_then_a_move_then_a_clear_gives_back_the_bytes() {
        let deleted = set(NO_XMP, Some(Mark::Delete)).unwrap();
        assert!(deleted.contains(r#"cerno:AddedXmp="True""#), "{deleted}");
        let moved_to = set(&deleted, moved("./picks")).unwrap();
        assert!(
            !moved_to.contains("xmlns:xmp") && !moved_to.contains("AddedXmp"),
            "{moved_to}"
        );
        assert_eq!(set(&moved_to, None).as_deref(), Some(NO_XMP));
    }

    #[test]
    fn another_apps_rdf_property_keeps_a_sidecar_cerno_made() {
        let ours = with_mark(None, moved("./picks").as_ref()).unwrap().unwrap();
        let typed = ours.replace(r#"rdf:about="""#, r#"rdf:about="" rdf:type="photo""#);
        let cleared = set(&typed, None).unwrap();
        assert!(cleared.contains(r#"rdf:type="photo""#), "{cleared}");
    }

    #[test]
    fn line_ends_in_a_field_read_as_lf() {
        let crlf = wrap("", "<cerno:MoveTarget>./a\r\nb</cerno:MoveTarget>");
        assert_eq!(mark_of(&crlf), moved("./a\nb"));
        let cdata = wrap(
            "",
            "<cerno:MoveTarget><![CDATA[./a\rb]]></cerno:MoveTarget>",
        );
        assert_eq!(mark_of(&cdata), moved("./a\nb"));
        let reference = wrap("", "<cerno:MoveTarget>./a&#13;b</cerno:MoveTarget>");
        assert_eq!(mark_of(&reference), moved("./a\rb"));
    }

    #[test]
    fn a_target_that_wouldnt_read_back_is_refused() {
        for target in ["", "  ", "./a\u{1}b", "./a\u{fffe}"] {
            let err = with_mark(None, moved(target).as_ref()).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{target:?}");
            let err = with_mark(Some(BRIDGE), moved(target).as_ref()).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{target:?}");
        }
    }

    fn turned(xml: &str, o: Option<u16>) -> Option<String> {
        with_orientation(Some(xml), o).unwrap()
    }

    #[test]
    fn a_turn_reads_back_and_the_new_sidecar_goes_once_it_is_turned_back() {
        assert_eq!(with_orientation(None, None).unwrap(), None);
        let xml = with_orientation(None, Some(6)).unwrap().unwrap();
        assert!(xml.contains(r#"tiff:Orientation="6""#), "{xml}");
        assert_eq!(orientation(&xml).unwrap(), Some(6));
        let further = turned(&xml, Some(3)).unwrap();
        assert_eq!(orientation(&further).unwrap(), Some(3));
        assert_eq!(turned(&further, None), None);
    }

    #[test]
    fn another_apps_orientation_is_read_however_its_written() {
        let element = "<tiff:Orientation> 8 </tiff:Orientation>";
        let ns = r#"xmlns:tiff="http://ns.adobe.com/tiff/1.0/""#;
        assert_eq!(orientation(&wrap(ns, element)).unwrap(), Some(8));
        assert_eq!(orientation(BRIDGE).unwrap(), None);
        for bad in ["0", "9", "", "left", "-1"] {
            let xml = wrap(&format!(r#"{ns} tiff:Orientation="{bad}""#), "");
            assert_eq!(orientation(&xml).unwrap(), None, "{bad}");
            assert!(fields(&xml).unwrap().unreadable_turn, "{bad}");
        }
        assert!(!fields(BRIDGE).unwrap().unreadable_turn);
    }

    #[test]
    fn turning_and_turning_back_gives_back_another_apps_bytes() {
        let with_tiff = BRIDGE.replace(
            r#"   xmp:Rating="3""#,
            r#"    xmlns:tiff="http://ns.adobe.com/tiff/1.0/"
   tiff:Make="FUJIFILM"
   xmp:Rating="3""#,
        );
        for original in [BRIDGE, NO_XMP, &digikam("2"), &with_tiff] {
            let sideways = turned(original, Some(6)).unwrap();
            assert_eq!(orientation(&sideways).unwrap(), Some(6));
            assert!(!sideways.contains("cerno:Created"), "{sideways}");
            let further = turned(&sideways, Some(3)).unwrap();
            assert_eq!(turned(&further, None).as_deref(), Some(original));
        }
    }

    #[test]
    fn a_mark_and_a_turn_leave_each_other_alone() {
        for m in [Mark::Delete, Mark::Move("./picks".into())] {
            for original in [None, Some(BRIDGE), Some(NO_XMP)] {
                let marked = with_mark(original, Some(&m)).unwrap().unwrap();
                let both = turned(&marked, Some(6)).unwrap();
                assert_eq!(mark_of(&both), Some(m.clone()));
                assert_eq!(orientation(&both).unwrap(), Some(6));

                // Either one can go first, and the last one takes Cerno's fields with it.
                assert_eq!(turned(&both, None).as_deref(), Some(marked.as_str()));
                let unmarked = set(&both, None).unwrap();
                assert_eq!(mark_of(&unmarked), None);
                assert_eq!(orientation(&unmarked).unwrap(), Some(6));
                assert_eq!(turned(&unmarked, None).as_deref(), original);
            }
        }
    }

    #[test]
    fn turning_back_keeps_the_namespace_another_app_declared() {
        let ns = r#"xmlns:tiff="http://ns.adobe.com/tiff/1.0/""#;
        for (attribute, element) in [
            (r#" tiff:Orientation="3""#, ""),
            ("", "<tiff:Orientation>3</tiff:Orientation>"),
        ] {
            let theirs = wrap(&format!("{ns}{attribute}"), element);
            let back = turned(&turned(&theirs, Some(8)).unwrap(), None).unwrap();
            assert!(back.contains(ns) && !back.contains("tiff:"), "{back}");
        }
    }

    #[test]
    fn a_declaration_another_app_made_elsewhere_stays() {
        for ns in [TIFF_NS, XMP_NS] {
            // One as the default namespace, and one on a second description.
            let theirs = NO_XMP
                .replace(r#"rdf:about="""#, &format!(r#"rdf:about="" xmlns="{ns}""#))
                .replace(
                    " </rdf:RDF>",
                    &format!("  <rdf:Description xmlns:t=\"{ns}\"/>\n </rdf:RDF>"),
                );
            let sideways = turned(&theirs, Some(6)).unwrap();
            assert_eq!(turned(&sideways, None).as_ref(), Some(&theirs));
            let deleted = set(&theirs, Some(Mark::Delete)).unwrap();
            assert_eq!(set(&deleted, None).as_ref(), Some(&theirs));
        }
    }

    #[test]
    fn a_declaration_another_app_made_next_to_cernos_stays() {
        let alias = |ns| format!("xmlns:t=\"{ns}\"");
        let with_alias = |ours: String, ns| {
            let theirs = format!("rdf:about=\"\" {}", alias(ns));
            ours.replacen(r#"rdf:about="""#, &theirs, 1)
        };
        let sideways = with_alias(turned(NO_XMP, Some(6)).unwrap(), TIFF_NS);
        let back = turned(&sideways, None).unwrap();
        assert!(back.contains(&alias(TIFF_NS)), "{back}");
        assert!(!back.contains("cerno") && orientation(&back).unwrap().is_none());

        let deleted = with_alias(set(NO_XMP, Some(Mark::Delete)).unwrap(), XMP_NS);
        let back = set(&deleted, None).unwrap();
        assert!(back.contains(&alias(XMP_NS)), "{back}");
        assert!(!back.contains("cerno") && mark(&back).unwrap().is_none());
    }

    #[test]
    fn an_orientation_that_wouldnt_read_back_is_refused() {
        for bad in [0, 9, u16::MAX] {
            for xml in [None, Some(NO_XMP)] {
                let err = with_orientation(xml, Some(bad)).unwrap_err();
                assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{bad}");
            }
        }
    }

    #[test]
    fn a_field_another_app_removed_leaves_nothing_of_cernos_behind() {
        let both = |mark| {
            let marked = with_mark(None, Some(&mark)).unwrap().unwrap();
            turned(&marked, Some(6)).unwrap()
        };
        let unturned = both(Mark::Delete).replace(r#"tiff:Orientation="6""#, "");
        assert_eq!(set(&unturned, None), None);
        let unrated = both(Mark::Delete).replace(r#"xmp:Rating="-1""#, "");
        assert_eq!(turned(&unrated, None), None);

        // A rating in its place is the other app's, so the sidecar stays.
        let rated = both(Mark::Delete).replace(r#"xmp:Rating="-1""#, r#"xmp:Rating="4""#);
        let left = turned(&rated, None).unwrap();
        assert!(left.contains(r#"xmp:Rating="4""#), "{left}");
        assert!(!left.contains("cerno"), "{left}");
    }

    #[test]
    fn another_apps_tiff_field_keeps_the_namespace_cerno_declared() {
        let ours = turned(NO_XMP, Some(6)).unwrap();
        let shared = ours.replace(
            r#"tiff:Orientation="6""#,
            r#"tiff:Orientation="6" tiff:Make="FUJIFILM""#,
        );
        let back = turned(&shared, None).unwrap();
        assert!(back.contains("xmlns:tiff") && back.contains("tiff:Make"));
        assert!(!back.contains("cerno"), "{back}");
    }

    #[test]
    fn an_element_without_a_prefix_takes_the_default_namespace() {
        let xml = wrap("", &format!(r#"<Rating xmlns="{XMP_NS}">-1</Rating>"#));
        assert_eq!(mark_of(&xml), Some(Mark::Delete));
    }

    #[test]
    fn an_attribute_without_a_prefix_has_no_namespace() {
        // A default namespace doesn't reach attributes, so this isn't xmp:Rating.
        let xml = wrap(&format!(r#"xmlns="{XMP_NS}" Rating="-1""#), "");
        assert_eq!(mark_of(&xml), None);
    }

    #[test]
    fn a_delete_mark_written_with_spaces_stays_as_it_is() {
        let xml = wrap(r#"xmp:Rating=" -1 ""#, "");
        assert_eq!(mark_of(&xml), Some(Mark::Delete));
        let again = set(&xml, Some(Mark::Delete)).unwrap();
        assert!(again.contains(r#"xmp:Rating=" -1 ""#), "{again}");
    }

    fn crop_of(xml: &str) -> Option<SavedCrop> {
        fields(xml).unwrap().crop
    }

    fn cropped(xml: &str, crop: Option<Crop>) -> Option<String> {
        with_crop(Some(xml), crop).unwrap()
    }

    fn crop(edges: [f64; 4]) -> Crop {
        Crop::new(edges).unwrap()
    }

    /// The change that takes away what `change` gave.
    fn clear(change: Change) -> Change<'static> {
        match change {
            Change::Mark(_) => Change::Mark(None),
            Change::Orientation(_) => Change::Orientation(None),
            Change::Crop(_) => Change::Crop(None),
            Change::Border(_) => Change::Border(None),
        }
    }

    /// Shaped like a sidecar from Lightroom, with its crop tilted by `angle`. The settings around the
    /// crop's fields aren't Cerno's, and neither are those of the look inside.
    fn lightroom(angle: &str) -> String {
        format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="Adobe XMP Core 7.0-c000 1.000000">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:tiff="http://ns.adobe.com/tiff/1.0/"
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
   tiff:Make="FUJIFILM"
   tiff:Orientation="8"
   crs:Version="17.0"
   crs:Exposure2012="+0.35"
   crs:CropTop="0.064286"
   crs:CropLeft="0.125"
   crs:CropBottom="0.935714"
   crs:CropRight="0.75"
   crs:CropAngle="{angle}"
   crs:CropConstrainToWarp="0"
   crs:HasCrop="True"
   crs:HasSettings="True">
   <crs:Look>
    <rdf:Description crs:Name="Provia" crs:HasCrop="False" crs:CropLeft="0.5"/>
   </crs:Look>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
"#
        )
    }

    #[test]
    fn a_crop_reads_back_and_the_new_sidecar_goes_once_it_is_cleared() {
        assert_eq!(with_crop(None, None).unwrap(), None);
        let first = crop([0.1, 0.05, 0.8, 0.95]);
        let xml = with_crop(None, Some(first)).unwrap().unwrap();
        for field in [
            r#"cerno:Created="True""#,
            r#"crs:HasCrop="True""#,
            r#"crs:CropLeft="0.1""#,
            r#"crs:CropTop="0.05""#,
            r#"crs:CropRight="0.8""#,
            r#"crs:CropBottom="0.95""#,
            r#"crs:CropAngle="0""#,
        ] {
            assert_eq!(xml.matches(field).count(), 1, "{field} in {xml}");
        }
        assert_eq!(crop_of(&xml), Some(SavedCrop::Straight(first)));
        let second = crop([0.0, 0.333_333, 0.000_001, 1.0]);
        let xml = cropped(&xml, Some(second)).unwrap();
        assert_eq!(crop_of(&xml), Some(SavedCrop::Straight(second)));
        assert_eq!(cropped(&xml, None), None);
    }

    #[test]
    fn another_apps_crop_is_read_however_its_written() {
        let theirs = SavedCrop::Straight(crop([0.125, 0.064_286, 0.75, 0.935_714]));
        for angle in ["0", "0.0", "-0"] {
            assert_eq!(crop_of(&lightroom(angle)), Some(theirs), "{angle}");
        }
        for angle in ["1.25", "-0.03"] {
            assert_eq!(crop_of(&lightroom(angle)), Some(SavedCrop::Tilted));
        }
        let elements = wrap(
            &format!(r#"xmlns:c="{CRS_NS}""#),
            "<c:HasCrop>True</c:HasCrop><c:CropLeft> 0.125 </c:CropLeft>\
             <c:CropTop>0.064286</c:CropTop><c:CropRight>0.75</c:CropRight>\
             <c:CropBottom>0.935714</c:CropBottom>",
        );
        assert_eq!(crop_of(&elements), Some(theirs), "with no angle");
        assert_eq!(crop_of(BRIDGE), None);
    }

    #[test]
    fn a_crop_that_is_off_is_none_and_one_that_cant_be_read_can_be_removed() {
        let theirs = lightroom("0");
        for (from, to) in [
            (r#"crs:HasCrop="True""#, r#"crs:HasCrop="False""#),
            (r#"crs:HasCrop="True""#, ""),
            (r#"crs:CropLeft="0.125""#, ""),
            (r#"crs:CropLeft="0.125""#, r#"crs:CropLeft="0.75""#),
            (r#"crs:CropBottom="0.935714""#, r#"crs:CropBottom="low""#),
            (r#"crs:CropAngle="0""#, r#"crs:CropAngle="level""#),
            (r#"crs:CropAngle="0""#, r#"crs:CropAngle="NaN""#),
            (r#"crs:CropAngle="0""#, r#"crs:CropAngle="inf""#),
        ] {
            let off = theirs.replacen(from, to, 1);
            assert_ne!(off, theirs);
            let cleared = cropped(&off, None).unwrap();
            if to.contains("False") {
                // There's nothing to clear.
                assert_eq!(crop_of(&off), None);
                assert_eq!(cleared, off);
            } else {
                assert_eq!(crop_of(&off), Some(SavedCrop::Damaged), "{to}");
                // The rest stays as it was, as it does when a crop that can be read is cleared. A field
                // taken out above left its line behind.
                let lines = |xml: &str| -> Vec<String> {
                    let lines = xml.lines().filter(|line| !line.trim().is_empty());
                    lines.map(str::to_owned).collect()
                };
                let readable = cropped(&theirs, None).unwrap();
                assert_eq!(lines(&cleared), lines(&readable), "{to}");
            }
            // A new crop can take its place.
            let new = crop([0.2, 0.3, 0.4, 0.5]);
            let again = cropped(&off, Some(new)).unwrap();
            assert_eq!(crop_of(&again), Some(SavedCrop::Straight(new)), "{to}");
        }
        // The same goes for a tilted crop, but its corners can be in either order.
        let tilted = lightroom("40");
        for (from, to, is) in [
            (r#"crs:HasCrop="True""#, r#"crs:HasCrop="False""#, None),
            (r#"crs:CropLeft="0.125""#, "", Some(SavedCrop::Damaged)),
            (
                r#"crs:CropLeft="0.125""#,
                r#"crs:CropLeft="0.99""#,
                Some(SavedCrop::Tilted),
            ),
        ] {
            let changed = tilted.replacen(from, to, 1);
            assert_ne!(changed, tilted);
            assert_eq!(crop_of(&changed), is, "{to}");
            let new = with_crop(Some(&changed), Some(crop([0.2, 0.3, 0.4, 0.5])));
            assert_eq!(new.is_err(), is == Some(SavedCrop::Tilted), "{to}");
        }
    }

    #[test]
    fn cropping_and_clearing_gives_back_another_apps_bytes() {
        let ours = crop([0.25, 0.0, 1.0, 0.5]);
        let with_crs = BRIDGE.replace(
            r#"   xmp:Rating="3""#,
            &format!(
                "    xmlns:crs=\"{CRS_NS}\"\n   crs:Exposure2012=\"+0.35\"\n   xmp:Rating=\"3\""
            ),
        );
        for original in [BRIDGE, NO_XMP, &digikam("2"), &with_crs] {
            let once = cropped(original, Some(ours)).unwrap();
            assert_eq!(crop_of(&once), Some(SavedCrop::Straight(ours)));
            assert!(!once.contains("cerno:Created"), "{once}");
            let again = cropped(&once, Some(crop([0.1, 0.1, 0.9, 0.9]))).unwrap();
            assert_eq!(cropped(&again, None).as_deref(), Some(original));
        }
    }

    /// Some apps write a description for each namespace, as exiftool does.
    #[test]
    fn a_namespace_another_description_uses_too_still_gives_back_its_bytes() {
        let used = [TIFF_NS, CRS_NS, XMP_NS].map(|ns| {
            format!("  <rdf:Description rdf:about=\"\" xmlns:n=\"{ns}\" n:Theirs=\"1\"/>\n")
        });
        let theirs = NO_XMP.replace(" </rdf:RDF>", &format!("{} </rdf:RDF>", used.concat()));
        for change in [
            Change::Mark(Some(&Mark::Delete)),
            Change::Orientation(Some(6)),
            Change::Crop(Some(crop([0.1, 0.1, 0.9, 0.9]))),
        ] {
            let new = with_change(Some(&theirs), change).unwrap().unwrap();
            assert_ne!(new, theirs);
            let back = with_change(Some(&new), clear(change)).unwrap();
            assert_eq!(back.as_ref(), Some(&theirs), "{new}");
        }
    }

    #[test]
    fn a_crop_over_lightrooms_changes_only_the_crops_own_fields() {
        let theirs = lightroom("0");
        let new = cropped(&theirs, Some(crop([0.2, 0.3, 0.4, 0.5]))).unwrap();
        let expected = theirs
            .replacen("\"0.064286\"", "\"0.3\"", 1)
            .replacen("\"0.125\"", "\"0.2\"", 1)
            .replacen("\"0.935714\"", "\"0.5\"", 1)
            .replacen("\"0.75\"", "\"0.4\"", 1);
        assert_eq!(new, expected);

        let mut without = theirs;
        for field in [
            "CropTop=\"0.064286\"",
            "CropLeft=\"0.125\"",
            "CropBottom=\"0.935714\"",
            "CropRight=\"0.75\"",
            "CropAngle=\"0\"",
            "HasCrop=\"True\"",
        ] {
            without = without.replacen(&format!("\n   crs:{field}"), "", 1);
        }
        assert_eq!(cropped(&new, None), Some(without));
    }

    #[test]
    fn a_tilted_crop_is_left_as_it_is() {
        let theirs = lightroom("1.25");
        for new in [None, Some(crop([0.2, 0.3, 0.4, 0.5]))] {
            let err = with_crop(Some(&theirs), new).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
            assert!(err.to_string().contains("tilted"), "{err}");
        }
        // A mark and a turn go beside it.
        let marked = set(&theirs, Some(Mark::Delete)).unwrap();
        let both = turned(&marked, Some(3)).unwrap();
        assert_eq!(crop_of(&both), Some(SavedCrop::Tilted));
        let back = turned(&both, Some(8)).unwrap();
        assert_eq!(set(&back, None), Some(theirs));
    }

    #[test]
    fn a_border_reads_back_and_the_new_sidecar_goes_once_it_is_cleared() {
        assert_eq!(with_border(None, None).unwrap(), None);
        let default = with_border(None, Some(Border::default())).unwrap().unwrap();
        for field in [
            r#"cerno:Created="True""#,
            r##"cerno:BorderColour="#ffffff""##,
            r#"cerno:BorderWidth="0.04""#,
            r#"cerno:BorderShape="even""#,
            r#"cerno:BorderLayout="tiers""#,
            r#"cerno:BorderText="camera exposure recipe film""#,
        ] {
            assert!(default.contains(field), "{field} in {default}");
        }
        let words = [
            "camera", "exposure", "recipe", "film", "settings", "date", "file",
        ];
        for bits in 0u8..128 {
            let on = |i: u32| bits & (1 << i) != 0;
            let text = BorderText {
                camera: on(0),
                exposure: on(1),
                recipe_name: on(2),
                film: on(3),
                recipe_settings: on(4),
                date: on(5),
                file_name: on(6),
            };
            let border = Border::new(
                [bits, 171, 255 - bits],
                [0.0, 0.12, 0.04, 0.059_876][usize::from(bits / 4 % 4)],
                BorderShape::ALL[usize::from(bits % 4)],
                BorderLayout::ALL[usize::from(bits / 4 % 4)],
                text,
            )
            .unwrap();
            let xml = with_border(Some(&default), Some(border)).unwrap().unwrap();
            assert_eq!(fields(&xml).unwrap().border, Some(border));
            let words = words
                .into_iter()
                .enumerate()
                .filter_map(|(i, word)| on(i as u32).then_some(word))
                .collect::<Vec<_>>()
                .join(" ");
            assert!(
                xml.contains(&format!("cerno:BorderText=\"{words}\"")),
                "{xml}"
            );
            assert_eq!(with_border(Some(&xml), None).unwrap(), None);
        }
    }

    #[test]
    fn a_border_can_be_written_as_attributes_or_elements_with_white_space() {
        let xml = wrap(
            r##"cerno:BorderColour=" #aBCdE0 " cerno:BorderLayout=" card ""##,
            "<cerno:BorderWidth> 2 </cerno:BorderWidth><cerno:BorderShape> 4:5 </cerno:BorderShape>\
             <cerno:BorderText> date\tfilm\r\nfile film </cerno:BorderText>",
        );
        let expected = Border::new(
            [0xab, 0xcd, 0xe0],
            0.12,
            BorderShape::FourByFive,
            BorderLayout::RecipeCard,
            BorderText {
                date: true,
                film: true,
                file_name: true,
                ..BorderText::default()
            },
        );
        assert_eq!(fields(&xml).unwrap().border, expected);
        let xml = xml.replace("> 2 <", "> -1 <");
        assert_eq!(fields(&xml).unwrap().border.unwrap().width(), 0.0);
    }

    #[test]
    fn a_damaged_border_stays_until_it_is_written_or_cleared() {
        let border = Border::default();
        let original = with_border(None, Some(border)).unwrap().unwrap();
        let changes = [
            Change::Mark(Some(&Mark::Delete)),
            Change::Orientation(Some(6)),
            Change::Crop(Some(crop([0.1, 0.2, 0.8, 0.95]))),
        ];
        let mut cases = [
            ("BorderColour", "#+fffff"),
            ("BorderColour", "#fffffg"),
            ("BorderColour", "ffffff"),
            ("BorderColour", "#fffffff"),
            ("BorderWidth", "wide"),
            ("BorderWidth", "NaN"),
            ("BorderWidth", "inf"),
            ("BorderShape", "round"),
            ("BorderLayout", "top"),
            ("BorderText", "camera lens"),
        ]
        .map(|(name, value)| {
            let start = original.find(&format!("cerno:{name}=\"")).unwrap();
            let value_at = start + "cerno:=\"".len() + name.len();
            let end = value_at + original[value_at..].find('"').unwrap();
            let mut xml = original.clone();
            xml.replace_range(value_at..end, value);
            xml
        })
        .to_vec();
        for field in Field::BORDER {
            let start = original
                .find(&format!("\n   cerno:{}=", field.local()))
                .unwrap();
            let end = start + 1 + original[start + 1..].find(['\n', '/']).unwrap();
            let mut xml = original.clone();
            xml.replace_range(start..end, "");
            cases.push(xml);
        }
        for damaged in cases {
            assert_ne!(damaged, original);
            assert_eq!(fields(&damaged).unwrap(), Fields::default(), "{damaged}");
            assert_eq!(with_border(Some(&damaged), None).unwrap(), None);
            let mut also = Some(damaged.clone());
            let mut plain = None;
            for change in changes {
                also = with_change(also.as_deref(), change).unwrap();
                plain = with_change(plain.as_deref(), change).unwrap();
            }
            let all = also.as_deref().unwrap();
            let expected = fields(plain.as_deref().unwrap()).unwrap();
            assert_eq!(fields(all).unwrap(), expected, "{all}");
            let repaired = with_border(Some(all), Some(border)).unwrap().unwrap();
            assert_eq!(
                fields(&repaired).unwrap(),
                Fields {
                    border: Some(border),
                    ..expected
                }
            );
            for change in changes {
                also = with_change(also.as_deref(), clear(change)).unwrap();
            }
            assert_eq!(also.as_deref(), Some(damaged.as_str()));
        }
    }

    #[test]
    fn a_sidecar_cerno_made_goes_once_a_damaged_crop_or_turn_is_cleared() {
        let made = |change| with_change(None, change).unwrap().unwrap();
        let cropped = made(Change::Crop(Some(crop([0.1, 0.05, 0.8, 0.95]))));
        let damaged = |old: &str, new: &str| {
            let xml = cropped.replace(old, new);
            assert_ne!(xml, cropped);
            (xml, Change::Crop(None))
        };
        let turned = made(Change::Orientation(Some(6)));
        let cases = [
            damaged(r#"crs:CropLeft="0.1""#, r#"crs:CropLeft="far left""#),
            damaged(r#"crs:CropLeft="0.1""#, ""),
            damaged(r#"crs:HasCrop="True""#, r#"crs:HasCrop="yes""#),
            damaged(r#"crs:HasCrop="True""#, ""),
            damaged(r#"crs:CropAngle="0""#, r#"crs:CropAngle="straight""#),
            (turned.replace("\"6\"", "\"9\""), Change::Orientation(None)),
            (
                turned.replace("\"6\"", "\"on its side\""),
                Change::Orientation(None),
            ),
        ];
        for (xml, clear) in cases {
            let read = fields(&xml).unwrap();
            let crop = matches!(clear, Change::Crop(_)).then_some(SavedCrop::Damaged);
            assert_eq!((read.crop, read.orientation), (crop, None), "{xml}");
            // Clearing any of the others keeps the marker, and what can't be read.
            let mut left = xml;
            for change in [
                Change::Mark(None),
                Change::Orientation(None),
                Change::Crop(None),
                Change::Border(None),
            ] {
                if std::mem::discriminant(&change) != std::mem::discriminant(&clear) {
                    left = with_change(Some(&left), change).unwrap().unwrap();
                    assert!(left.contains(r#"cerno:Created="True""#), "{left}");
                }
            }
            assert_eq!(with_change(Some(&left), clear).unwrap(), None, "{left}");
            // One that another app made is never deleted.
            let other = left.replace(r#"cerno:Created="True""#, "");
            assert!(with_change(Some(&other), clear).unwrap().is_some());
        }
    }

    #[test]
    fn another_apps_damaged_crop_keeps_the_marker_until_its_removed() {
        let marked = with_mark(None, Some(&Mark::Delete)).unwrap().unwrap();
        let mut left = marked.replace(
            r#"rdf:about="""#,
            r#"rdf:about="" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:HasCrop="True" crs:CropLeft="far left""#,
        );
        for clear in [
            Change::Mark(None),
            Change::Orientation(None),
            Change::Border(None),
        ] {
            left = with_change(Some(&left), clear).unwrap().unwrap();
            assert!(left.contains("far left"), "{left}");
            assert!(left.contains(r#"cerno:Created="True""#), "{left}");
        }
        // The namespace that the other app declared keeps the file.
        let cleared = with_crop(Some(&left), None).unwrap().unwrap();
        assert!(!cleared.contains("far left"), "{cleared}");
        assert!(!cleared.contains("cerno:Created"), "{cleared}");
    }

    #[test]
    fn a_crop_that_is_switched_off_doesnt_keep_the_marker() {
        let marked = with_mark(None, Some(&Mark::Delete)).unwrap().unwrap();
        let off = marked.replace(
            r#"rdf:about="""#,
            r#"rdf:about="" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:HasCrop="False" crs:CropLeft="0.2""#,
        );
        let cleared = with_mark(Some(&off), None).unwrap().unwrap();
        assert!(!cleared.contains("cerno:Created"), "{cleared}");
        assert_eq!(with_crop(Some(&cleared), None).unwrap(), Some(cleared));
    }

    #[test]
    fn clearing_a_switched_off_crop_leaves_it_alone_when_cerno_added_crs() {
        let ours = with_crop(None, Some(crop([0.1, 0.1, 0.9, 0.9])))
            .unwrap()
            .unwrap();
        assert!(ours.contains("cerno:AddedCrs"), "{ours}");
        let off = ours.replacen(r#"crs:HasCrop="True""#, r#"crs:HasCrop="False""#, 1);
        assert_ne!(off, ours);
        assert_eq!(with_crop(Some(&off), None).unwrap(), Some(off));

        let marked = with_mark(None, Some(&Mark::Delete)).unwrap().unwrap();
        let both = cropped(&marked, Some(crop([0.1, 0.1, 0.9, 0.9]))).unwrap();
        let both_off = both.replacen(r#"crs:HasCrop="True""#, r#"crs:HasCrop="False""#, 1);
        assert_ne!(both_off, both);
        assert_eq!(with_crop(Some(&both_off), None).unwrap(), Some(both_off));

        let existing = cropped(NO_XMP, Some(crop([0.1, 0.1, 0.9, 0.9]))).unwrap();
        assert!(existing.contains("cerno:AddedCrs"), "{existing}");
        let existing_off = existing.replacen(r#"crs:HasCrop="True""#, r#"crs:HasCrop="False""#, 1);
        assert_ne!(existing_off, existing);
        assert_eq!(
            with_crop(Some(&existing_off), None).unwrap(),
            Some(existing_off)
        );
    }

    #[test]
    fn bordering_and_clearing_gives_back_another_apps_bytes() {
        // The last has a field with a border's name that holds elements, which can't be Cerno's.
        let odd = wrap(
            "",
            "<cerno:BorderText><rdf:Bag><rdf:li>film</rdf:li></rdf:Bag></cerno:BorderText>",
        );
        for original in [BRIDGE, NO_XMP, &digikam("2"), &lightroom("1.25"), &odd] {
            assert_eq!(fields(original).unwrap().border, None);
            let border = Border::default();
            let once = with_border(Some(original), Some(border)).unwrap().unwrap();
            assert_eq!(fields(&once).unwrap().border, Some(border));
            assert!(!once.contains("cerno:Created"), "{once}");
            assert_eq!(
                with_border(Some(&once), None).unwrap().as_deref(),
                Some(original)
            );
        }
    }

    #[test]
    fn a_mark_a_turn_a_crop_and_a_border_are_each_cleared_without_changing_the_others() {
        let changes = [
            Change::Mark(Some(&Mark::Delete)),
            Change::Orientation(Some(6)),
            Change::Crop(Some(crop([0.1, 0.05, 0.8, 0.95]))),
            Change::Border(Some(Border::default())),
        ];
        let make = |original: Option<&str>, changes: &[Change]| {
            changes
                .iter()
                .fold(original.map(str::to_owned), |xml, change| {
                    with_change(xml.as_deref(), *change).unwrap()
                })
        };
        let orders = (0..256)
            .map(|n| [n % 4, n / 4 % 4, n / 16 % 4, n / 64])
            .filter(|order| (0..4).all(|i| order.contains(&i)));
        for original in [None, Some(BRIDGE), Some(NO_XMP), Some(&digikam("2"))] {
            for order in orders.clone() {
                let mut xml = make(original, &changes);
                for (gone, i) in (1..).zip(order) {
                    let before = fields(xml.as_deref().unwrap()).unwrap();
                    xml = with_change(xml.as_deref(), clear(changes[i])).unwrap();
                    let expected = match i {
                        0 => Fields {
                            mark: None,
                            ..before
                        },
                        1 => Fields {
                            orientation: None,
                            ..before
                        },
                        2 => Fields {
                            crop: None,
                            ..before
                        },
                        _ => Fields {
                            border: None,
                            ..before
                        },
                    };
                    if gone < changes.len() {
                        let xml = xml.as_deref().unwrap();
                        assert_eq!(fields(xml).unwrap(), expected);
                        let created = xml.contains("cerno:Created");
                        assert_eq!(created, original.is_none(), "{xml}");
                    }
                }
                assert_eq!(xml.as_deref(), original, "cleared in the order {order:?}");
            }
        }
    }

    #[test]
    fn a_crop_another_app_removed_leaves_nothing_of_cernos_behind() {
        let marked = with_mark(None, Some(&Mark::Delete)).unwrap().unwrap();
        let mut both = cropped(&marked, Some(crop([0.1, 0.1, 0.9, 0.9]))).unwrap();
        while let Some(at) = both.find("\n   crs:") {
            let end = at + 1 + both[at + 1..].find(['\n', '/']).unwrap();
            both.replace_range(at..end, "");
        }
        assert!(both.contains("cerno:AddedCrs"), "{both}");
        assert_eq!(set(&both, None), None);
    }

    #[test]
    fn another_apps_crs_field_keeps_the_namespace_cerno_declared() {
        let ours = cropped(NO_XMP, Some(crop([0.1, 0.1, 0.9, 0.9]))).unwrap();
        let shared = ours.replace(
            r#"crs:HasCrop="True""#,
            r#"crs:HasCrop="True" crs:Exposure2012="+0.35""#,
        );
        let left = cropped(&shared, None).unwrap();
        assert!(left.contains("xmlns:crs") && left.contains("crs:Exposure2012"));
        assert!(!left.contains("cerno") && !left.contains("Crop"), "{left}");
    }
}
