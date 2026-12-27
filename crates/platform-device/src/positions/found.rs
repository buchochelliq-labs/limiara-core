//! What of an address is looked up, and whether what the platform's maps
//! answered is that address (ADR 0046 §4.4, "As built").
//!
//! Maps answer a vague address with a town or a country. A pin there would
//! lie, so an answer is taken only when its own parts agree with the address:
//! the country, the street when the address has one, and the town or enough
//! of the postcode. The same street name is in the next village too, so an
//! answer is precise only when it names the address's own house number, and
//! the town agrees or a postcode narrow enough for a street does. Any other
//! is somewhere along the street.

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
/// address too vague for any answer to be taken ([`judge`]): neither a street
/// nor a postcode that names one.
pub fn looked_up(address: &Value) -> Option<String> {
    let of = |named| {
        part(address, named)
            .map(str::trim)
            .filter(|text| !text.is_empty())
    };
    let postcode = of(AddressPart::Postcode);
    let street = of(AddressPart::Line1);
    if street.is_none() && !postcode.is_some_and(names_a_street) {
        return None;
    }
    let door = street.or_else(|| of(AddressPart::Building));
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
    let town = towns(of(AddressPart::Locality), &found.locality);
    // Whether it is surely the same place, or only near enough.
    let sure = match (postcode, town) {
        (Match::Street, _) => true,
        (Match::No, Match::Whole) => false,
        (_, Match::Whole) => true,
        // Several towns share the postcode.
        (Match::Whole, _) | (Match::Part, Match::Unknown) => false,
        _ => return None,
    };
    let both = matches!(postcode, Match::Street | Match::Whole | Match::Part);
    match of(AddressPart::Country) {
        // Without a country to compare, both must agree.
        "" if both && town == Match::Whole => {}
        country if country.eq_ignore_ascii_case(found.country.trim()) && !country.is_empty() => {}
        _ => return None,
    }
    let line = of(AddressPart::Line1);
    if line.trim().is_empty() {
        // Only such a postcode narrows it to a street or so.
        return (postcode == Match::Street).then_some(false);
    }
    let street = words(&found.street);
    let parts: Vec<Vec<String>> = line.split([',', ';']).map(words).collect();
    let at = parts.iter().position(|part| same_street(part, &street))?;
    let next = parts.get(at + 1).map(Vec::as_slice).unwrap_or_default();
    Some(sure && has_number(&parts[at], next, &street, &found.number))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Match {
    /// One of the two is missing.
    Unknown,
    No,
    /// One is the beginning of the other, as `2560` is of `2560-496`, or
    /// both are too short to be more than that.
    Part,
    Whole,
    /// A whole postcode that names a street or so.
    Street,
}

/// Whether the postcode is of a street or a few, not of a town or more:
/// `2560-496` and `N1 9GU`, and neither `2560` nor `28801`.
fn names_a_street(postcode: &str) -> bool {
    let code = words(postcode).concat();
    // Without the country some write first, as in `D-10115`.
    let rest = code.trim_start_matches(char::is_alphabetic);
    if rest.chars().any(char::is_alphabetic) {
        code.chars().count() >= 5
    } else {
        rest.chars().count() >= 7
    }
}

fn postcodes(asked: &str, found: &str) -> Match {
    let street = names_a_street(asked);
    let (asked, found) = (words(asked).concat(), words(found).concat());
    if asked.is_empty() || found.is_empty() {
        Match::Unknown
    } else if asked == found && street {
        Match::Street
    } else if asked == found && asked.chars().count() >= 5 {
        Match::Whole
    } else if asked.chars().count().min(found.chars().count()) >= 3
        && (asked.starts_with(&found) || found.starts_with(&asked))
    {
        Match::Part
    } else {
        Match::No
    }
}

/// Whether two names are of one town: the same words, or one's within the
/// other's, as `Silveira` is within `Silveira, Centro`.
fn towns(asked: &str, found: &str) -> Match {
    let (asked, found) = (words(asked), words(found));
    let within = |a: &[String], b: &[String]| {
        a.iter().any(|word| !is_joining(word)) && a.iter().all(|word| b.contains(word))
    };
    if asked.is_empty() || found.is_empty() {
        Match::Unknown
    } else if within(&asked, &found) || within(&found, &asked) {
        Match::Whole
    } else {
        Match::No
    }
}

/// Words that streets are written with or without, unless nothing else
/// tells the street from another ([`needed`]).
fn is_joining(word: &str) -> bool {
    const JOINING: [&str; 15] = [
        "a", "da", "das", "de", "del", "della", "des", "di", "do", "dos", "du", "e", "la", "le",
        "the",
    ];
    JOINING.contains(&word)
}

/// The ways words of street names are shortened. Nothing else counts as an
/// abbreviation: guessing would make one street of `Ana` and `Antónia`.
const SHORT: &[(&str, &str)] = &[
    // Kinds of street.
    ("al", "alameda"),
    ("av", "avenida"),
    ("av", "avenue"),
    ("ave", "avenue"),
    ("bc", "beco"),
    ("bd", "boulevard"),
    ("blvd", "boulevard"),
    ("bvd", "boulevard"),
    ("c", "calle"),
    ("calc", "calcada"),
    ("cc", "calcada"),
    ("ch", "chemin"),
    ("cl", "close"),
    ("cres", "crescent"),
    ("ct", "court"),
    ("ctra", "carretera"),
    ("dr", "drive"),
    ("est", "estrada"),
    ("estr", "estrada"),
    ("hwy", "highway"),
    ("imp", "impasse"),
    ("lg", "largo"),
    ("lgo", "largo"),
    ("ln", "lane"),
    ("pc", "praca"),
    ("pca", "praca"),
    ("pl", "place"),
    ("pso", "paseo"),
    ("pza", "plaza"),
    ("qta", "quinta"),
    ("r", "rua"),
    ("rd", "road"),
    ("rot", "rotunda"),
    ("rte", "route"),
    ("sq", "square"),
    ("st", "street"),
    ("str", "strasse"),
    ("str", "street"),
    ("ter", "terrace"),
    ("trav", "travessa"),
    ("tv", "travessa"),
    ("urb", "urbanizacao"),
    // Titles and saints.
    ("alm", "almirante"),
    ("cap", "capitao"),
    ("cons", "conselheiro"),
    ("d", "dom"),
    ("d", "dona"),
    ("dr", "doctor"),
    ("dr", "doutor"),
    ("dra", "doutora"),
    ("eng", "engenheiro"),
    ("gen", "general"),
    ("marq", "marques"),
    ("n", "nossa"),
    ("pe", "padre"),
    ("prof", "professor"),
    ("prof", "professora"),
    ("s", "sao"),
    ("sr", "senhor"),
    ("sra", "senhora"),
    ("st", "saint"),
    ("sta", "santa"),
    ("sto", "santo"),
    ("visc", "visconde"),
];

/// Whether the word is only a kind of street, whole or shortened.
fn is_kind(word: &str) -> bool {
    const KINDS: [&str; 41] = [
        "alameda",
        "avenida",
        "avenue",
        "beco",
        "boulevard",
        "calcada",
        "calle",
        "carretera",
        "chemin",
        "close",
        "court",
        "crescent",
        "drive",
        "estrada",
        "highway",
        "impasse",
        "lane",
        "largo",
        "paseo",
        "place",
        "plaza",
        "praca",
        "quinta",
        "road",
        "rotunda",
        "route",
        "rua",
        "rue",
        "square",
        "strasse",
        "street",
        "terrace",
        "travessa",
        "urbanizacao",
        "via",
        "way",
        "weg",
        "platz",
        "piazza",
        "bairro",
        "viale",
    ];
    KINDS.contains(&word)
        || SHORT
            .iter()
            .any(|(short, long)| *short == word && KINDS.contains(long))
}

fn has_digit(word: &str) -> bool {
    word.chars().any(|character| character.is_ascii_digit())
}

/// A word written before a house number, as in `n.º 45`.
fn is_numbering(word: &str) -> bool {
    ["n", "no", "nr", "num", "numero", "number"].contains(&word)
}

fn is_letter(word: &str) -> bool {
    word.chars().count() == 1 && !has_digit(word)
}

/// Whether two words are the same, or one is a known way to write the other.
fn same_word(a: &str, b: &str) -> bool {
    a == b || SHORT.iter().any(|pair| *pair == (a, b) || *pair == (b, a))
}

/// The words of `name` that must be in the other name too: not the joining
/// ones, unless they are all that tells the street apart, as in `Rua A`.
fn needed<'a>(name: &[&'a str]) -> Vec<&'a str> {
    let plain: Vec<&str> = name
        .iter()
        .copied()
        .filter(|word| !is_joining(word))
        .collect();
    if plain.iter().all(|word| is_kind(word)) {
        name.to_vec()
    } else {
        plain
    }
}

/// Whether the part `line` of an address names the street `street`: what is
/// needed of either is in the other, house numbers aside, and they share a
/// word that is no mere kind of street.
fn same_street(line: &[String], street: &[String]) -> bool {
    let street: Vec<&str> = street.iter().map(String::as_str).collect();
    // What follows the house number is the floor or the side, not the street.
    let mut named = false;
    let ends = line.iter().position(|word| {
        let own = street.contains(&word.as_str());
        named |= own && !is_kind(word);
        named && !own && has_digit(word)
    });
    let line: Vec<&str> = line[..ends.unwrap_or(line.len())]
        .iter()
        .enumerate()
        .filter(|(at, word)| {
            // The letter of a house number, as in `12 B`.
            let lettered = is_letter(word) && *at > 0 && has_digit(&line[at - 1]);
            street.contains(&word.as_str()) || !(has_digit(word) || is_numbering(word) || lettered)
        })
        .map(|(_, word)| word.as_str())
        .collect();
    let covered = |words: &[&str], by: &[&str]| {
        needed(words)
            .iter()
            .all(|word| by.iter().any(|other| same_word(word, other)))
    };
    let named = street
        .iter()
        .any(|word| line.contains(word) && !is_kind(word));
    // As `Avenue Road`, whose words are all kinds of street.
    let whole = street.len() > 1 && street == line;
    (named || whole) && covered(&street, &line) && covered(&line, &street)
}

/// Whether the address gives the house number `number`: beside the street's
/// own words in `part`, or else as all there is in the part after it, `next`,
/// as in `Rua Garrett, 45`. `25 de Abril` is no number 25, and the floor in
/// `Rua Garrett 45, 3.º` no number 3.
fn has_number(part: &[String], next: &[String], street: &[String], number: &str) -> bool {
    let number = words(number).concat();
    if !has_digit(&number) {
        return false;
    }
    // Where the street's own words are, in their order.
    let mut taken: Vec<usize> = Vec::new();
    for word in street {
        let from = taken.last().map_or(0, |last| last + 1);
        let found = part
            .iter()
            .enumerate()
            .skip(from)
            .find(|(_, other)| same_word(word, other));
        if let Some((at, _)) = found {
            taken.push(at);
        }
    }
    let (Some(first), Some(last)) = (taken.first(), taken.last()) else {
        return false;
    };
    // `12 B` and `12B` are one number, and not number 12. The `r` of the
    // ground floor, `r/c`, is no letter of it.
    let lettered = |words: &[String]| match words {
        [_, r, c, ..] if r == "r" && c == "c" => None,
        [number, letter, ..] if has_digit(number) && is_letter(letter) => {
            Some(format!("{number}{letter}"))
        }
        _ => None,
    };
    let before = &part[..*first];
    let before = match before {
        [.., number, letter] if is_letter(letter) && has_digit(number) => {
            &before[before.len() - 2..]
        }
        [.., _] => &before[before.len() - 1..],
        [] => before,
    };
    let own = [unnumbered(&part[last + 1..]), before];
    let is = |words: &[String]| lettered(words).as_ref().or(words.first()) == Some(&number);
    if own
        .iter()
        .any(|words| words.first().is_some_and(|word| has_digit(word)))
    {
        return own.iter().any(|words| is(words));
    }
    unnumbered(next).concat() == number
}

/// `words` without what is written before a house number, as `n.º` is.
fn unnumbered(words: &[String]) -> &[String] {
    match words {
        [n, o, number, ..] if n == "n" && o == "o" && has_digit(number) => &words[2..],
        [numbering, number, ..] if is_numbering(numbering) && has_digit(number) => &words[1..],
        _ => words,
    }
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
            looked_up(&json!({"postcode": "2560-496"})).as_deref(),
            Some("2560-496")
        );
        assert_eq!(
            looked_up(&json!({"building": "Torre de Belém", "postcode": "1400-206"})).as_deref(),
            Some("Torre de Belém, 1400-206")
        );
        for vague in [
            // Whatever the maps answered, it would never be taken.
            json!({"building": "Torre de Belém", "locality": "Lisboa", "country": "PT"}),
            json!({"postcode": "2560", "country": "PT"}),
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
        let other = found("7", "Tv. Penedo do Guincho", "2560", "Silveira");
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
        // Without its letter it is another door, however it is written.
        let bare = found("12", "Rua Garrett", "1200-203", "Lisboa");
        for line in [
            "Rua Garrett 12 B",
            "12 B Rua Garrett",
            "Rua Garrett, 12 B",
            "Rua Garrett 12B",
            "Rua Garrett 12 B r/c",
        ] {
            assert_eq!(judge(&door(line), &bare), Some(false), "{line}");
        }
        assert_eq!(judge(&door("Rua Garrett 12"), &letter), Some(false));
        // The ground floor (`r/c`) is no letter of the number.
        assert_eq!(judge(&door("Rua Garrett 12 r/c"), &bare), Some(true));
        assert_eq!(judge(&door("Rua Garrett 12 B r/c"), &letter), Some(true));
        // The street's own number is no house number.
        let april = found("25", "Rua 25 de Abril", "1200-203", "Lisboa");
        assert_eq!(judge(&door("Rua 25 de Abril"), &april), Some(false));
        assert_eq!(judge(&door("Rua 25 de Abril 25"), &april), Some(true));
    }

    /// What each address is answered as, and what is made of it: its door,
    /// its street, or nothing.
    #[test]
    fn a_door_is_precise_only_when_street_number_and_place_all_agree() {
        const DOOR: Option<bool> = Some(true);
        const STREET: Option<bool> = Some(false);
        const REFUSED: Option<bool> = None;
        type Asked = (&'static str, &'static str, &'static str);
        type Answered = (&'static str, &'static str, &'static str, &'static str);
        let table: &[(Asked, Answered, Option<bool>)] = &[
            // The same street name in the next village.
            (
                ("Rua da Igreja 12", "2560-496", "Silveira"),
                ("12", "Rua da Igreja", "2560", "A dos Cunhados"),
                REFUSED,
            ),
            (
                ("Rua da Igreja 12", "2560", "Silveira"),
                ("12", "Rua da Igreja", "2560-046", "A dos Cunhados"),
                REFUSED,
            ),
            (
                ("Rua da Igreja 12", "2560", "Silveira"),
                ("12", "Rua da Igreja", "2560", "A dos Cunhados"),
                REFUSED,
            ),
            // The locality agrees, or the whole postcode does.
            (
                ("Rua da Igreja 12", "2560", "Silveira"),
                ("12", "Rua da Igreja", "2560-496", "Silveira"),
                DOOR,
            ),
            (
                ("Rua da Igreja 12", "2560-496", "Silveira"),
                ("12", "Rua da Igreja", "2560-496", "Torres Vedras"),
                DOOR,
            ),
            (
                ("Rua da Igreja 12", "", "Silveira"),
                ("12", "Rua da Igreja", "2560-496", "Silveira"),
                DOOR,
            ),
            (
                ("Rua da Igreja 12", "2560-496", ""),
                ("12", "Rua da Igreja", "2560", "Silveira"),
                STREET,
            ),
            (
                ("Rua da Igreja 12", "2560-496", "Silveira"),
                ("12", "Rua da Igreja", "2560-111", "Silveira"),
                STREET,
            ),
            // A postcode of five digits covers more than one town.
            (
                ("Calle Mayor 3", "28801", "Alcalá de Henares"),
                ("3", "Calle Mayor", "28801", "Madrid"),
                STREET,
            ),
            // Streets named by one letter.
            (
                ("Rua D 5", "1200-203", "Lisboa"),
                ("5", "Rua A", "1200-203", "Lisboa"),
                REFUSED,
            ),
            (
                ("Rua E 5", "1200-203", "Lisboa"),
                ("5", "Rua A", "1200-203", "Lisboa"),
                REFUSED,
            ),
            (
                ("Rua A 5", "1200-203", "Lisboa"),
                ("5", "Rua A", "1200-203", "Lisboa"),
                DOOR,
            ),
            (
                ("Rua D 5", "1200-203", "Lisboa"),
                ("5", "Rua", "1200-203", "Lisboa"),
                REFUSED,
            ),
            // Names that only look like one another.
            (
                ("Rua do Rio 5", "1200-203", "Lisboa"),
                ("5", "Rua do Rosário", "1200-203", "Lisboa"),
                REFUSED,
            ),
            (
                ("Rua Ana 5", "1200-203", "Lisboa"),
                ("5", "Rua Antónia", "1200-203", "Lisboa"),
                REFUSED,
            ),
            (
                ("Rua D. Pedro 5", "1200-203", "Lisboa"),
                ("5", "Rua Pedro", "1200-203", "Lisboa"),
                REFUSED,
            ),
            // Abbreviations people write.
            (
                ("Av. Dr. António José 5", "1200-203", "Lisboa"),
                ("5", "Avenida Doutor António José", "1200-203", "Lisboa"),
                DOOR,
            ),
            (
                ("Rua D. Maria 5", "1200-203", "Lisboa"),
                ("5", "Rua Dona Maria", "1200-203", "Lisboa"),
                DOOR,
            ),
            (
                ("Lg. de Sta. Ana, 5", "1200-203", "Lisboa"),
                ("5", "Largo Santa Ana", "1200-203", "Lisboa"),
                DOOR,
            ),
            // With or without the joining words.
            (
                ("Rua Igreja 12", "2560-496", "Silveira"),
                ("12", "Rua da Igreja", "2560-496", "Silveira"),
                DOOR,
            ),
            // A floor is no house number.
            (
                ("Rua Garrett 45, 3.º Esq", "1200-203", "Lisboa"),
                ("3", "Rua Garrett", "1200-203", "Lisboa"),
                STREET,
            ),
            (
                ("Rua Garrett 45, 3.º Esq", "1200-203", "Lisboa"),
                ("45", "Rua Garrett", "1200-203", "Lisboa"),
                DOOR,
            ),
            (
                ("Rua Garrett 45 3.º Esq", "1200-203", "Lisboa"),
                ("3", "Rua Garrett", "1200-203", "Lisboa"),
                STREET,
            ),
            (
                ("Rua Garrett, 3.º Esq", "1200-203", "Lisboa"),
                ("3", "Rua Garrett", "1200-203", "Lisboa"),
                STREET,
            ),
            (
                ("Rua Garrett, n.º 45", "1200-203", "Lisboa"),
                ("45", "Rua Garrett", "1200-203", "Lisboa"),
                DOOR,
            ),
            (
                ("Edifício Aurora, 45 Rua Garrett", "1200-203", "Lisboa"),
                ("45", "Rua Garrett", "1200-203", "Lisboa"),
                DOOR,
            ),
        ];
        let mut wrong = Vec::new();
        for ((line, postcode, locality), (number, street, code, town), expected) in table {
            let address = json!({"line1": line, "postcode": postcode, "locality": locality,
                                 "country": "PT"});
            let judged = judge(&address, &found(number, street, code, town));
            if judged != *expected {
                wrong.push(format!(
                    "{line}, {postcode} {locality} -> {number} {street}, {code}, {town}: \
                     {judged:?}, not {expected:?}"
                ));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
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
