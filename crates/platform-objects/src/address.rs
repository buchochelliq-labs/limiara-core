//! Address field values (ADR 0041).
//!
//! An address is stored as one JSON object on the record, with only the
//! parts that hold a value:
//!
//! ```json
//! {"line1": "10 Downing Street", "locality": "London",
//!  "postcode": "SW1A 2AA", "country": "GB",
//!  "latitude": 51.5034, "longitude": -0.1276}
//! ```
//!
//! A house or building name, a flat or other unit and a floor have parts
//! of their own (`building`, `unit`, `floor`; ADR 0053 §3), kept as they
//! are written, and a property reference comes as `reference_type` and
//! `reference` together (ADR 0053 §4).
//!
//! Every text part is trimmed, put in Unicode normalisation form C, holds
//! no control, format (bidirectional overrides, zero-width characters),
//! private-use, unassigned or line and paragraph separator characters, and
//! has a length limit; the country is an ISO 3166-1 alpha-2 code, kept in
//! capitals; the coordinates come together or not at all. An object with
//! no part clears the field.
//!
//! The record index holds one text row per indexed part, prefixed with the
//! part's name (`locality:london`), so the query language filters on a part
//! through the same index the other fields use, on both stores, plus one
//! row, [`PRESENT_KEY`], for any address, so a null test on the whole
//! address holds when no indexed part has a value.

use serde_json::{Map, Number, Value};
use unicode_normalization::UnicodeNormalization;
use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};

/// A part of an address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AddressPart {
    Line1,
    Line2,
    Locality,
    Region,
    Postcode,
    Country,
    /// A house or building name (ADR 0053 §3).
    Building,
    /// A flat, apartment, side or other unit, as it is written.
    Unit,
    /// The floor, as it is written.
    Floor,
}

impl AddressPart {
    /// The text parts. How an address is written is [`lines`]' to say.
    pub const ALL: [AddressPart; 9] = [
        Self::Line1,
        Self::Line2,
        Self::Locality,
        Self::Region,
        Self::Postcode,
        Self::Country,
        Self::Building,
        Self::Unit,
        Self::Floor,
    ];

    /// The parts the record index holds, so queries filter on them.
    pub const INDEXED: [AddressPart; 4] =
        [Self::Locality, Self::Region, Self::Postcode, Self::Country];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Line1 => "line1",
            Self::Line2 => "line2",
            Self::Locality => "locality",
            Self::Region => "region",
            Self::Postcode => "postcode",
            Self::Country => "country",
            Self::Building => "building",
            Self::Unit => "unit",
            Self::Floor => "floor",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|part| part.as_str() == name)
    }

    /// The most characters the part holds.
    pub fn max_chars(self) -> usize {
        match self {
            Self::Line1 | Self::Line2 => LINE_MAX,
            Self::Locality | Self::Region => LOCALITY_MAX,
            Self::Postcode => POSTCODE_MAX,
            Self::Country => 2,
            Self::Building => BUILDING_MAX,
            Self::Unit => UNIT_MAX,
            Self::Floor => FLOOR_MAX,
        }
    }

    /// Whether queries can filter on the part.
    pub fn is_indexed(self) -> bool {
        Self::INDEXED.contains(&self)
    }

    /// The record index text a part's value is kept under, or a filter
    /// compares with: the part's name, a colon, then the value in
    /// normalisation form C and without case, so a precomposed and a
    /// decomposed spelling find each other.
    pub fn index_key(self, value: &str) -> String {
        let composed: String = value.nfc().collect();
        format!("{}:{}", self.as_str(), crate::values::name_key(&composed))
    }
}

/// The longest street line, in characters.
pub const LINE_MAX: usize = 200;
/// The longest locality or region, in characters.
pub const LOCALITY_MAX: usize = 100;
/// The longest postcode, in characters.
pub const POSTCODE_MAX: usize = 20;
/// The longest house or building name, in characters.
pub const BUILDING_MAX: usize = 100;
/// The longest flat or other unit, in characters.
pub const UNIT_MAX: usize = 50;
/// The longest floor, in characters.
pub const FLOOR_MAX: usize = 20;

pub const LATITUDE: &str = "latitude";
pub const LONGITUDE: &str = "longitude";
/// Which property reference `reference` is: a [`ReferenceType`].
pub const REFERENCE_TYPE: &str = "reference_type";
/// The property reference's value.
pub const REFERENCE: &str = "reference";

/// A kind of property reference: an official identifier of the registered
/// property an address names (ADR 0053 §4). The list is closed, and each
/// kind has a rule its value follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReferenceType {
    /// The United Kingdom's Unique Property Reference Number: 1 to 12
    /// ASCII digits.
    Uprn,
}

impl ReferenceType {
    pub const ALL: [ReferenceType; 1] = [Self::Uprn];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Uprn => "uprn",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == name)
    }

    /// The country whose properties the kind names, when it has one: an
    /// address that names another country cannot carry it.
    pub fn country(self) -> Option<&'static str> {
        match self {
            Self::Uprn => Some("GB"),
        }
    }

    /// Whether `value` follows the kind's rule.
    pub fn accepts(self, value: &str) -> bool {
        match self {
            Self::Uprn => {
                (1..=12).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_digit())
            }
        }
    }
}

/// Why an address value is refused. Each maps to a stable error code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddressError {
    /// Not a JSON object, or a part that is not text or a number.
    Shape(String),
    /// A key that is not an address part.
    UnknownPart(String),
    /// A part that is too long or holds a character it may not: see
    /// [`is_refused_char`].
    Part(AddressPart),
    /// A country that is not an ISO 3166-1 alpha-2 code.
    Country,
    /// Coordinates out of range, or only one of them.
    Coordinates,
    /// A property reference of an unknown type, one that breaks its type's
    /// rule, a type and a value that do not come together, a reference
    /// beside no text part, or one beside another country than its type's.
    Reference,
}

impl AddressError {
    /// The stable error code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Shape(_) => "records.value_type",
            Self::UnknownPart(_) => "records.address_part_unknown",
            Self::Part(_) => "records.address_part_invalid",
            Self::Country => "records.address_country_invalid",
            Self::Coordinates => "records.address_coordinates_invalid",
            Self::Reference => "records.address_reference_invalid",
        }
    }

    /// What a person reads.
    pub fn detail(&self) -> String {
        match self {
            Self::Shape(detail) => detail.clone(),
            Self::UnknownPart(key) => format!(
                "{key} is not part of an address; use building, unit, floor, line1, line2, locality, region, postcode, country, latitude, longitude, reference_type and reference"
            ),
            Self::Part(part) => format!(
                "{} has at most {} printable characters",
                part.as_str(),
                part.max_chars()
            ),
            Self::Country => {
                "country is a two-letter ISO 3166-1 code, such as FR or GB".to_owned()
            }
            Self::Coordinates => "give both latitude (-90 to 90) and longitude (-180 to 180), or neither".to_owned(),
            Self::Reference => "give both reference_type and reference, or neither, beside at least one text part; a uprn reference is 1 to 12 digits, and the country, when the address gives one, is GB".to_owned(),
        }
    }
}

/// ISO 3166-1 alpha-2 codes, officially assigned, plus `XK`, the code in
/// common use for Kosovo. Sorted, for a binary search.
pub const COUNTRY_CODES: [&str; 250] = [
    "AD", "AE", "AF", "AG", "AI", "AL", "AM", "AO", "AQ", "AR", "AS", "AT", "AU", "AW", "AX", "AZ",
    "BA", "BB", "BD", "BE", "BF", "BG", "BH", "BI", "BJ", "BL", "BM", "BN", "BO", "BQ", "BR", "BS",
    "BT", "BV", "BW", "BY", "BZ", "CA", "CC", "CD", "CF", "CG", "CH", "CI", "CK", "CL", "CM", "CN",
    "CO", "CR", "CU", "CV", "CW", "CX", "CY", "CZ", "DE", "DJ", "DK", "DM", "DO", "DZ", "EC", "EE",
    "EG", "EH", "ER", "ES", "ET", "FI", "FJ", "FK", "FM", "FO", "FR", "GA", "GB", "GD", "GE", "GF",
    "GG", "GH", "GI", "GL", "GM", "GN", "GP", "GQ", "GR", "GS", "GT", "GU", "GW", "GY", "HK", "HM",
    "HN", "HR", "HT", "HU", "ID", "IE", "IL", "IM", "IN", "IO", "IQ", "IR", "IS", "IT", "JE", "JM",
    "JO", "JP", "KE", "KG", "KH", "KI", "KM", "KN", "KP", "KR", "KW", "KY", "KZ", "LA", "LB", "LC",
    "LI", "LK", "LR", "LS", "LT", "LU", "LV", "LY", "MA", "MC", "MD", "ME", "MF", "MG", "MH", "MK",
    "ML", "MM", "MN", "MO", "MP", "MQ", "MR", "MS", "MT", "MU", "MV", "MW", "MX", "MY", "MZ", "NA",
    "NC", "NE", "NF", "NG", "NI", "NL", "NO", "NP", "NR", "NU", "NZ", "OM", "PA", "PE", "PF", "PG",
    "PH", "PK", "PL", "PM", "PN", "PR", "PS", "PT", "PW", "PY", "QA", "RE", "RO", "RS", "RU", "RW",
    "SA", "SB", "SC", "SD", "SE", "SG", "SH", "SI", "SJ", "SK", "SL", "SM", "SN", "SO", "SR", "SS",
    "ST", "SV", "SX", "SY", "SZ", "TC", "TD", "TF", "TG", "TH", "TJ", "TK", "TL", "TM", "TN", "TO",
    "TR", "TT", "TV", "TW", "TZ", "UA", "UG", "UM", "US", "UY", "UZ", "VA", "VC", "VE", "VG", "VI",
    "VN", "VU", "WF", "WS", "XK", "YE", "YT", "ZA", "ZM", "ZW",
];

/// Whether `code` is a country code an address accepts, in capitals.
pub fn is_country(code: &str) -> bool {
    COUNTRY_CODES.binary_search(&code).is_ok()
}

/// `code` as a country code an address accepts: two capitals, nothing else.
pub fn country_code(code: &str) -> Option<&'static str> {
    let at = COUNTRY_CODES.binary_search(&code).ok()?;
    COUNTRY_CODES.get(at).copied()
}

fn coordinate(value: Option<&Value>, limit: f64) -> Result<Option<f64>, AddressError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => match number.as_f64() {
            Some(degrees) if degrees.is_finite() && (-limit..=limit).contains(&degrees) => {
                Ok(Some(degrees))
            }
            _ => Err(AddressError::Coordinates),
        },
        Some(_) => Err(AddressError::Coordinates),
    }
}

/// Whether a part may not hold `c`: a control character, a format
/// character (among them the bidirectional embeddings, overrides and
/// isolates, U+061C, the zero-width characters and U+FEFF), a private-use
/// or unassigned code point, or a line or paragraph separator. Any of them
/// would let an address show differently from what it holds, or reorder
/// the text around it where it is displayed.
pub fn is_refused_char(c: char) -> bool {
    c.is_control()
        || matches!(
            c.general_category(),
            GeneralCategory::Format
                | GeneralCategory::PrivateUse
                | GeneralCategory::Unassigned
                | GeneralCategory::Surrogate
                | GeneralCategory::LineSeparator
                | GeneralCategory::ParagraphSeparator
        )
}

/// Validates and normalises an address. `None` means the field is cleared.
pub fn normalise(value: &Value) -> Result<Option<Value>, AddressError> {
    let shape = || AddressError::Shape("enter an address as an object of its parts".to_owned());
    let input = value.as_object().ok_or_else(shape)?;
    let mut stored = Map::new();
    // Every key is known, so nothing free-form reaches the document.
    let mut unknown: Vec<&String> = input
        .keys()
        .filter(|key| {
            AddressPart::parse(key).is_none()
                && ![LATITUDE, LONGITUDE, REFERENCE_TYPE, REFERENCE].contains(&key.as_str())
        })
        .collect();
    unknown.sort();
    if let Some(key) = unknown.first() {
        // A key is echoed back only when it is short and printable.
        let shown = if key.chars().count() <= 40 && !key.chars().any(is_refused_char) {
            (*key).clone()
        } else {
            "a key".to_owned()
        };
        return Err(AddressError::UnknownPart(shown));
    }
    for part in AddressPart::ALL {
        let text = match input.get(part.as_str()) {
            None | Some(Value::Null) => continue,
            Some(Value::String(text)) => text.trim(),
            Some(_) => return Err(AddressError::Shape(format!("{} is text", part.as_str()))),
        };
        if text.is_empty() {
            continue;
        }
        // A country is checked against the codes alone.
        let composed: String;
        let text = if part == AddressPart::Country {
            text
        } else {
            composed = text.nfc().collect();
            if composed.chars().count() > part.max_chars() || composed.chars().any(is_refused_char)
            {
                return Err(AddressError::Part(part));
            }
            composed.as_str()
        };
        let text = if part == AddressPart::Country {
            let code = text.to_ascii_uppercase();
            if !is_country(&code) {
                return Err(AddressError::Country);
            }
            code
        } else {
            text.to_owned()
        };
        stored.insert(part.as_str().to_owned(), Value::String(text));
    }
    let latitude = coordinate(input.get(LATITUDE), 90.0)?;
    let longitude = coordinate(input.get(LONGITUDE), 180.0)?;
    match (latitude, longitude) {
        (Some(latitude), Some(longitude)) => {
            let number = |degrees: f64| {
                Number::from_f64(degrees)
                    .map(Value::Number)
                    .ok_or(AddressError::Coordinates)
            };
            stored.insert(LATITUDE.to_owned(), number(latitude)?);
            stored.insert(LONGITUDE.to_owned(), number(longitude)?);
        }
        (None, None) => {}
        _ => return Err(AddressError::Coordinates),
    }
    if let Some((kind, reference)) = reference(input)? {
        // A reference names a written address, in the country its type is
        // for when the address names one.
        let country = stored
            .get(AddressPart::Country.as_str())
            .and_then(Value::as_str);
        let written = AddressPart::ALL
            .iter()
            .any(|part| stored.contains_key(part.as_str()));
        let abroad = matches!((kind.country(), country), (Some(own), Some(named)) if own != named);
        if !written || abroad {
            return Err(AddressError::Reference);
        }
        stored.insert(
            REFERENCE_TYPE.to_owned(),
            Value::String(kind.as_str().to_owned()),
        );
        stored.insert(REFERENCE.to_owned(), Value::String(reference));
    }
    Ok((!stored.is_empty()).then_some(Value::Object(stored)))
}

/// The property reference `input` gives, checked: its type from the closed
/// list, and a value that follows the type's rule. `None` when it gives
/// neither. The type is exact, so it is not trimmed; the value is.
fn reference(input: &Map<String, Value>) -> Result<Option<(ReferenceType, String)>, AddressError> {
    let text = |key: &str| match input.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.as_str()).filter(|text| !text.is_empty())),
        Some(_) => Err(AddressError::Reference),
    };
    let value = text(REFERENCE)?
        .map(str::trim)
        .filter(|text| !text.is_empty());
    match (text(REFERENCE_TYPE)?, value) {
        (None, None) => Ok(None),
        (Some(kind), Some(value)) => ReferenceType::parse(kind)
            .filter(|kind| kind.accepts(value))
            .map(|kind| Some((kind, value.to_owned())))
            .ok_or(AddressError::Reference),
        _ => Err(AddressError::Reference),
    }
}

/// A stored part's text, if it holds one.
pub fn part(value: &Value, part: AddressPart) -> Option<&str> {
    value
        .get(part.as_str())
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
}

/// The record index row every stored address has, whatever its parts, so
/// `field = null` and `field != null` hold for an address of street lines or
/// coordinates alone. It has no `part:` prefix, so no part filter (each of
/// which compares with or matches `<part>:…`) can find it.
pub const PRESENT_KEY: &str = "*";

/// The record index rows a stored address contributes: one per indexed
/// part that holds a value, then [`PRESENT_KEY`].
pub fn index_keys(value: &Value) -> Vec<String> {
    let mut keys: Vec<String> = AddressPart::INDEXED
        .into_iter()
        .filter_map(|indexed| part(value, indexed).map(|text| indexed.index_key(text)))
        .collect();
    if value.as_object().is_some_and(|parts| !parts.is_empty()) {
        keys.push(PRESENT_KEY.to_owned());
    }
    keys
}

/// Countries that write the house number before the street, and so the
/// unit and the building before both (ADR 0053 §3). Sorted, for a binary
/// search. Every other country writes the street first until it is given
/// its own rule.
pub const NUMBER_FIRST: [&str; 11] = [
    "AU", "CA", "FR", "GB", "IE", "IN", "NZ", "PH", "SG", "US", "ZA",
];

/// Whether `country`, a code in capitals, writes the number first.
pub fn is_number_first(country: &str) -> bool {
    NUMBER_FIRST.binary_search(&country).is_ok()
}

/// The address as lines. The building, unit and floor go where the
/// address's country writes them (ADR 0053 §3):
///
/// - number first: the unit and the floor, the building, then the street
///   lines;
/// - street first, and no country: the building, the first street line
///   with the floor and the unit after it, then the second street line.
///
/// Then the locality, region and postcode on one line, then the country
/// code. A missing part leaves no gap, and the property reference is no
/// line.
pub fn lines(value: &Value) -> Vec<String> {
    let of = |named: AddressPart| part(value, named);
    let together = |parts: [Option<&str>; 2], separator: &str| {
        let held: Vec<&str> = parts.into_iter().flatten().collect();
        (!held.is_empty()).then(|| held.join(separator))
    };
    let own = |named: AddressPart| of(named).map(str::to_owned);
    let door = if of(AddressPart::Country).is_some_and(is_number_first) {
        [
            together([of(AddressPart::Unit), of(AddressPart::Floor)], ", "),
            own(AddressPart::Building),
            own(AddressPart::Line1),
            own(AddressPart::Line2),
        ]
    } else {
        let within = together([of(AddressPart::Floor), of(AddressPart::Unit)], " ");
        [
            own(AddressPart::Building),
            together([of(AddressPart::Line1), within.as_deref()], ", "),
            own(AddressPart::Line2),
            None,
        ]
    };
    let mut lines: Vec<String> = door.into_iter().flatten().collect();
    let place: Vec<&str> = [
        AddressPart::Locality,
        AddressPart::Region,
        AddressPart::Postcode,
    ]
    .into_iter()
    .filter_map(of)
    .collect();
    if !place.is_empty() {
        lines.push(place.join(" "));
    }
    if let Some(country) = of(AddressPart::Country) {
        lines.push(country.to_owned());
    }
    lines
}

/// The address on one line, its lines joined by commas, coordinates left
/// out. Search indexes this text, and a formula that reads an address field
/// reads it, so `CONTAINS`, `BEGINS` and `ISBLANK` take an address; no
/// formula may put it in a published event (`automations.field_not_publishable`).
/// The API and queries return the stored object, not this text; the device
/// assistant shows this text when it names an address.
pub fn text(value: &Value) -> String {
    lines(value).join(", ")
}

/// The words of `text` for comparing two spellings of one place: small
/// letters without accents, split at whatever is neither letter nor digit.
pub fn words(text: &str) -> Vec<String> {
    let folded: String = text
        .nfkd()
        .filter(|character| !unicode_normalization::char::is_combining_mark(*character))
        .flat_map(char::to_lowercase)
        .collect();
    folded
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn words_are_compared_without_accents_or_capitals() {
        assert_eq!(
            words("Praça  D. João I, 2.º"),
            ["praca", "d", "joao", "i", "2", "o"]
        );
        assert_eq!(words("2560-496"), ["2560", "496"]);
        assert!(words(" ,. ").is_empty());
    }

    #[test]
    fn country_codes_are_sorted_and_distinct() {
        assert!(COUNTRY_CODES.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(COUNTRY_CODES
            .iter()
            .all(|code| code.len() == 2 && code.chars().all(|c| c.is_ascii_uppercase())));
        assert!(is_country("FR") && is_country("XK") && !is_country("UK"));
        assert_eq!(country_code("PT"), Some("PT"));
        for not in ["pt", "PRT", "PT ", "419", "001", ""] {
            assert_eq!(country_code(not), None, "{not}");
        }
    }

    #[test]
    fn parts_are_trimmed_and_the_country_capitalised() {
        let stored = normalise(&json!({
            "line1": "  1 Rue de Rivoli ",
            "line2": "",
            "locality": "Paris",
            "postcode": "75001",
            "country": "fr",
            "latitude": 48.8606,
            "longitude": 2.3376,
        }))
        .expect("valid");
        assert_eq!(
            stored,
            Some(json!({
                "line1": "1 Rue de Rivoli",
                "locality": "Paris",
                "postcode": "75001",
                "country": "FR",
                "latitude": 48.8606,
                "longitude": 2.3376,
            }))
        );
        let stored = stored.expect("stored");
        assert_eq!(text(&stored), "1 Rue de Rivoli, Paris 75001, FR");
        assert_eq!(
            index_keys(&stored),
            [
                "locality:paris",
                "postcode:75001",
                "country:fr",
                PRESENT_KEY
            ]
        );
        // Street lines or coordinates alone still mark the address present.
        for alone in [
            json!({"line1": "Pier Head"}),
            json!({"latitude": 1.0, "longitude": 2.0}),
        ] {
            let stored = normalise(&alone).expect("valid").expect("stored");
            assert_eq!(index_keys(&stored), [PRESENT_KEY]);
        }
        // No part's key can equal or match it.
        assert!(AddressPart::ALL
            .iter()
            .all(|part| !part.index_key("").starts_with(PRESENT_KEY)));
    }

    #[test]
    fn an_empty_address_clears_the_field() {
        assert_eq!(normalise(&json!({})), Ok(None));
        assert_eq!(
            normalise(&json!({"line1": "  ", "country": null})),
            Ok(None)
        );
    }

    #[test]
    fn refusals_name_a_stable_code() {
        let code = |value: Value| normalise(&value).map(|_| ()).map_err(|error| error.code());
        assert_eq!(code(json!("1 Main St")), Err("records.value_type"));
        assert_eq!(code(json!({"line1": 12})), Err("records.value_type"));
        assert_eq!(
            code(json!({"street": "x"})),
            Err("records.address_part_unknown")
        );
        assert_eq!(
            code(json!({"line1": "x".repeat(LINE_MAX + 1)})),
            Err("records.address_part_invalid")
        );
        assert_eq!(
            code(json!({"postcode": "x".repeat(POSTCODE_MAX + 1)})),
            Err("records.address_part_invalid")
        );
        assert_eq!(
            code(json!({"line1": "a\nb"})),
            Err("records.address_part_invalid")
        );
        assert_eq!(
            code(json!({"country": "UK"})),
            Err("records.address_country_invalid")
        );
        assert_eq!(
            code(json!({"country": "FRA"})),
            Err("records.address_country_invalid")
        );
        assert_eq!(
            code(json!({"latitude": 10.0})),
            Err("records.address_coordinates_invalid")
        );
        assert_eq!(
            code(json!({"latitude": 91.0, "longitude": 0.0})),
            Err("records.address_coordinates_invalid")
        );
        assert_eq!(
            code(json!({"latitude": 0.0, "longitude": -180.5})),
            Err("records.address_coordinates_invalid")
        );
        assert_eq!(
            code(json!({"latitude": "1", "longitude": "2"})),
            Err("records.address_coordinates_invalid")
        );
    }

    #[test]
    fn bidi_controls_and_invisible_characters_are_refused_in_every_part() {
        let code = |value: Value| normalise(&value).map(|_| ()).map_err(|error| error.code());
        // A right-to-left override would show "Main St" reversed.
        assert_eq!(
            code(json!({"line1": "1 \u{202E}tS niaM"})),
            Err("records.address_part_invalid")
        );
        let refused = [
            '\u{061C}',
            '\u{200B}',
            '\u{200C}',
            '\u{200D}',
            '\u{200E}',
            '\u{200F}',
            '\u{2028}',
            '\u{2029}',
            '\u{202A}',
            '\u{202B}',
            '\u{202C}',
            '\u{202D}',
            '\u{202E}',
            '\u{2060}',
            '\u{2061}',
            '\u{2062}',
            '\u{2063}',
            '\u{2064}',
            '\u{2066}',
            '\u{2067}',
            '\u{2068}',
            '\u{2069}',
            '\u{FEFF}',
            '\u{00AD}',
            '\u{E000}',
            '\u{F0000}',
            '\u{E0041}',
            '\u{0378}',
        ];
        for c in refused {
            assert!(is_refused_char(c), "U+{:04X}", u32::from(c));
            for part in [
                AddressPart::Line1,
                AddressPart::Line2,
                AddressPart::Locality,
                AddressPart::Region,
                AddressPart::Postcode,
                AddressPart::Building,
                AddressPart::Unit,
                AddressPart::Floor,
            ] {
                let mut value = Map::new();
                value.insert(part.as_str().to_owned(), json!(format!("a{c}b")));
                assert_eq!(
                    normalise(&Value::Object(value)),
                    Err(AddressError::Part(part)),
                    "U+{:04X} in {}",
                    u32::from(c),
                    part.as_str()
                );
            }
        }
        // A character in the middle of a word that is not one of those
        // passes, in any script.
        for allowed in [
            "Straße 5",
            "東京都",
            "Rhône",
            "شارع ١٢",
            "1 Rue de l'Église",
        ] {
            assert!(normalise(&json!({"line1": allowed})).is_ok(), "{allowed}");
        }
        assert_eq!(
            code(json!({"country": "F\u{200B}R"})),
            Err("records.address_country_invalid")
        );
    }

    #[test]
    fn parts_and_index_keys_are_in_normalisation_form_c() {
        // "Rhône" with a combining circumflex, and precomposed.
        let decomposed = "Rho\u{0302}ne";
        let precomposed = "Rh\u{00F4}ne";
        let stored = normalise(&json!({"region": decomposed, "line1": "Re\u{0301}sidence"}))
            .expect("valid")
            .expect("stored");
        assert_eq!(part(&stored, AddressPart::Region), Some(precomposed));
        assert_eq!(part(&stored, AddressPart::Line1), Some("R\u{00E9}sidence"));
        assert_eq!(
            AddressPart::Region.index_key(decomposed),
            AddressPart::Region.index_key(precomposed)
        );
        // The length limit counts the composed characters.
        let long = "e\u{0301}".repeat(LOCALITY_MAX);
        assert!(normalise(&json!({"locality": long})).is_ok());
    }

    #[test]
    fn an_unknown_key_is_echoed_only_when_printable() {
        let detail = |value: Value| normalise(&value).map_err(|error| error.detail());
        assert!(detail(json!({"street": "x"}))
            .expect_err("unknown")
            .starts_with("street "));
        assert!(detail(json!({"<script>\n": "x"}))
            .expect_err("unknown")
            .starts_with("a key "));
    }

    #[test]
    fn unit_parts_are_kept_as_written_within_their_limits() {
        // ADR 0053 §3.
        let stored = normalise(&json!({
            "building": "  Edifi\u{0301}cio Aurora ",
            "unit": " Esq ",
            "floor": "3.\u{00BA}",
            "line1": "Rua das Flores 12",
        }))
        .expect("valid")
        .expect("stored");
        assert_eq!(
            stored,
            json!({
                "building": "Edif\u{00ED}cio Aurora",
                "unit": "Esq",
                "floor": "3.\u{00BA}",
                "line1": "Rua das Flores 12",
            })
        );
        // None of them is indexed for queries.
        assert_eq!(index_keys(&stored), [PRESENT_KEY]);
        let code = |value: Value| normalise(&value).map(|_| ()).map_err(|error| error.code());
        for (name, most) in [("building", 100), ("unit", 50), ("floor", 20)] {
            let mut value = Map::new();
            value.insert(name.to_owned(), json!("x".repeat(most)));
            assert_eq!(code(Value::Object(value.clone())), Ok(()), "{name}");
            value.insert(name.to_owned(), json!("x".repeat(most + 1)));
            assert_eq!(
                code(Value::Object(value.clone())),
                Err("records.address_part_invalid"),
                "{name}"
            );
            value.insert(name.to_owned(), json!("a\u{202E}b"));
            assert_eq!(
                code(Value::Object(value.clone())),
                Err("records.address_part_invalid"),
                "{name}"
            );
            value.insert(name.to_owned(), json!(2));
            assert_eq!(
                code(Value::Object(value)),
                Err("records.value_type"),
                "{name}"
            );
        }
    }

    #[test]
    fn unit_parts_are_written_where_the_country_writes_them() {
        // Number first: unit and floor, then the building, then the street.
        let cottage = json!({
            "unit": "Flat 2", "building": "Rose Cottage", "line1": "12 High Street",
            "locality": "Ambleside", "postcode": "LA22 0AA", "country": "GB",
        });
        assert_eq!(
            lines(&cottage),
            [
                "Flat 2",
                "Rose Cottage",
                "12 High Street",
                "Ambleside LA22 0AA",
                "GB"
            ]
        );
        assert_eq!(
            text(
                &json!({"unit": "Flat 2", "floor": "Second floor", "line1": "1 Main St", "country": "US"})
            ),
            "Flat 2, Second floor, 1 Main St, US"
        );
        // Street first, and any country without its own rule: the building,
        // then the street with the floor and the unit after it.
        let flores = json!({
            "building": "Edifício Aurora", "line1": "Rua das Flores 12", "floor": "3.º",
            "unit": "Esq", "line2": "Chiado", "locality": "Lisboa", "postcode": "1100-148",
            "country": "PT",
        });
        assert_eq!(
            lines(&flores),
            [
                "Edifício Aurora",
                "Rua das Flores 12, 3.º Esq",
                "Chiado",
                "Lisboa 1100-148",
                "PT"
            ]
        );
        assert_eq!(
            text(&json!({"line1": "Rua das Flores 12", "unit": "Esq"})),
            "Rua das Flores 12, Esq"
        );
        // A missing part leaves no gap.
        assert_eq!(
            lines(&json!({"floor": "3.º", "unit": "B", "locality": "Porto"})),
            ["3.º B", "Porto"]
        );
        assert!(is_number_first("GB") && is_number_first("US") && !is_number_first("PT"));
        assert!(NUMBER_FIRST.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(NUMBER_FIRST.iter().all(|code| is_country(code)));
    }

    #[test]
    fn a_property_reference_comes_with_its_type_and_follows_its_rule() {
        // ADR 0053 §4.
        let stored = normalise(&json!({
            "line1": "12 High Street",
            "reference_type": "uprn",
            "reference": " 100023336956 ",
        }))
        .expect("valid")
        .expect("stored");
        assert_eq!(
            stored,
            json!({"line1": "12 High Street", "reference_type": "uprn", "reference": "100023336956"})
        );
        // It is no part of the address's text or of the record index.
        assert_eq!(text(&stored), "12 High Street");
        assert_eq!(index_keys(&stored), [PRESENT_KEY]);
        // Empty or null on both sides is no reference.
        assert_eq!(
            normalise(&json!({"line1": "x", "reference_type": "", "reference": null})),
            Ok(Some(json!({"line1": "x"})))
        );
        let code = |value: Value| normalise(&value).map(|_| ()).map_err(|error| error.code());
        // Each reference beside a street line, so only the reference is at fault.
        let beside = |reference: Value| {
            let mut value = reference.as_object().cloned().unwrap_or_default();
            value.insert("line1".to_owned(), json!("12 High Street"));
            Value::Object(value)
        };
        assert_eq!(
            code(beside(json!({"reference_type": "uprn", "reference": "1"}))),
            Ok(())
        );
        for refused in [
            json!({"reference": "100023336956"}),
            json!({"reference_type": "uprn"}),
            json!({"reference_type": "uprn", "reference": ""}),
            json!({"reference_type": "UPRN", "reference": "1"}),
            // The type is exact: it is not trimmed.
            json!({"reference_type": " uprn", "reference": "1"}),
            json!({"reference_type": "uprn ", "reference": "1"}),
            json!({"reference_type": "parcel", "reference": "1"}),
            json!({"reference_type": "uprn", "reference": "1234567890123"}),
            json!({"reference_type": "uprn", "reference": "12a"}),
            json!({"reference_type": "uprn", "reference": "12 34"}),
            json!({"reference_type": "uprn", "reference": "-12"}),
            // Digits of another script are not ASCII digits.
            json!({"reference_type": "uprn", "reference": "\u{0661}\u{0662}"}),
            json!({"reference_type": "uprn", "reference": "１２"}),
            json!({"reference_type": "uprn", "reference": "1\u{200B}2"}),
            json!({"reference_type": "uprn", "reference": 100023336956_u64}),
            json!({"reference_type": 1, "reference": "1"}),
        ] {
            assert_eq!(
                code(beside(refused.clone())),
                Err("records.address_reference_invalid"),
                "{refused}"
            );
        }
        // The detail does not read as though a country must be given.
        assert!(AddressError::Reference
            .detail()
            .contains("when the address gives one"));
        // The refusal never echoes what was sent.
        let detail = normalise(&beside(json!({"reference_type": "<b>", "reference": "1"})))
            .expect_err("refused")
            .detail();
        assert!(!detail.contains('<'), "{detail}");
    }

    #[test]
    fn a_reference_names_a_written_address_in_its_own_country() {
        let code = |value: Value| normalise(&value).map(|_| ()).map_err(|error| error.code());
        let uprn = |mut value: Value| {
            value["reference_type"] = json!("uprn");
            value["reference"] = json!("100023336956");
            value
        };
        // A reference alone, or beside coordinates alone, names no address.
        for alone in [json!({}), json!({"latitude": 54.4, "longitude": -2.9})] {
            assert_eq!(
                code(uprn(alone.clone())),
                Err("records.address_reference_invalid"),
                "{alone}"
            );
        }
        // A UPRN is the United Kingdom's: with no country, or with GB.
        assert_eq!(code(uprn(json!({"line1": "12 High Street"}))), Ok(()));
        assert_eq!(code(uprn(json!({"postcode": "LA22 0AA"}))), Ok(()));
        for country in ["GB", "gb"] {
            assert_eq!(
                code(uprn(json!({"line1": "12 High Street", "country": country}))),
                Ok(()),
                "{country}"
            );
        }
        for country in ["PT", "IE", "US"] {
            assert_eq!(
                code(uprn(
                    json!({"line1": "Rua das Flores 12", "country": country})
                )),
                Err("records.address_reference_invalid"),
                "{country}"
            );
        }
        // A country alone is a text part.
        assert_eq!(code(uprn(json!({"country": "GB"}))), Ok(()));
    }
}
