//! What of an address is looked up, and whether what the platform's maps
//! answered is that address (ADR 0046 §4.4, "As built").
//!
//! Maps answer a vague address with a town or a country. A pin there would
//! lie, so an answer is taken only when its own parts agree with the address:
//! the country, the postcode or the locality, and the street when the
//! address has one. Only an answer that names the address's own house number
//! is precise; any other is somewhere along the street.

use platform_objects::address::{part, words, AddressPart};
use serde_json::Value;
use std::fmt;

/// The most characters looked up: what the shell's address lookup sends.
const MAX_CHARS: usize = 200;

/// One address as the platform's maps answered it.
#[derive(Clone, Default, PartialEq)]
pub struct Found {
    pub number: String,
    pub street: String,
    pub postcode: String,
    pub locality: String,
    pub region: String,
    /// ISO 3166-1 alpha-2.
    pub country: String,
    pub latitude: f64,
    pub longitude: f64,
}

/// Says not where, wherever it is logged.
impl fmt::Debug for Found {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Found")
    }
}

/// The text looked up for `address`: its street, postcode, locality, region
/// and country, and nothing else of it. The unit, the floor and the notes in
/// the second line find nothing on a map and stay on the device; the
/// building's name is sent only when there is no street. `None` for an
/// address too vague to place: no street, building or postcode.
pub fn looked_up(address: &Value) -> Option<String> {
    let of = |named| {
        part(address, named)
            .map(str::trim)
            .filter(|text| !text.is_empty())
    };
    let door = of(AddressPart::Line1).or_else(|| of(AddressPart::Building));
    let postcode = of(AddressPart::Postcode);
    door.or(postcode)?;
    let town = [postcode, of(AddressPart::Locality)]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");
    let text = [
        door.unwrap_or_default(),
        &town,
        of(AddressPart::Region).unwrap_or_default(),
        of(AddressPart::Country).unwrap_or_default(),
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join(", ");
    let sound = !text.chars().any(char::is_control) && text.chars().count() <= MAX_CHARS;
    sound.then_some(text)
}

/// Whether `found` is where `address` is: `Some(true)` for its door,
/// `Some(false)` for its street or postcode, `None` when it is not it.
pub fn judge(address: &Value, found: &Found) -> Option<bool> {
    let (latitude, longitude) = (found.latitude, found.longitude);
    let on_earth = (-90.0..=90.0).contains(&latitude) && (-180.0..=180.0).contains(&longitude);
    if !on_earth || (latitude == 0.0 && longitude == 0.0) {
        return None;
    }
    let of = |named| part(address, named).unwrap_or_default();
    let postcode = postcodes(of(AddressPart::Postcode), &found.postcode);
    let locality = localities(of(AddressPart::Locality), &found.locality);
    let area = match of(AddressPart::Country) {
        // Without a country to compare, both must agree.
        "" => postcode != Match::No && postcode != Match::Unknown && locality,
        country if country.eq_ignore_ascii_case(found.country.trim()) => {
            matches!(postcode, Match::Whole | Match::Part) || locality
        }
        _ => false,
    };
    if !area {
        return None;
    }
    let line = of(AddressPart::Line1);
    if line.trim().is_empty() {
        // Only a whole postcode narrows it to a street or so.
        return (postcode == Match::Whole).then_some(false);
    }
    let street = words(&found.street);
    let segment = line
        .split([',', ';'])
        .map(words)
        .find(|segment| same_street(segment, &street))?;
    Some(postcode != Match::No && has_number(line, &segment, &street, &found.number))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Match {
    /// One of the two is missing.
    Unknown,
    No,
    /// One is the beginning of the other, as `2560` is of `2560-496`.
    Part,
    Whole,
}

fn postcodes(asked: &str, found: &str) -> Match {
    let (asked, found) = (words(asked).concat(), words(found).concat());
    if asked.is_empty() || found.is_empty() {
        Match::Unknown
    } else if asked == found {
        Match::Whole
    } else if asked.len().min(found.len()) >= 3
        && (asked.starts_with(&found) || found.starts_with(&asked))
    {
        Match::Part
    } else {
        Match::No
    }
}

/// Whether two names are of one town: the same words, or one's within the
/// other's, as `Silveira` is within `Silveira, Centro`.
fn localities(asked: &str, found: &str) -> bool {
    let (asked, found) = (words(asked), words(found));
    let within = |a: &[String], b: &[String]| {
        a.iter().any(|word| !is_joining(word)) && a.iter().all(|word| b.contains(word))
    };
    within(&asked, &found) || within(&found, &asked)
}

/// Words that streets are written with or without.
fn is_joining(word: &str) -> bool {
    const JOINING: [&str; 17] = [
        "a", "al", "d", "da", "das", "de", "del", "della", "des", "di", "do", "dos", "du", "e",
        "la", "le", "the",
    ];
    JOINING.contains(&word)
}

fn has_digit(word: &str) -> bool {
    word.chars().any(|character| character.is_ascii_digit())
}

/// A house number, or a word written before one: `45`, `12B`, `n.º`.
fn is_numbering(word: &str) -> bool {
    has_digit(word) || ["n", "no", "nr", "num", "numero", "number"].contains(&word)
}

/// Whether the shorter word is a way to write the longer: `tv` and
/// `travessa`, `av` and `avenida`, `st` and `street`.
fn abbreviates(a: &str, b: &str) -> bool {
    let (short, long) = if a.chars().count() <= b.chars().count() {
        (a, b)
    } else {
        (b, a)
    };
    let mut rest = long.chars();
    short.chars().count() <= 4
        && !has_digit(a)
        && !has_digit(b)
        && short.chars().next() == long.chars().next()
        && short
            .chars()
            .all(|letter| rest.any(|other| other == letter))
}

/// Whether the part `line` of an address names the street `street`: every
/// word of either is in the other, joining words, house numbers and
/// abbreviations aside, and one is the same.
fn same_street(line: &[String], street: &[String]) -> bool {
    let of_street: Vec<&String> = street.iter().filter(|word| !is_joining(word)).collect();
    let of_line: Vec<&String> = line
        .iter()
        .enumerate()
        .filter(|(at, word)| {
            // The letter of a house number, as in `12 B`.
            let lettered = word.chars().count() == 1 && *at > 0 && has_digit(&line[at - 1]);
            of_street.contains(word) || !(is_joining(word) || is_numbering(word) || lettered)
        })
        .map(|(_, word)| word)
        .collect();
    let covered = |words: &[&String], by: &[&String]| {
        words.iter().all(|word| {
            by.iter()
                .any(|other| *word == *other || abbreviates(word, other))
        })
    };
    of_street.iter().any(|word| of_line.contains(word))
        && covered(&of_street, &of_line)
        && covered(&of_line, &of_street)
}

/// Whether the address gives the house number `number`, beside the street's
/// own words: `25 de Abril` is no number 25.
fn has_number(line: &str, segment: &[String], street: &[String], number: &str) -> bool {
    let number = words(number).concat();
    if !has_digit(&number) {
        return false;
    }
    // The number stands in the street's own part, or in the one after it,
    // as in `Rua Garrett, 45`.
    let mut after = line
        .split([',', ';'])
        .map(words)
        .skip_while(|part| part.as_slice() != segment)
        .skip(1);
    let mut left = segment.to_vec();
    for word in street {
        if let Some(at) = left.iter().position(|other| other == word) {
            left.remove(at);
        }
    }
    let next = after.next().unwrap_or_default();
    [left, next].iter().any(|words| {
        (0..words.len()).any(|from| {
            // `12 B` and `12B` are one number.
            (from + 1..=words.len().min(from + 2)).any(|to| words[from..to].concat() == number)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn guincho() -> Value {
        json!({"line1": "Travessa Penedo do Guincho", "postcode": "2560-496",
               "locality": "Silveira", "region": "Centro", "country": "PT"})
    }

    fn found(number: &str, street: &str, postcode: &str, locality: &str) -> Found {
        Found {
            number: number.into(),
            street: street.into(),
            postcode: postcode.into(),
            locality: locality.into(),
            region: String::new(),
            country: "PT".into(),
            latitude: 39.13,
            longitude: -9.37,
        }
    }

    #[test]
    fn only_what_a_map_can_find_is_looked_up() {
        assert_eq!(
            looked_up(&guincho()).as_deref(),
            Some("Travessa Penedo do Guincho, 2560-496 Silveira, Centro, PT")
        );
        let whole = json!({"line1": "Rua Garrett 45", "line2": "Ask for Maria", "unit": "Esq",
                           "floor": "3.º", "building": "Edifício Aurora", "locality": "Lisboa",
                           "reference": "R-1", "country": "PT"});
        assert_eq!(
            looked_up(&whole).as_deref(),
            Some("Rua Garrett 45, Lisboa, PT")
        );
        assert_eq!(
            looked_up(&json!({"building": "Torre de Belém", "locality": "Lisboa"})).as_deref(),
            Some("Torre de Belém, Lisboa")
        );
        assert_eq!(
            looked_up(&json!({"postcode": "2560-496"})).as_deref(),
            Some("2560-496")
        );
        for vague in [
            json!({"locality": "Lisboa", "country": "PT"}),
            json!({"country": "PT"}),
            json!({"line2": "By the river"}),
            json!({"line1": "x".repeat(300)}),
            json!(null),
        ] {
            assert_eq!(looked_up(&vague), None, "{vague}");
        }
    }

    #[test]
    fn a_street_is_approximate_and_a_house_number_is_precise() {
        let street = found("", "Travessa Penedo do Guincho", "2560-496", "Silveira");
        assert_eq!(judge(&guincho(), &street), Some(false));
        // A number the address does not give is not its door.
        let other = found("7", "Tv. Penedo do Guincho", "2560", "Torres Vedras");
        assert_eq!(judge(&guincho(), &other), Some(false));
        let door = |line: &str| json!({"line1": line, "postcode": "1200-203", "locality": "Lisboa", "country": "PT"});
        let garrett = found("45", "Rua Garrett", "1200-203", "Lisboa");
        for line in [
            "Rua Garrett 45",
            "45 Rua Garrett",
            "R. Garrett, 45",
            "RUA GARRETT Nº 45",
        ] {
            assert_eq!(judge(&door(line), &garrett), Some(true), "{line}");
        }
        assert_eq!(judge(&door("Rua Garrett 46"), &garrett), Some(false));
        assert_eq!(judge(&door("Rua Garrett"), &garrett), Some(false));
        // Another postcode of the same street and town: not surely the door.
        let far = found("45", "Rua Garrett", "1900-001", "Lisboa");
        assert_eq!(judge(&door("Rua Garrett 45"), &far), Some(false));
        let letter = found("12B", "Rua Garrett", "1200-203", "Lisboa");
        assert_eq!(judge(&door("Rua Garrett 12 B"), &letter), Some(true));
        // The street's own number is no house number.
        let april = found("25", "Rua 25 de Abril", "1200-203", "Lisboa");
        assert_eq!(judge(&door("Rua 25 de Abril"), &april), Some(false));
        assert_eq!(judge(&door("Rua 25 de Abril 25"), &april), Some(true));
    }

    #[test]
    fn a_poor_match_is_refused() {
        let asked = guincho();
        for (why, answer) in [
            ("the country alone", found("", "", "", "")),
            ("the town alone", found("", "", "2560-496", "Silveira")),
            (
                "another street",
                found("", "Rua do Mar", "2560-496", "Silveira"),
            ),
            (
                "a street like it",
                found("", "Travessa do Guincho", "2560-496", "Silveira"),
            ),
            (
                "another kind of street",
                found("", "Rua Penedo do Guincho", "2560-496", "Silveira"),
            ),
            (
                "another town",
                found("", "Travessa Penedo do Guincho", "4000-001", "Porto"),
            ),
            (
                "another country",
                Found {
                    country: "ES".into(),
                    ..found("", "Travessa Penedo do Guincho", "2560-496", "Silveira")
                },
            ),
            (
                "nowhere",
                Found {
                    latitude: 0.0,
                    longitude: 0.0,
                    ..found("", "Travessa Penedo do Guincho", "2560-496", "Silveira")
                },
            ),
            (
                "off the earth",
                Found {
                    latitude: f64::NAN,
                    ..found("", "Travessa Penedo do Guincho", "2560-496", "Silveira")
                },
            ),
        ] {
            assert_eq!(judge(&asked, &answer), None, "{why}");
        }
    }

    #[test]
    fn an_address_without_a_country_or_a_street_needs_more_to_agree() {
        let street = "Travessa Penedo do Guincho";
        let no_country = json!({"line1": street, "postcode": "2560-496", "locality": "Silveira"});
        assert_eq!(
            judge(&no_country, &found("", street, "2560-496", "Silveira")),
            Some(false)
        );
        assert_eq!(
            judge(&no_country, &found("", street, "2560-496", "Porto")),
            None
        );
        assert_eq!(judge(&no_country, &found("", street, "", "Silveira")), None);
        let postcode = json!({"postcode": "2560-496", "country": "PT"});
        assert_eq!(
            judge(&postcode, &found("", street, "2560-496", "Silveira")),
            Some(false)
        );
        assert_eq!(
            judge(&postcode, &found("", street, "2560", "Silveira")),
            None
        );
    }
}
