//! The streets of each area, joined from the ways the source writes them,
//! with their postcodes and door numbers.

use crate::areas::Areas;
use crate::limits::Parish;
use crate::names::{self, Accents};
use crate::{facts, Report, Row, Texts};
use place_pack::{DraftDoor, DraftPostcode, DraftStreet};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// What was made of one area.
#[derive(Default)]
pub(crate) struct Made {
    pub streets: Vec<DraftStreet>,
    /// The postcodes of its addresses without a street.
    pub alone: BTreeSet<u32>,
    /// The first four digits that most of its addresses have.
    pub code: String,
}

impl Made {
    pub(crate) fn is_empty(&self) -> bool {
        self.streets.is_empty() && self.alone.is_empty()
    }
}

/// One way of writing a street of an area.
#[derive(Default)]
struct Written {
    addresses: usize,
    postcodes: BTreeSet<u32>,
}

/// The most addresses under a name that is taken for a longer way of writing
/// another, with a house's own name after it.
const FEW: usize = 3;
/// How often the postcode's first half is that of several.
type Halves = BTreeMap<u32, usize>;

pub(crate) fn of(
    areas: &Areas,
    parishes: &[Parish],
    rows: &[Row],
    texts: &Texts,
    report: &mut Report,
) -> Vec<Made> {
    // Each way of writing once, without a house's name after it.
    let mut parts = Texts::default();
    let part_of: Vec<u32> = texts
        .all()
        .iter()
        .map(|text| parts.number(&names::street_part(text)).unwrap_or_default())
        .collect();
    let part = |row: &Row| {
        part_of
            .get(row.street as usize)
            .copied()
            .unwrap_or_default()
    };

    let mut written: BTreeMap<(usize, &str), Written> = BTreeMap::new();
    let mut counted: HashMap<(usize, u32, u32), usize> = HashMap::new();
    for (row, area) in rows.iter().zip(&areas.of_row) {
        *counted.entry((*area, part(row), row.postcode)).or_default() += 1;
    }
    for ((area, part, postcode), times) in counted {
        let name = parts.text(part);
        if !name.is_empty() {
            let own = written.entry((area, name)).or_default();
            own.addresses += times;
            own.postcodes.insert(postcode);
        }
    }
    report.names_written = written.len();

    let accents = accents(&written, parishes);
    let first_names = names::first_names(written.keys().map(|(_, name)| *name));
    let chosen = choose(&written);

    // One way of writing it is enough to say whose home a street is.
    let mut homes: BTreeSet<(usize, &str)> = BTreeSet::new();
    let mut nameless: BTreeSet<(usize, &str)> = BTreeSet::new();
    for ((area, name), key) in chosen.keys.iter().filter(|(_, key)| !key.is_empty()) {
        // A house on a longer street is not that street's name.
        if names::key(name) != *key {
            continue;
        }
        if names::is_hidden(name) {
            nameless.insert((*area, key));
        }
        if names::is_a_home(name, &first_names) {
            homes.insert((*area, key));
        }
    }

    // How each street is shown: by area and key.
    let mut shown: HashMap<(usize, &str), Option<String>> = HashMap::new();
    for ((area, key), (name, addresses)) in &chosen.names {
        let at = (*area, key.as_str());
        let hidden = nameless.contains(&at) || *addresses < FEW && homes.contains(&at);
        let read = names::shown(name, &accents);
        let broken = names::is_broken(name);
        if broken {
            report.names_broken += 1;
        } else if hidden {
            report.names_hidden += 1;
            report.addresses_hidden += addresses;
        } else if read.is_none() {
            report.names_without_kind += 1;
            report.addresses_without_kind += addresses;
        }
        shown.insert((*area, key), read.filter(|_| !hidden && !broken));
    }

    type Doors = BTreeMap<u32, BTreeSet<(u32, String)>>;
    #[derive(Default)]
    struct Street {
        doors: Doors,
        halves: Halves,
    }
    let mut streets: Vec<BTreeMap<&str, Street>> = Vec::new();
    let mut made: Vec<(BTreeSet<u32>, Halves)> = Vec::new();
    streets.resize_with(areas.list.len(), BTreeMap::new);
    made.resize_with(areas.list.len(), Default::default);
    let houses: Vec<Option<(u32, String)>> = texts.all().iter().map(|t| door(t)).collect();
    for (row, area) in rows.iter().zip(&areas.of_row) {
        let (Some(streets), Some((alone, halves))) = (streets.get_mut(*area), made.get_mut(*area))
        else {
            continue;
        };
        let half = row.postcode / 1000;
        *halves.entry(half).or_default() += 1;
        let part = parts.text(part(row));
        let name = chosen
            .keys
            .get(&(*area, part))
            .and_then(|key| shown.get(&(*area, key.as_str())))
            .and_then(Option::as_deref);
        report.no_street += usize::from(part.is_empty());
        let Some(name) = name else {
            alone.insert(row.postcode);
            continue;
        };
        let street = streets.entry(name).or_default();
        *street.halves.entry(half).or_default() += 1;
        let doors = street.doors.entry(row.postcode).or_default();
        match houses.get(row.house as usize) {
            Some(Some(door)) => {
                if !doors.contains(door) {
                    doors.insert(door.clone());
                    report.doors += 1;
                }
            }
            _ => report.other_doors += usize::from(!texts.text(row.house).is_empty()),
        }
    }
    streets
        .into_iter()
        .zip(made)
        .map(|(streets, (alone, halves))| {
            report.streets += streets.len();
            let streets = streets.into_iter().map(|(name, street)| DraftStreet {
                name: name.to_owned(),
                code: commonest(&street.halves),
                postcodes: street
                    .doors
                    .into_iter()
                    .map(|(code, doors)| DraftPostcode {
                        code,
                        doors: doors
                            .into_iter()
                            .map(|(number, suffix)| DraftDoor { number, suffix })
                            .collect(),
                    })
                    .collect(),
                ..DraftStreet::default()
            });
            Made {
                streets: streets.collect(),
                alone,
                code: commonest(&halves),
            }
        })
        .collect()
}

fn commonest(halves: &Halves) -> String {
    let most = halves
        .iter()
        .max_by_key(|(half, times)| (**times, std::cmp::Reverse(**half)));
    most.map(|(half, _)| format!("{half:04}"))
        .unwrap_or_default()
}

/// The accents of every word, from the names of the source and of places.
fn accents(written: &BTreeMap<(usize, &str), Written>, parishes: &[Parish]) -> Accents {
    let mut words: BTreeMap<String, usize> = BTreeMap::new();
    for (_, name) in written.keys() {
        let short = |word: &str| facts::TYPES.iter().any(|(short, _)| *short == word);
        for word in name
            .split(' ')
            .enumerate()
            .filter(|(n, w)| *n > 0 || !short(w))
        {
            *words.entry(word.1.to_owned()).or_default() += 1;
        }
    }
    let official = parishes
        .iter()
        .flat_map(|p| [&p.name, &p.municipality, &p.district])
        .flat_map(|name| name.split(|c: char| c.is_whitespace() || "(),".contains(c)))
        .filter(|word| !word.is_empty())
        .map(str::to_uppercase)
        .collect();
    Accents::of(&words, &official)
}

struct Chosen<'a> {
    /// The street that each way of writing is one of.
    keys: BTreeMap<(usize, &'a str), String>,
    /// The way of writing each that says the most, and all its addresses.
    names: BTreeMap<(usize, String), (&'a str, usize)>,
}

fn choose<'a>(written: &BTreeMap<(usize, &'a str), Written>) -> Chosen<'a> {
    #[derive(Default)]
    struct Whole {
        addresses: usize,
        postcodes: BTreeSet<u32>,
    }
    let keyed: Vec<((usize, &'a str), String, &Written)> = written
        .iter()
        .map(|(at, own)| (*at, names::key(at.1), own))
        .collect();
    let mut whole: BTreeMap<(usize, &str), Whole> = BTreeMap::new();
    for ((area, _), key, own) in &keyed {
        let whole = whole.entry((*area, key)).or_default();
        whole.addresses += own.addresses;
        whole.postcodes.extend(&own.postcodes);
    }
    // "R FLORES SOL" with an address or two is a house on "R FLORES", where
    // that has many more and they share a postcode.
    let street_of = |area: usize, key: &'_ str| -> Option<String> {
        let own = whole.get(&(area, key)).filter(|own| own.addresses <= FEW)?;
        let ends = key.match_indices(' ').map(|(at, _)| at).skip(1);
        let shorter = ends.filter_map(|at| key.get(..at)).collect::<Vec<_>>();
        let (shorter, street) = shorter
            .into_iter()
            .rev()
            .find_map(|key| Some((key, whole.get(&(area, key))?)))?;
        let many = street.addresses >= (3 * own.addresses).max(FEW + 1);
        let near = !street.postcodes.is_disjoint(&own.postcodes);
        (many && near).then(|| shorter.to_owned())
    };
    let mut chosen = Chosen {
        keys: BTreeMap::new(),
        names: BTreeMap::new(),
    };
    type Best<'a> = (bool, usize, usize, usize, &'a str);
    let mut best: BTreeMap<(usize, String), Best<'a>> = BTreeMap::new();
    for ((area, name), key, own) in &keyed {
        let street = street_of(*area, key);
        if street.is_none() {
            let small = name.split(' ').skip(1);
            let small = small.filter(|w| names::is_in(facts::PARTICLES, w)).count();
            let marks = name.chars().filter(|c| !c.is_ascii()).count();
            let own = (!names::is_broken(name), small, own.addresses, marks, *name);
            let best = best.entry((*area, key.clone())).or_insert(own);
            *best = own.max(*best);
        }
        let key = street.unwrap_or_else(|| key.clone());
        let all = chosen.names.entry((*area, key.clone())).or_insert(("", 0));
        all.1 += own.addresses;
        chosen.keys.insert((*area, name), key);
    }
    for (at, (_, _, _, _, name)) in best {
        if let Some(own) = chosen.names.get_mut(&at) {
            own.0 = name;
        }
    }
    chosen
}

/// A door number: up to four digits, and one or two letters after them.
pub(crate) fn door(text: &str) -> Option<(u32, String)> {
    let text = text.trim().to_uppercase();
    let digits = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    let (digits, rest) = text.split_at_checked(digits)?;
    let letters = rest.strip_prefix([' ', '-']).unwrap_or(rest);
    let good = (1..=4).contains(&digits.len())
        && letters.len() <= 2
        && (rest.is_empty() || !letters.is_empty())
        && letters.bytes().all(|b| b.is_ascii_uppercase());
    let number = digits.parse().ok().filter(|n| good && *n > 0)?;
    Some((number, letters.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::door;

    #[test]
    fn a_door_is_a_number_and_a_letter_or_two() {
        let door = |text| door(text).map(|(n, more)| format!("{n}|{more}"));
        for (text, read) in [
            ("12", "12|"),
            ("012", "12|"),
            ("12A", "12|A"),
            ("12 a", "12|A"),
            ("12-AB", "12|AB"),
        ] {
            assert_eq!(door(text).as_deref(), Some(read));
        }
        for text in [
            "", "0", "12345", "12-", "12-14", "12 ABC", "LOTE 3", "KM 4", "12º", "A",
        ] {
            assert_eq!(door(text), None, "{text}");
        }
    }
}
