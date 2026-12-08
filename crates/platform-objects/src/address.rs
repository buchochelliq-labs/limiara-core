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

pub const LATITUDE: &str = "latitude";
pub const LONGITUDE: &str = "longitude";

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
                && key.as_str() != LATITUDE
                && key.as_str() != LONGITUDE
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
    Ok((!stored.is_empty()).then_some(Value::Object(stored)))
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

/// The address on one line, its lines joined by commas, coordinates left
/// out. Search indexes this text, and a formula that reads an address field
/// reads it, so `CONTAINS`, `BEGINS` and `ISBLANK` take an address; no
/// formula may put it in a published event (`automations.field_not_publishable`).
/// The API and queries return the stored object, not this text; the device
/// assistant shows this text when it names an address.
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
}
