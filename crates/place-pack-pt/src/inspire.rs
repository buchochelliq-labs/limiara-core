//! The statistics office's own files: one GML file for each municipality, in
//! the schema for addresses that the INSPIRE directive sets for every member
//! state (`Addresses.xsd`, version 4).
//!
//! In it an address holds its door number, floor and unit, and points at
//! features of the same file for the rest: the street's name, the postcode
//! and the area.
//!
//! **Written from the schema, and tried on made-up files only**: the office's
//! site was down when this was written. So nothing is guessed. A file that
//! is not as the schema says, or that points at a feature it does not have,
//! is an error, and never an address without its street.

use crate::plane::{Point, Zone};
use crate::source::{postcode, Address, Each, SourceError};
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use std::collections::HashMap;
use std::io::BufRead;

/// The longest text of one element, in bytes.
const MOST_TEXT: usize = 1000;
/// The deepest elements are nested.
const MOST_DEPTH: usize = 64;

/// What an address points at, by its `gml:id`.
enum Part {
    Street(String),
    /// The postcode, and the postal town's name.
    Postal(String, String),
    /// A named part of a municipality.
    Area(String),
    /// A municipality, a district, the country: not used, as the parish
    /// limits say it.
    Unit,
}

#[derive(Default)]
struct Raw {
    number: String,
    extensions: String,
    unit: String,
    floor: String,
    parts: Vec<String>,
    point: Option<Option<Point>>,
}

#[derive(Default)]
enum Feature {
    #[default]
    None,
    Address(Raw),
    Part(String, Part),
}

#[derive(Default)]
struct State {
    /// The elements open now, by their names without prefix.
    path: Vec<String>,
    text: String,
    feature: Feature,
    /// How many elements were open when the feature began.
    outside: usize,
    /// The door number, floor or unit being read, and what it is.
    designator: String,
    designator_type: String,
    /// The EPSG code of the position being read.
    epsg: Option<u32>,
    addresses: Vec<Raw>,
    parts: HashMap<String, Part>,
}

/// Reads one file. Its features may be in any order, so the addresses of a
/// file are held until its end.
pub fn read(source: impl BufRead, each: Each<'_>) -> Result<(), SourceError> {
    let mut reader = Reader::from_reader(source);
    reader.config_mut().expand_empty_elements = true;
    let mut state = State::default();
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        let at = reader.buffer_position();
        let xml = |error: &dyn std::fmt::Display| SourceError::Xml(at, error.to_string());
        match reader
            .read_event_into(&mut buffer)
            .map_err(|error| xml(&error))?
        {
            Event::Start(start) => state.start(&start).map_err(|error| match error {
                Wrong::Xml(error) => xml(&error),
                Wrong::Schema(what) => SourceError::Schema(what),
            })?,
            Event::End(_) => state.end()?,
            Event::Text(text) => state.add(&text.decode().map_err(|error| xml(&error))?)?,
            Event::CData(text) => state.add(&text.decode().map_err(|error| xml(&error))?)?,
            Event::GeneralRef(name) => {
                let known = match name.resolve_char_ref().map_err(|error| xml(&error))? {
                    Some(c) => c,
                    None => match &*name.decode().map_err(|error| xml(&error))? {
                        "amp" => '&',
                        "lt" => '<',
                        "gt" => '>',
                        "quot" => '"',
                        "apos" => '\'',
                        _ => return Err(xml(&"an entity it does not explain")),
                    },
                };
                state.add(known.encode_utf8(&mut [0; 4]))?;
            }
            // A file may define words of its own in one: none of these need to.
            Event::DocType(_) => return Err(xml(&"a document type is not accepted")),
            Event::Eof if state.path.is_empty() => break,
            Event::Eof => return Err(xml(&"it ends early")),
            Event::Comment(_) | Event::Decl(_) | Event::PI(_) | Event::Empty(_) => {}
        }
    }
    if state.addresses.is_empty() {
        return Err(SourceError::Schema("it has no address".into()));
    }
    for raw in std::mem::take(&mut state.addresses) {
        each(state.whole(raw)?);
    }
    Ok(())
}

enum Wrong {
    Xml(quick_xml::Error),
    Schema(String),
}

/// The last part of a link: `#a1`, or a codelist's address for a word.
fn last(link: &str) -> &str {
    link.rsplit(['#', '/']).next().unwrap_or(link)
}

impl State {
    fn start(&mut self, start: &BytesStart<'_>) -> Result<(), Wrong> {
        if self.path.len() >= MOST_DEPTH {
            return Err(Wrong::Schema("its elements are nested too deep".into()));
        }
        let name = String::from_utf8_lossy(start.local_name().as_ref()).into_owned();
        let (mut id, mut link) = (String::new(), None);
        for attribute in start.attributes() {
            let attribute = attribute.map_err(|error| Wrong::Xml(error.into()))?;
            let value = attribute
                .normalized_value(XmlVersion::Implicit1_0)
                .map_err(Wrong::Xml)?;
            match attribute.key.local_name().as_ref() {
                b"id" => id = value.into_owned(),
                b"href" => link = Some(value.into_owned()),
                b"srsName" => self.epsg = last(value.rsplit(':').next().unwrap_or("")).parse().ok(),
                _ => {}
            }
        }
        if matches!(self.feature, Feature::None) {
            self.feature = match name.as_str() {
                "Address" => Feature::Address(Raw::default()),
                "ThoroughfareName" => Feature::Part(id, Part::Street(String::new())),
                "PostalDescriptor" => Feature::Part(id, Part::Postal(String::new(), String::new())),
                "AddressAreaName" => Feature::Part(id, Part::Area(String::new())),
                "AdminUnitName" => Feature::Part(id, Part::Unit),
                _ => Feature::None,
            };
            self.outside = self.path.len();
        } else if let (Feature::Address(raw), Some(link)) = (&mut self.feature, link) {
            match name.as_str() {
                "component" => raw.parts.push(last(&link).to_owned()),
                "type" => self.designator_type = last(&link).to_owned(),
                _ => {}
            }
        }
        self.path.push(name);
        self.text.clear();
        Ok(())
    }

    fn add(&mut self, text: &str) -> Result<(), SourceError> {
        if self.text.len() + text.len() > MOST_TEXT {
            return Err(SourceError::Schema("one of its texts is too long".into()));
        }
        self.text.push_str(text);
        Ok(())
    }

    fn end(&mut self) -> Result<(), SourceError> {
        let text = std::mem::take(&mut self.text).trim().to_owned();
        let name = self.path.pop().unwrap_or_default();
        let parent = self.path.last().map_or("", String::as_str);
        let inside = |name: &str| self.path.iter().any(|own| own == name);
        match &mut self.feature {
            Feature::None => {}
            Feature::Address(raw) => match name.as_str() {
                "designator" if parent == "LocatorDesignator" => self.designator = text,
                "type" if parent == "LocatorDesignator" && !text.is_empty() => {
                    self.designator_type = last(&text).to_owned();
                }
                "LocatorDesignator" => {
                    let value = std::mem::take(&mut self.designator);
                    match std::mem::take(&mut self.designator_type).as_str() {
                        "addressNumber" => raw.number = value,
                        "addressNumberExtension" | "addressNumber2ndExtension" => {
                            raw.extensions.push_str(&value);
                        }
                        "unitIdentifier" => raw.unit = value,
                        "floorIdentifier" => raw.floor = value,
                        "" => {
                            return Err(SourceError::Schema(
                                "a designator does not say what it is".into(),
                            ))
                        }
                        // A staircase, a building: typed by hand.
                        _ => {}
                    }
                }
                // The first position is the one the schema calls the default.
                "pos" if raw.point.is_none() => raw.point = Some(point(self.epsg, &text)?),
                _ => {}
            },
            Feature::Part(_, part) => match (part, name.as_str()) {
                (Part::Street(street), "text") if street.is_empty() => *street = text,
                (Part::Area(area), "text") if area.is_empty() => *area = text,
                (Part::Postal(_, town), "text") if town.is_empty() && inside("postName") => {
                    *town = text;
                }
                (Part::Postal(code, _), "postCode") => *code = text,
                _ => {}
            },
        }
        if self.path.len() == self.outside {
            match std::mem::take(&mut self.feature) {
                Feature::None => {}
                Feature::Address(raw) => self.addresses.push(raw),
                Feature::Part(id, part) => {
                    if self.parts.insert(id.clone(), part).is_some() {
                        return Err(SourceError::Schema(format!("{id} is there twice")));
                    }
                }
            }
        }
        Ok(())
    }

    fn whole(&self, raw: Raw) -> Result<Address, SourceError> {
        let mut address = Address {
            street: String::new(),
            house: [raw.number, raw.extensions]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" "),
            unit: raw.unit,
            floor: raw.floor,
            postcode: None,
            locality: String::new(),
            point: raw.point.flatten(),
        };
        let mut area = "";
        for id in &raw.parts {
            match self.parts.get(id) {
                Some(Part::Street(street)) => address.street.clone_from(street),
                Some(Part::Postal(code, town)) => {
                    address.postcode = postcode(code);
                    address.locality.clone_from(town);
                }
                Some(Part::Area(name)) => area = name,
                Some(Part::Unit) => {}
                None => {
                    return Err(SourceError::Schema(format!(
                        "an address points at {id}, which the file does not have"
                    )))
                }
            }
        }
        if address.locality.is_empty() {
            address.locality = area.to_owned();
        }
        Ok(address)
    }
}

/// The position in `text`, by the map it says it is on.
fn point(epsg: Option<u32>, text: &str) -> Result<Option<Point>, SourceError> {
    let numbers: Vec<f64> = text.split_whitespace().flat_map(str::parse).collect();
    let [first, second, ..] = numbers[..] else {
        return Err(SourceError::Schema("a position is not two numbers".into()));
    };
    match epsg {
        // Degrees, the latitude first, as these codes define them.
        Some(4258 | 4326) => Ok(Point::of_degrees(second, first)),
        Some(epsg) if Zone::of_epsg(epsg).is_some() => Ok(Zone::of_epsg(epsg).map(|zone| Point {
            zone,
            x: first,
            y: second,
        })),
        other => Err(SourceError::Schema(format!(
            "its positions are on an unknown map: {other:?}"
        ))),
    }
}
