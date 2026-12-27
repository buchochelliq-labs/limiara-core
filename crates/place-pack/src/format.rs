//! The file's layout, and writing it.
//!
//! All numbers are little-endian. In order, with nothing between or after:
//!
//! | Part | Holds |
//! | --- | --- |
//! | `MAGIC` | 8 bytes; the last is the format's version |
//! | counts | 8 × `u32`: texts, text bytes, codes, towns, town areas, areas, streets, other names |
//! | text ends | a `u32` for each text: where it ends in the text bytes |
//! | text bytes | UTF-8; the names, sorted as they are compared |
//! | info | 6 × `u32` texts: country, version, credit, notice, licence, left out |
//! | codes | a `u32` text for each |
//! | towns | name, other name, within, code (`u32` texts), kind (`u32`), number of town areas (`u32`) |
//! | town areas | a `u32` area for each, town by town |
//! | areas | name, other name, code, place (`u32` texts), number of streets (`u32`) |
//! | street names | a `u32` text for each, area by area; the top bit is set outside a settlement |
//! | street codes | a `u16` code for each |
//! | other names | a `u32` street and a `u32` text for each, by street |
//!
//! Text 0 is always the empty one, and stands for "none".
//!
//! That is version 1. A pack with postcodes, door numbers, areas of several
//! names or words that are read alike is version 2, and has after it:
//!
//! | Part | Holds |
//! | --- | --- |
//! | counts | 4 × `u32`: words, known names, suffixes, detail bytes |
//! | postcodes | a `u32` text: how one is written, such as `0000-000` |
//! | areas are | a `u32`: what people there call an area ([`crate::AreaKind`]) |
//! | words | a `u32` text and the `u32` text it is read as for each, by word; read as none, it is passed over |
//! | official names | a `u32` text for each area |
//! | known names | a `u32` area and a `u32` text for each, by area |
//! | suffixes | a `u32` text for each: what follows the digits of a door number |
//! | detail ends | a `u32` for each area: where it ends in the detail bytes |
//! | detail bytes | the postcodes and door numbers (`details.rs`) |

use crate::details::{self, Doors, Pattern, MOST_DOOR};
use crate::text::is_shown;
use crate::{fold, MOST_BYTES, MOST_NAME};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

pub(crate) const MAGIC: &[u8; 8] = b"PLCPACK\x01";
/// The same with what version 2 has after it.
pub(crate) const MAGIC_MORE: &[u8; 8] = b"PLCPACK\x02";
pub(crate) const COUNTS: usize = 8;
pub(crate) const COUNTS_MORE: usize = 4;
pub(crate) const INFO: usize = 6;
pub(crate) const TOWN: usize = 6;
pub(crate) const AREA: usize = 5;
/// Set on a street's name when the street is outside any settlement.
pub(crate) const OUTSIDE: u32 = 1 << 31;

/// What a pack is made of. The order of towns, areas and streets does not
/// matter: [`write`] sorts them, so the same places give the same bytes.
#[derive(Debug, Clone, Default)]
pub struct Draft {
    pub info: crate::Info,
    pub towns: Vec<DraftTown>,
    pub areas: Vec<DraftArea>,
    pub areas_are: crate::AreaKind,
    /// How a postcode is written, each `0` a digit: `0000-000`. Empty when
    /// the pack has none.
    pub postcodes: String,
    /// Words of names that are read as another ("dr" as "doutor"), or as
    /// none where a name goes on after them ("de"). Folded, and one word each.
    pub words: Vec<(String, String)>,
}

#[derive(Debug, Clone)]
pub struct DraftTown {
    pub name: String,
    pub other_name: String,
    pub within: String,
    pub code: String,
    pub kind: crate::Kind,
    /// Positions in [`Draft::areas`].
    pub areas: Vec<usize>,
}

#[derive(Debug, Clone, Default)]
pub struct DraftArea {
    pub name: String,
    pub other_name: String,
    pub code: String,
    pub place: String,
    pub streets: Vec<DraftStreet>,
    /// Its full name, when `name` is short for it.
    pub official_name: String,
    /// Other names it is found by.
    pub known_as: Vec<String>,
    /// The postcodes of its addresses that have no street.
    pub postcodes: Vec<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DraftStreet {
    pub name: String,
    pub other_name: String,
    pub code: String,
    pub outside: bool,
    pub postcodes: Vec<DraftPostcode>,
}

/// One postcode of a street, as the number its digits make.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DraftPostcode {
    pub code: u32,
    pub doors: Vec<DraftDoor>,
}

/// A door number: its digits, and what follows them ("A").
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DraftDoor {
    pub number: u32,
    pub suffix: String,
}

/// Why a pack could not be written.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum WriteError {
    #[error("a name is empty, too long or has characters that are not shown: {0:?}")]
    Name(String),
    #[error("too many {0} for the format")]
    TooMany(&'static str),
    #[error("a town names an area that is not there")]
    NoSuchArea,
    #[error("a postcode is not one the pack can write: {0}")]
    Postcode(String),
    #[error("a door number is too large: {0}")]
    Door(u32),
    #[error("a word is not one folded word, or is there twice: {0:?}")]
    Word(String),
    #[error("the pack would be larger than a reader accepts")]
    TooLarge,
}

/// The bytes of a pack with everything in `draft`.
pub fn write(draft: &Draft) -> Result<Vec<u8>, WriteError> {
    let mut texts = Texts::default();
    let info = [
        &draft.info.country,
        &draft.info.version,
        &draft.info.credit,
        &draft.info.notice,
        &draft.info.licence,
        &draft.info.left_out,
    ];
    for text in info {
        texts.add_long(text)?;
    }
    let pattern = Pattern::of(&draft.postcodes)
        .ok_or_else(|| WriteError::Postcode(draft.postcodes.clone()))?;
    texts.add(&draft.postcodes)?;
    let mut words = BTreeMap::new();
    for (word, read_as) in &draft.words {
        for text in [word, read_as] {
            texts.add(text)?;
        }
        if !is_word(word) || !(read_as.is_empty() || is_word(read_as)) {
            return Err(WriteError::Word(word.clone()));
        }
        if words.insert(word.as_str(), read_as.as_str()).is_some() {
            return Err(WriteError::Word(word.clone()));
        }
    }
    let postcode = |code: u32| match code < pattern.end {
        true => Ok(code),
        false => Err(WriteError::Postcode(code.to_string())),
    };
    let mut suffixes: BTreeMap<&str, usize> = BTreeMap::new();
    let mut codes = BTreeSet::new();
    for town in &draft.towns {
        texts.add_name(&town.name)?;
        for text in [&town.other_name, &town.within, &town.code] {
            texts.add(text)?;
        }
    }
    for area in &draft.areas {
        texts.add_name(&area.name)?;
        for text in [
            &area.other_name,
            &area.code,
            &area.place,
            &area.official_name,
        ] {
            texts.add(text)?;
        }
        for name in &area.known_as {
            texts.add_name(name)?;
        }
        for street in &area.streets {
            texts.add_name(&street.name)?;
            texts.add(&street.other_name)?;
            texts.add(&street.code)?;
            codes.insert(street.code.as_str());
            for door in street.postcodes.iter().flat_map(|code| &code.doors) {
                if door.number > MOST_DOOR {
                    return Err(WriteError::Door(door.number));
                }
                if !door.suffix.is_empty() {
                    texts.add_name(&door.suffix)?;
                    *suffixes.entry(&door.suffix).or_default() += 1;
                }
            }
        }
    }
    let texts = texts.numbered()?;
    let codes: Vec<&str> = codes.into_iter().collect();
    if codes.len() > usize::from(u16::MAX) {
        return Err(WriteError::TooMany("codes"));
    }

    // The commonest first, whose numbers take a byte.
    let mut suffixes: Vec<(&str, usize)> = suffixes.into_iter().collect();
    suffixes.sort_by_key(|(text, times)| (std::cmp::Reverse(*times), *text));
    let mut suffix_numbers = BTreeMap::from([("", 0)]);
    for (n, (text, _)) in suffixes.iter().enumerate() {
        suffix_numbers.insert(*text, count(n + 1, "suffixes")?);
    }

    // Areas in the order of everything they show, streets included, so two
    // that look the same still have one order.
    let mut areas = Vec::with_capacity(draft.areas.len());
    for (from, area) in draft.areas.iter().enumerate() {
        let mut streets = Vec::with_capacity(area.streets.len());
        for street in &area.streets {
            let code = codes
                .binary_search(&street.code.as_str())
                .ok()
                .and_then(|code| u16::try_from(code).ok())
                .ok_or(WriteError::TooMany("codes"))?;
            let mut doors: Doors<&str> = BTreeMap::new();
            for own in &street.postcodes {
                doors
                    .entry(postcode(own.code)?)
                    .or_default()
                    .extend(own.doors.iter().map(|d| (d.number, d.suffix.as_str())));
            }
            streets.push((
                texts.of(&street.name),
                code,
                street.outside,
                texts.of(&street.other_name),
                doors,
            ));
        }
        streets.sort_unstable();
        // The same street twice is one; inside a settlement wins.
        streets.dedup_by(|again, street| {
            let same = (again.0, again.1) == (street.0, street.1);
            if same {
                for (code, doors) in std::mem::take(&mut again.4) {
                    street.4.entry(code).or_default().extend(doors);
                }
            }
            same
        });
        let row = [&area.name, &area.code, &area.place, &area.other_name].map(|t| texts.of(t));
        let known: BTreeSet<u32> = area.known_as.iter().map(|name| texts.of(name)).collect();
        let alone: BTreeSet<u32> = area
            .postcodes
            .iter()
            .map(|code| postcode(*code))
            .collect::<Result<_, _>>()?;
        let more = (texts.of(&area.official_name), known, alone);
        areas.push((row, streets, more, from));
    }
    areas.sort_unstable();
    let mut moved = vec![0u32; areas.len()];
    for (to, (_, _, _, from)) in areas.iter().enumerate() {
        if let Some(slot) = moved.get_mut(*from) {
            *slot = count(to, "areas")?;
        }
    }
    let mut towns = Vec::with_capacity(draft.towns.len());
    for town in &draft.towns {
        let own: BTreeSet<u32> = town
            .areas
            .iter()
            .map(|area| moved.get(*area).copied().ok_or(WriteError::NoSuchArea))
            .collect::<Result<_, _>>()?;
        let row = [&town.name, &town.within, &town.code, &town.other_name].map(|t| texts.of(t));
        towns.push((row, town.kind as u32, own));
    }
    towns.sort_unstable();

    // What only version 2 can hold. Without any of it the file stays what
    // the first version made of the same places, to the byte.
    let more = !draft.postcodes.is_empty()
        || draft.areas_are != crate::AreaKind::default()
        || !words.is_empty()
        || areas
            .iter()
            .any(|(_, _, more, _)| more.0 != 0 || !more.1.is_empty());
    let mut out = if more { MAGIC_MORE } else { MAGIC }.to_vec();
    let mut others = Vec::new();
    let mut streets = 0usize;
    for (_, own, _, _) in &areas {
        for (at, street) in own.iter().enumerate() {
            if street.3 != 0 {
                others.push((count(streets + at, "streets")?, street.3));
            }
        }
        streets += own.len();
    }
    for (n, what) in [
        (texts.sorted.len(), "texts"),
        (texts.sorted.iter().map(|text| text.len()).sum(), "texts"),
        (codes.len(), "codes"),
        (towns.len(), "towns"),
        (towns.iter().map(|town| town.2.len()).sum(), "town areas"),
        (areas.len(), "areas"),
        (streets, "streets"),
        (others.len(), "other names"),
    ] {
        put(&mut out, count(n, what)?);
    }
    let mut end = 0;
    for text in &texts.sorted {
        end += text.len();
        put(&mut out, count(end, "texts")?);
    }
    for text in &texts.sorted {
        out.extend_from_slice(text.as_bytes());
    }
    for text in info {
        put(&mut out, texts.of(text));
    }
    for code in &codes {
        put(&mut out, texts.of(code));
    }
    for ([name, within, code, other], kind, own) in &towns {
        for n in [
            *name,
            *other,
            *within,
            *code,
            *kind,
            count(own.len(), "areas")?,
        ] {
            put(&mut out, n);
        }
    }
    for area in towns.iter().flat_map(|town| &town.2) {
        put(&mut out, *area);
    }
    for ([name, code, place, other], own, _, _) in &areas {
        for n in [*name, *other, *code, *place, count(own.len(), "streets")?] {
            put(&mut out, n);
        }
    }
    for street in areas.iter().flat_map(|area| &area.1) {
        put(
            &mut out,
            if street.2 {
                street.0 | OUTSIDE
            } else {
                street.0
            },
        );
    }
    for street in areas.iter().flat_map(|area| &area.1) {
        out.extend_from_slice(&street.1.to_le_bytes());
    }
    for (street, other) in others {
        put(&mut out, street);
        put(&mut out, other);
    }
    if more {
        let known = areas.iter().map(|area| area.2 .1.len()).sum();
        let mut run = Vec::new();
        let mut ends = Vec::with_capacity(areas.len());
        for (_, streets, (_, _, alone), _) in &areas {
            let own: Vec<Doors<u32>> = streets
                .iter()
                .map(|street| numbered_doors(&street.4, &suffix_numbers))
                .collect();
            details::encode(&mut run, alone, own.iter()).ok_or(WriteError::TooMany("numbers"))?;
            ends.push(count(run.len(), "numbers")?);
        }
        for (n, what) in [
            (words.len(), "words"),
            (known, "known names"),
            (suffixes.len(), "suffixes"),
            (run.len(), "numbers"),
        ] {
            put(&mut out, count(n, what)?);
        }
        put(&mut out, texts.of(&draft.postcodes));
        put(&mut out, draft.areas_are as u32);
        for (word, read_as) in &words {
            put(&mut out, texts.of(word));
            put(&mut out, texts.of(read_as));
        }
        for area in &areas {
            put(&mut out, area.2 .0);
        }
        for (n, area) in areas.iter().enumerate() {
            for name in &area.2 .1 {
                put(&mut out, count(n, "areas")?);
                put(&mut out, *name);
            }
        }
        for (suffix, _) in &suffixes {
            put(&mut out, texts.of(suffix));
        }
        for end in ends {
            put(&mut out, end);
        }
        out.extend_from_slice(&run);
    }
    if out.len() > MOST_BYTES {
        return Err(WriteError::TooLarge);
    }
    Ok(out)
}

/// The doors with their suffixes as numbers, 0 for none.
fn numbered_doors(doors: &Doors<&str>, suffixes: &BTreeMap<&str, u32>) -> Doors<u32> {
    let number = |suffix: &str| suffixes.get(suffix).copied().unwrap_or(0);
    doors
        .iter()
        .map(|(code, doors)| {
            let doors = doors.iter().map(|(door, suffix)| (*door, number(suffix)));
            (*code, doors.collect())
        })
        .collect()
}

/// Whether `text` is one word as names are compared.
pub(crate) fn is_word(text: &str) -> bool {
    !text.is_empty() && !text.contains(' ') && fold(text) == text
}

fn put(out: &mut Vec<u8>, n: u32) {
    out.extend_from_slice(&n.to_le_bytes());
}

fn count(n: usize, what: &'static str) -> Result<u32, WriteError> {
    u32::try_from(n)
        .ok()
        .filter(|n| *n < OUTSIDE)
        .ok_or(WriteError::TooMany(what))
}

/// Every text once.
#[derive(Default)]
struct Texts<'a>(BTreeSet<&'a str>);

impl<'a> Texts<'a> {
    fn add(&mut self, text: &'a str) -> Result<(), WriteError> {
        if text.len() > MOST_NAME || !text.chars().all(is_shown) {
            return Err(WriteError::Name(text.chars().take(80).collect()));
        }
        self.0.insert(text);
        Ok(())
    }
    fn add_name(&mut self, text: &'a str) -> Result<(), WriteError> {
        if fold(text).is_empty() {
            return Err(WriteError::Name(text.chars().take(80).collect()));
        }
        self.add(text)
    }
    /// A text of several lines, such as a notice.
    fn add_long(&mut self, text: &'a str) -> Result<(), WriteError> {
        if !text.chars().all(|c| is_shown(c) || c == '\n') {
            return Err(WriteError::Name(text.chars().take(80).collect()));
        }
        self.0.insert(text);
        Ok(())
    }
    /// The texts in the order they are compared in, so a text's number says
    /// where it comes in a list.
    fn numbered(mut self) -> Result<Numbered<'a>, WriteError> {
        self.0.insert("");
        let mut sorted: Vec<(String, &str)> = self.0.iter().map(|t| (fold(t), *t)).collect();
        sorted.sort_unstable();
        let sorted: Vec<&str> = sorted.into_iter().map(|(_, text)| text).collect();
        let mut numbers = BTreeMap::new();
        for (n, text) in sorted.iter().enumerate() {
            numbers.insert(*text, count(n, "texts")?);
        }
        Ok(Numbered { sorted, numbers })
    }
}

struct Numbered<'a> {
    sorted: Vec<&'a str>,
    numbers: BTreeMap<&'a str, u32>,
}

impl Numbered<'_> {
    /// Every text asked for was added first; an unknown one would be "none".
    fn of(&self, text: &str) -> u32 {
        self.numbers.get(text).copied().unwrap_or(0)
    }
}
