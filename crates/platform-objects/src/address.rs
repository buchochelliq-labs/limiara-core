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
//! Every text part is trimmed, holds no control characters and has a
//! length limit; the country is an ISO 3166-1 alpha-2 code, kept in
//! capitals; the coordinates come together or not at all. An object with
//! no part clears the field.
//!
//! The record index holds one text row per indexed part, prefixed with the
//! part's name (`locality:london`), so the query language filters on a part
//! through the same index the other fields use, on both stores.

use serde_json::{Map, Number, Value};

/// A part of an address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AddressPart {
    Line1,
    Line2,
    Locality,
    Region,
    Postcode,
    Country,
}

impl AddressPart {
    /// The text parts, in the order an address is written.
    pub const ALL: [AddressPart; 6] = [
        Self::Line1,
        Self::Line2,
        Self::Locality,
        Self::Region,
        Self::Postcode,
        Self::Country,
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
        }
    }

    /// Whether queries can filter on the part.
    pub fn is_indexed(self) -> bool {
        Self::INDEXED.contains(&self)
    }

    /// The record index text a part's value is kept under, or a filter
    /// compares with: the part's name, a colon, then the value without
    /// case.
    pub fn index_key(self, value: &str) -> String {
        format!("{}:{}", self.as_str(), crate::values::name_key(value))
    }
}

/// The longest street line, in characters.
pub const LINE_MAX: usize = 200;
/// The longest locality or region, in characters.
pub const LOCALITY_MAX: usize = 100;
/// The longest postcode, in characters.
pub const POSTCODE_MAX: usize = 20;

pub const LATITUDE: &str = "latitude";
pub const LONGITUDE: &str = "longitude";

/// Why an address value is refused. Each maps to a stable error code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddressError {
    /// Not a JSON object, or a part that is not text or a number.
    Shape(String),
    /// A key that is not an address part.
    UnknownPart(String),
    /// A part that is too long or holds a control character.
    Part(AddressPart),
    /// A country that is not an ISO 3166-1 alpha-2 code.
    Country,
    /// Coordinates out of range, or only one of them.
    Coordinates,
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
        }
    }

    /// What a person reads.
    pub fn detail(&self) -> String {
        match self {
            Self::Shape(detail) => detail.clone(),
            Self::UnknownPart(key) => format!(
                "{key} is not part of an address; use line1, line2, locality, region, postcode, country, latitude and longitude"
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
                && key.as_str() != LATITUDE
                && key.as_str() != LONGITUDE
        })
        .collect();
    unknown.sort();
    if let Some(key) = unknown.first() {
        // A key is echoed back only when it is short and printable.
        let shown = if key.chars().count() <= 40 && !key.chars().any(char::is_control) {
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
        if part != AddressPart::Country
            && (text.chars().count() > part.max_chars() || text.chars().any(char::is_control))
        {
            return Err(AddressError::Part(part));
        }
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
    Ok((!stored.is_empty()).then_some(Value::Object(stored)))
}

/// A stored part's text, if it holds one.
pub fn part(value: &Value, part: AddressPart) -> Option<&str> {
    value
        .get(part.as_str())
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
}

/// The record index rows a stored address contributes: one per indexed
/// part that holds a value.
pub fn index_keys(value: &Value) -> Vec<String> {
    AddressPart::INDEXED
        .into_iter()
        .filter_map(|indexed| part(value, indexed).map(|text| indexed.index_key(text)))
        .collect()
}

/// The address as lines: the street lines, then the locality, region and
/// postcode on one line, then the country code.
pub fn lines(value: &Value) -> Vec<String> {
    let mut lines = Vec::new();
    for street in [AddressPart::Line1, AddressPart::Line2] {
        if let Some(text) = part(value, street) {
            lines.push(text.to_owned());
        }
    }
    let place: Vec<&str> = [
        AddressPart::Locality,
        AddressPart::Region,
        AddressPart::Postcode,
    ]
    .into_iter()
    .filter_map(|middle| part(value, middle))
    .collect();
    if !place.is_empty() {
        lines.push(place.join(" "));
    }
    if let Some(country) = part(value, AddressPart::Country) {
        lines.push(country.to_owned());
    }
    lines
}

/// The address on one line, its lines joined by commas: what search
/// indexes, formulas read with `ADDRESS_TEXT` and exports write.
pub fn text(value: &Value) -> String {
    lines(value).join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn country_codes_are_sorted_and_distinct() {
        assert!(COUNTRY_CODES.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(COUNTRY_CODES
            .iter()
            .all(|code| code.len() == 2 && code.chars().all(|c| c.is_ascii_uppercase())));
        assert!(is_country("FR") && is_country("XK") && !is_country("UK"));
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
            ["locality:paris", "postcode:75001", "country:fr"]
        );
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
    fn an_unknown_key_is_echoed_only_when_printable() {
        let detail = |value: Value| normalise(&value).map_err(|error| error.detail());
        assert!(detail(json!({"street": "x"}))
            .expect_err("unknown")
            .starts_with("street "));
        assert!(detail(json!({"<script>\n": "x"}))
            .expect_err("unknown")
            .starts_with("a key "));
    }
}
