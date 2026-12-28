//! Reading a pack, and the three questions the steps ask.

use crate::details::{Pattern, Read, Run};
use crate::format::{is_word, AREA, COUNTS, COUNTS_MORE, INFO, MAGIC, MAGIC_MORE, OUTSIDE, TOWN};
use crate::text::{fold, is_shown, Fit, Wanted, Words};
use crate::{MOST_BYTES, MOST_NAME, MOST_ROWS, MOST_TEXT};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;
use thiserror::Error;

/// Why a pack, or a question to it, was refused.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum PackError {
    #[error("the file is larger than a place pack may be")]
    TooLarge,
    #[error("the file is not a place pack this version can read")]
    NotAPack,
    #[error("the file is not the one that was expected")]
    WrongDigest,
    #[error("the place pack is damaged: {0}")]
    Damaged(&'static str),
    #[error("the place pack has no such town")]
    NoSuchTown,
    #[error("the place pack has no such area")]
    NoSuchArea,
    #[error("the place pack has no such street")]
    NoSuchStreet,
    #[error("the text to look for is too long")]
    TextTooLong,
}

/// What a pack says of itself. The screens show `credit` beside every list
/// made from it, and `notice` where data sources are named.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Info {
    /// ISO 3166-1 alpha-2.
    pub country: String,
    /// The release of the source the pack was made from.
    pub version: String,
    /// Who the places come from, in a few words: every source of the pack.
    pub credit: String,
    /// The statements the sources ask for, one a line.
    pub notice: String,
    /// The name of the data's licence.
    pub licence: String,
    /// Parts of the country it does not cover, one a line.
    pub left_out: String,
}

/// What kind of place a town is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u32)]
pub enum Kind {
    City = 0,
    Town = 1,
    Village = 2,
    Hamlet = 3,
    /// An administrative area that people name as they would a town.
    District = 4,
    Other = 5,
    /// A part of a town, listed so that its own name is found too.
    Suburb = 6,
}

impl Kind {
    fn of(n: u32) -> Option<Self> {
        Some(match n {
            0 => Self::City,
            1 => Self::Town,
            2 => Self::Village,
            3 => Self::Hamlet,
            4 => Self::District,
            5 => Self::Other,
            6 => Self::Suburb,
            _ => return None,
        })
    }
}

/// A town in this pack. It means nothing in a pack of another version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TownId(pub u32);

/// An area in this pack. It means nothing in a pack of another version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AreaId(pub u32);

/// A street in this pack. It means nothing in a pack of another version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StreetId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Town<'a> {
    pub id: TownId,
    pub name: &'a str,
    /// The name in the place's other language; empty for none.
    pub other_name: &'a str,
    /// Where it is, to tell two of one name apart.
    pub within: &'a str,
    /// The first part of its postcodes, when `within` is not enough.
    pub code: &'a str,
    pub kind: Kind,
    pub areas: usize,
    pub streets: usize,
    /// It was found by where it is and not by its own name.
    pub around: bool,
    /// Another town here has its name.
    pub same_name: bool,
    /// Another has its name and is in the same place, in words.
    pub same_words: bool,
    /// The other name it was found by; empty when it was one of the above.
    pub found_by: &'a str,
}

/// What people call the areas of a country, for the words around a list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AreaKind {
    /// No one word: parts of a town, villages.
    #[default]
    Area,
    /// Civil parishes, and the towns municipalities.
    Parish,
}

impl AreaKind {
    fn of(n: u32) -> Option<Self> {
        [Self::Area, Self::Parish]
            .into_iter()
            .find(|kind| *kind as u32 == n)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area<'a> {
    pub id: AreaId,
    pub name: &'a str,
    pub other_name: &'a str,
    pub code: &'a str,
    /// The town its addresses are written with.
    pub place: &'a str,
    pub streets: usize,
    /// Another area in this list has its name.
    pub same_name: bool,
    /// Its full name, when `name` is short for it.
    pub official_name: &'a str,
    /// The other name it was found by; empty when it was one of the above.
    pub found_by: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Street<'a> {
    pub id: StreetId,
    pub name: &'a str,
    pub other_name: &'a str,
    /// The first part of its postcodes: tells two of one name apart.
    pub code: &'a str,
    pub area: AreaId,
    pub area_name: &'a str,
    /// The town its address is written with.
    pub place: &'a str,
    /// It is outside any settlement, so its area is only the nearest one.
    pub outside: bool,
    /// Where that town is, when another town here has its name; else empty.
    pub within: &'a str,
    /// Its town has another street of this name, under another code.
    pub shared: bool,
    /// Its town has another of this name under this very code, in another
    /// area: the same road going on, or one of the same name.
    pub twice: bool,
    /// Another street in this list has its name, area and town.
    pub same_words: bool,
}

/// A door number the pack has for a street. A number it does not have may
/// exist all the same.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Door {
    /// As people write it: `12`, `12 A`.
    pub number: String,
    /// `None` when it has several, on this street or on one of its name in
    /// another area of the town: [`Pack::postcodes`] lists them.
    pub postcode: Option<String>,
}

/// Whose postcodes are asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostcodesOf<'a> {
    /// The addresses there that have no street.
    NoStreet(Scope),
    /// A street, and those of its name in the town's other areas.
    Street(StreetId),
    /// The same for one number.
    Door(StreetId, &'a str),
}

/// A postcode, and where the pack has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Postcode<'a> {
    pub postcode: String,
    pub home: Home<'a>,
}

/// Where an address is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Home<'a> {
    pub area_name: &'a str,
    /// The town its address is written with.
    pub place: &'a str,
    /// Where that town is, when another town here has its name; else empty.
    pub within: &'a str,
}

/// Which part of a list to answer. At most [`MOST_ROWS`] rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Page {
    pub skip: usize,
    pub rows: usize,
}

impl Page {
    pub fn first(rows: usize) -> Self {
        Self { skip: 0, rows }
    }
}

/// One page of a list, and how long the whole list is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found<T> {
    pub rows: Vec<T>,
    pub total: usize,
}

/// Where to look for streets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Everywhere in a town: "All of …".
    Town(TownId),
    Area(AreaId),
}

struct TownRow {
    name: u32,
    other: u32,
    within: u32,
    code: u32,
    kind: Kind,
    areas: Range<usize>,
    streets: usize,
}

struct AreaRow {
    name: u32,
    other: u32,
    code: u32,
    place: u32,
    streets: Range<usize>,
}

/// A pack in memory.
pub struct Pack {
    texts: String,
    ends: Vec<u32>,
    info: Info,
    codes: Vec<u32>,
    towns: Vec<TownRow>,
    town_areas: Vec<u32>,
    areas: Vec<AreaRow>,
    street_names: Vec<u32>,
    street_codes: Vec<u16>,
    others: Vec<(u32, u32)>,
    /// The names of more than one town.
    common: BTreeSet<u32>,
    /// The names, with where they are, of more than one town.
    twins: BTreeSet<(u32, u32)>,
    /// The names that need a region beside them. A parish of its own town's
    /// name does not make that one of two towns.
    unclear: BTreeSet<u32>,
    more: More,
}

/// What version 2 adds; empty for a pack of version 1.
#[derive(Default)]
struct More {
    areas_are: AreaKind,
    pattern: Pattern,
    words: Words,
    official: Vec<u32>,
    /// Other names of areas, by area.
    known: Vec<(u32, u32)>,
    suffixes: Vec<u32>,
    /// Where each area ends in the details.
    ends: Vec<u32>,
    details: Vec<u8>,
}

/// The rest of the file.
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], PackError> {
        let (taken, rest) = self
            .0
            .split_at_checked(n)
            .ok_or(PackError::Damaged("it ends early"))?;
        self.0 = rest;
        Ok(taken)
    }
    /// `n` numbers. The bytes are there before anything is allocated.
    fn numbers(&mut self, n: usize) -> Result<Vec<u32>, PackError> {
        let size = n
            .checked_mul(4)
            .ok_or(PackError::Damaged("a count is too large"))?;
        let bytes = self.take(size)?.chunks_exact(4);
        Ok(bytes
            .map(|b| b.iter().rev().fold(0, |n, byte| n << 8 | u32::from(*byte)))
            .collect())
    }
    fn rows(&mut self, n: usize, wide: usize) -> Result<Vec<u32>, PackError> {
        self.numbers(
            n.checked_mul(wide)
                .ok_or(PackError::Damaged("a count is too large"))?,
        )
    }
}

fn size(n: u32) -> Result<usize, PackError> {
    usize::try_from(n).map_err(|_| PackError::Damaged("a count is too large"))
}

/// The next `n` places after `from`, within `most`.
fn next(from: &mut usize, n: u32, most: usize) -> Result<Range<usize>, PackError> {
    let end = from
        .checked_add(size(n)?)
        .filter(|end| *end <= most)
        .ok_or(PackError::Damaged("a list is longer than its table"))?;
    let range = *from..end;
    *from = end;
    Ok(range)
}

impl Pack {
    /// The pack in `bytes`, when they are the ones whose SHA-256 is
    /// `digest`, in lower case hexadecimal.
    pub fn read_expected(bytes: &[u8], digest: &str) -> Result<Self, PackError> {
        if bytes.len() > MOST_BYTES {
            return Err(PackError::TooLarge);
        }
        if Self::digest(bytes) != digest {
            return Err(PackError::WrongDigest);
        }
        Self::read(bytes)
    }

    /// The SHA-256 of `bytes`, in lower case hexadecimal.
    pub fn digest(bytes: &[u8]) -> String {
        Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    /// The pack in `bytes`, checked from end to end.
    pub fn read(bytes: &[u8]) -> Result<Self, PackError> {
        if bytes.len() > MOST_BYTES {
            return Err(PackError::TooLarge);
        }
        let mut rest = Bytes(bytes);
        let has_more = match rest.take(MAGIC.len()) {
            Ok(magic) if magic == MAGIC => false,
            Ok(magic) if magic == MAGIC_MORE => true,
            _ => return Err(PackError::NotAPack),
        };
        let counts = rest.numbers(COUNTS)?;
        let [texts, text_bytes, codes, towns, town_areas, areas, streets, others] = counts[..]
        else {
            return Err(PackError::Damaged("it ends early"));
        };
        let ends = rest.numbers(size(texts)?)?;
        let texts = std::str::from_utf8(rest.take(size(text_bytes)?)?)
            .map_err(|_| PackError::Damaged("a text is not UTF-8"))?
            .to_owned();
        let mut from = 0;
        for end in &ends {
            let end = size(*end)?;
            if texts.get(from..end).is_none() {
                return Err(PackError::Damaged("a text is out of place"));
            }
            from = end;
        }
        if from != texts.len() || ends.first() != Some(&0) {
            return Err(PackError::Damaged("a text is out of place"));
        }
        let text = |n: u32| match size(n)? < ends.len() {
            true => Ok(n),
            false => Err(PackError::Damaged("a text is missing")),
        };

        let info = rest.numbers(INFO)?;
        let codes = rest.numbers(size(codes)?)?;
        for n in info.iter().chain(&codes) {
            text(*n)?;
        }

        let rows = rest.rows(size(towns)?, TOWN)?;
        let mut at = 0;
        let mut towns = Vec::with_capacity(rows.len() / TOWN);
        for row in rows.chunks_exact(TOWN) {
            let [name, other, within, code, kind, own] = *row else {
                continue;
            };
            towns.push(TownRow {
                name: text(name)?,
                other: text(other)?,
                within: text(within)?,
                code: text(code)?,
                kind: Kind::of(kind).ok_or(PackError::Damaged("a kind is unknown"))?,
                areas: next(&mut at, own, size(town_areas)?)?,
                streets: 0,
            });
        }
        if at != size(town_areas)? {
            return Err(PackError::Damaged("an area belongs to no town"));
        }
        let town_areas = rest.numbers(at)?;

        let rows = rest.rows(size(areas)?, AREA)?;
        let mut at = 0;
        let mut areas = Vec::with_capacity(rows.len() / AREA);
        for row in rows.chunks_exact(AREA) {
            let [name, other, code, place, own] = *row else {
                continue;
            };
            areas.push(AreaRow {
                name: text(name)?,
                other: text(other)?,
                code: text(code)?,
                place: text(place)?,
                streets: next(&mut at, own, size(streets)?)?,
            });
        }
        if at != size(streets)? {
            return Err(PackError::Damaged("a street belongs to no area"));
        }
        for town in &mut towns {
            // Each area once, in order, so a town never has more streets
            // than the pack does.
            let own = town_areas
                .get(town.areas.clone())
                .ok_or(PackError::Damaged("an area is missing"))?;
            if own.windows(2).any(|pair| pair[0] >= pair[1]) {
                return Err(PackError::Damaged("a town's areas are out of order"));
            }
            for area in own {
                town.streets += areas
                    .get(size(*area)?)
                    .ok_or(PackError::Damaged("an area is missing"))?
                    .streets
                    .len();
            }
        }

        let street_names = rest.numbers(at)?;
        for name in &street_names {
            text(name & !OUTSIDE)?;
        }
        let street_codes: Vec<u16> = rest
            .take(
                at.checked_mul(2)
                    .ok_or(PackError::Damaged("a count is too large"))?,
            )?
            .chunks_exact(2)
            .map(|b| b.iter().rev().fold(0, |n, byte| n << 8 | u16::from(*byte)))
            .collect();
        if street_codes.iter().any(|n| usize::from(*n) >= codes.len()) {
            return Err(PackError::Damaged("a code is missing"));
        }
        let others = rest.rows(size(others)?, 2)?;
        let others: Vec<(u32, u32)> = others.chunks_exact(2).map(|row| (row[0], row[1])).collect();
        for (street, name) in &others {
            text(*name)?;
            if size(*street)? >= at {
                return Err(PackError::Damaged("a street is missing"));
            }
        }
        if others.windows(2).any(|pair| pair[0].0 >= pair[1].0) {
            return Err(PackError::Damaged("the other names are out of order"));
        }
        let more = match has_more {
            true => rest.numbers(COUNTS_MORE + 2)?,
            false => Vec::new(),
        };
        let more = match more[..] {
            [words, known, suffixes, details, pattern, areas_are] => {
                text(pattern)?;
                let words = rest.rows(size(words)?, 2)?;
                let official = rest.numbers(areas.len())?;
                let known = rest.rows(size(known)?, 2)?;
                let known: Vec<(u32, u32)> =
                    known.chunks_exact(2).map(|row| (row[0], row[1])).collect();
                let suffixes = rest.numbers(size(suffixes)?)?;
                let ends = rest.numbers(areas.len())?;
                let details = rest.take(size(details)?)?.to_vec();
                for n in words.iter().chain(&official).chain(&suffixes) {
                    text(*n)?;
                }
                for (area, name) in &known {
                    text(*name)?;
                    if size(*area)? >= areas.len() {
                        return Err(PackError::Damaged("an area is missing"));
                    }
                }
                if known.windows(2).any(|pair| pair[0] >= pair[1]) {
                    return Err(PackError::Damaged("the known names are out of order"));
                }
                Some((
                    pattern,
                    words,
                    More {
                        areas_are: AreaKind::of(areas_are)
                            .ok_or(PackError::Damaged("its areas are of no kind"))?,
                        official,
                        known,
                        suffixes,
                        ends,
                        details,
                        ..More::default()
                    },
                ))
            }
            _ => None,
        };
        if !rest.0.is_empty() {
            return Err(PackError::Damaged("it does not end where it should"));
        }

        let mut pack = Self {
            texts,
            ends,
            info: Info::default(),
            codes,
            towns,
            town_areas,
            areas,
            street_names,
            street_codes,
            others,
            common: BTreeSet::new(),
            twins: BTreeSet::new(),
            unclear: BTreeSet::new(),
            more: More::default(),
        };
        pack.common = repeated(pack.towns.iter().map(|town| town.name));
        pack.twins = repeated(pack.towns.iter().map(|town| (town.name, town.within)));
        let pattern = more.as_ref().map(|(pattern, _, _)| *pattern);
        if let Some((pattern, words, more)) = more {
            pack.more = more;
            pack.more.pattern = Pattern::of(pack.text(pattern))
                .ok_or(PackError::Damaged("its postcodes cannot be written"))?;
            pack.more.words = pack.read_words(&words)?;
            pack.check_details()?;
        }
        let parishes = pack.more.areas_are == AreaKind::Parish;
        let towns = pack.towns.iter();
        let towns = towns.filter(|town| !parishes || town.kind != Kind::Suburb);
        pack.unclear = repeated(towns.map(|town| town.name));
        // Names are shown on one line: only characters that are seen, and the line
        // breaks of the pack's own statements.
        for n in 0..pack.ends.len() {
            let n = u32::try_from(n).map_err(|_| PackError::Damaged("a count is too large"))?;
            let text = pack.text(n);
            let long = info.contains(&n);
            if !text.chars().all(|c| is_shown(c) || (long && c == '\n')) {
                return Err(PackError::Damaged(
                    "a text has characters that are not shown",
                ));
            }
        }
        // A text of the pack's own statements may be long and have lines, but
        // not where a table has it as a name.
        const TEXT: u8 = 1;
        const NAME: u8 = 2;
        let mut uses = vec![0; pack.ends.len()];
        let mut used = |n: u32, how: u8| {
            if let Some(text) = uses.get_mut(n as usize) {
                *text |= how;
            }
        };
        pack.codes.iter().for_each(|n| used(*n, TEXT));
        for town in &pack.towns {
            used(town.name, NAME);
            for n in [town.other, town.within, town.code] {
                used(n, TEXT);
            }
        }
        for area in &pack.areas {
            used(area.name, NAME);
            for n in [area.other, area.code, area.place] {
                used(n, TEXT);
            }
        }
        for name in &pack.street_names {
            used(name & !OUTSIDE, NAME);
        }
        pack.others.iter().for_each(|(_, name)| used(*name, TEXT));
        pack.more.official.iter().for_each(|n| used(*n, TEXT));
        pack.more
            .known
            .iter()
            .for_each(|(_, name)| used(*name, NAME));
        pack.more.suffixes.iter().for_each(|n| used(*n, NAME));
        pattern.iter().for_each(|n| used(*n, TEXT));
        for (n, how) in uses.iter().enumerate().filter(|(_, how)| **how != 0) {
            let text = pack.text(u32::try_from(n).unwrap_or_default());
            if text.len() > MOST_NAME || text.contains('\n') {
                return Err(PackError::Damaged("a name is too long"));
            }
            // A name nothing can be looked for by, such as an empty one.
            if how & NAME != 0 && !text.chars().any(char::is_alphanumeric) {
                return Err(PackError::Damaged("a name is empty"));
            }
        }
        let own = |n: usize| {
            info.get(n)
                .map(|n| pack.text(*n).to_owned())
                .unwrap_or_default()
        };
        pack.info = Info {
            country: own(0),
            version: own(1),
            credit: own(2),
            notice: own(3),
            licence: own(4),
            left_out: own(5),
        };
        Ok(pack)
    }

    fn read_words(&self, rows: &[u32]) -> Result<Words, PackError> {
        let mut words = HashMap::with_capacity(rows.len() / 2);
        for row in rows.chunks_exact(2) {
            let (word, read_as) = (self.text(row[0]), self.text(row[1]));
            if !is_word(word) || !(read_as.is_empty() || is_word(read_as)) {
                return Err(PackError::Damaged("a word is not one"));
            }
            words.insert(word.to_owned(), read_as.to_owned());
        }
        Ok(Words(words))
    }

    /// Reads every area's details once, so that a question later cannot find
    /// them damaged.
    fn check_details(&self) -> Result<(), PackError> {
        let mut from = 0;
        for (n, area) in self.areas.iter().enumerate() {
            let end = self.more.ends.get(n).copied().unwrap_or_default();
            if end < from {
                return Err(PackError::Damaged("the numbers are out of order"));
            }
            from = end;
            let (mut run, _) = self.details_of(n)?;
            for _ in area.streets.clone() {
                run.street()?;
            }
            if !run.is_done() {
                return Err(PackError::Damaged("a number belongs to no street"));
            }
        }
        if from as usize != self.more.details.len() {
            return Err(PackError::Damaged("a number belongs to no street"));
        }
        Ok(())
    }

    fn details_of(&self, area: usize) -> Result<(Run<'_>, Vec<u32>), PackError> {
        let end = |n: usize| self.more.ends.get(n).map(|end| *end as usize);
        let from = area.checked_sub(1).and_then(end).unwrap_or_default();
        let bytes = end(area)
            .and_then(|end| self.more.details.get(from..end))
            .ok_or(PackError::Damaged("the numbers are out of order"))?;
        let (pattern, suffixes) = (&self.more.pattern, &self.more.suffixes);
        Run::new(bytes, pattern.end, suffixes.len())
    }

    pub fn areas_are(&self) -> AreaKind {
        self.more.areas_are
    }

    /// Whether it has postcodes and door numbers.
    pub fn has_doors(&self) -> bool {
        self.more.pattern.end > 0
    }

    /// The postcodes of an area's addresses that have no street.
    pub fn area_postcodes(&self, area: AreaId) -> Result<Vec<String>, PackError> {
        let n = area.0 as usize;
        if n >= self.areas.len() {
            return Err(PackError::NoSuchArea);
        }
        if !self.has_doors() {
            return Ok(Vec::new());
        }
        let (_, codes) = self.details_of(n)?;
        let pattern = &self.more.pattern;
        Ok(codes
            .into_iter()
            .map(|code| pattern.written(code))
            .collect())
    }

    fn details_of_street(&self, street: StreetId) -> Result<Read, PackError> {
        let mut read = self.details_of_streets(&[street])?;
        Ok(read.pop().map(|(_, read)| read).unwrap_or_default())
    }

    /// The area and the details of each of `streets`, which are in order. An
    /// area is read once, however many of them it has.
    fn details_of_streets(&self, streets: &[StreetId]) -> Result<Vec<(usize, Read)>, PackError> {
        let mut found = Vec::with_capacity(streets.len());
        let mut open: Option<(usize, Run<'_>, usize)> = None;
        for street in streets {
            let street = street.0 as usize;
            if street >= self.street_names.len() {
                return Err(PackError::NoSuchStreet);
            }
            // The areas' streets follow one another.
            let area = self.areas.partition_point(|a| a.streets.end <= street);
            if !self.has_doors() {
                found.push((area, Read::new()));
                continue;
            }
            let (mut run, mut at) = match open.take() {
                Some((own, run, at)) if own == area && at <= street => (run, at),
                _ => {
                    let row = self.areas.get(area).ok_or(PackError::NoSuchStreet)?;
                    (self.details_of(area)?.0, row.streets.start)
                }
            };
            while at < street {
                run.street()?;
                at += 1;
            }
            found.push((area, run.street()?));
            open = Some((area, run, at + 1));
        }
        Ok(found)
    }

    /// The postcodes of a street. One is that of all of it, as far as the
    /// pack knows.
    pub fn street_postcodes(&self, street: StreetId) -> Result<Vec<String>, PackError> {
        let codes = self.details_of_street(street)?.into_iter();
        Ok(codes
            .map(|(code, _)| self.more.pattern.written(code))
            .collect())
    }

    /// The name of a street, and where it is.
    pub fn street(&self, street: StreetId) -> Result<(&str, Home<'_>), PackError> {
        let at = street.0 as usize;
        let name = self.street_names.get(at).ok_or(PackError::NoSuchStreet)?;
        let area = self.areas.partition_point(|a| a.streets.end <= at);
        let homes = self.homes([area].into_iter());
        let home = homes.get(&area).ok_or(PackError::NoSuchStreet)?;
        Ok((self.text(name & !OUTSIDE), *home))
    }

    /// Where the addresses of each of these areas are.
    fn homes(&self, areas: impl Iterator<Item = usize> + Clone) -> BTreeMap<usize, Home<'_>> {
        let within = self.within(areas.clone().filter_map(|n| u32::try_from(n).ok()));
        let within = |n: usize| within.get(&u32::try_from(n).ok()?).copied();
        areas
            .filter_map(|n| {
                let area = self.areas.get(n)?;
                let home = Home {
                    area_name: self.text(area.name),
                    place: self.text(area.place),
                    within: within(n).map_or("", |text| self.text(text)),
                };
                Some((n, home))
            })
            .collect()
    }

    /// The door numbers of a street that begin with `text`, lowest first,
    /// each once.
    pub fn doors(
        &self,
        street: StreetId,
        text: &str,
        page: Page,
    ) -> Result<Found<Door>, PackError> {
        if text.chars().count() > MOST_TEXT {
            return Err(PackError::TextTooLong);
        }
        let wanted = groups(text);
        let mut found: BTreeMap<(u32, &str), BTreeSet<u32>> = BTreeMap::new();
        for (_, doors) in self.details_of_street(street)? {
            for (digits, suffix) in doors {
                let suffix = self.suffix(suffix);
                if begins(&groups(&written(digits, suffix)), &wanted) {
                    found.entry((digits, suffix)).or_default();
                }
            }
        }
        for (_, namesake) in self.details_of_streets(&self.namesakes(street)?)? {
            for (code, doors) in namesake {
                for (digits, suffix) in doors {
                    if let Some(own) = found.get_mut(&(digits, self.suffix(suffix))) {
                        own.insert(code);
                    }
                }
            }
        }
        let found: Vec<_> = found.into_iter().collect();
        Ok(paged(&found, page, |((digits, suffix), codes)| {
            let only = codes.first().filter(|_| codes.len() == 1);
            Some(Door {
                number: written(*digits, suffix),
                postcode: only.map(|code| self.more.pattern.written(*code)),
            })
        }))
    }

    /// The postcodes there that begin with `text`: those of the street asked
    /// for before those of its namesakes, and by area where there is none.
    pub fn postcodes(
        &self,
        of: PostcodesOf<'_>,
        text: &str,
        page: Page,
    ) -> Result<Found<Postcode<'_>>, PackError> {
        let mut found: Vec<(u32, usize)> = Vec::new();
        match of {
            PostcodesOf::NoStreet(_) if !self.has_doors() => {}
            PostcodesOf::NoStreet(scope) => {
                let areas: Vec<usize> = match scope {
                    Scope::Town(town) => self.areas_of(town)?.iter().map(|n| *n as usize).collect(),
                    Scope::Area(area) => vec![area.0 as usize],
                };
                for area in areas {
                    if area >= self.areas.len() {
                        return Err(PackError::NoSuchArea);
                    }
                    found.extend(
                        self.details_of(area)?
                            .1
                            .into_iter()
                            .map(|code| (code, area)),
                    );
                }
                found.sort_unstable();
            }
            PostcodesOf::Street(street) | PostcodesOf::Door(street, _) => {
                let number = match of {
                    PostcodesOf::Door(_, number) => Some(groups(number)),
                    _ => None,
                };
                let mut seen = BTreeSet::new();
                let own = self.details_of_streets(&[street])?;
                let others = self.details_of_streets(&self.namesakes(street)?)?;
                for (area, read) in own.into_iter().chain(others) {
                    for (code, doors) in read {
                        let has = |number: &Vec<String>| {
                            doors.iter().any(|(digits, suffix)| {
                                groups(&written(*digits, self.suffix(*suffix))) == *number
                            })
                        };
                        if number.as_ref().is_none_or(has) && seen.insert(code) {
                            found.push((code, area));
                        }
                    }
                }
            }
        }
        let wanted = squeezed(text);
        let pattern = &self.more.pattern;
        found.retain(|(code, _)| squeezed(&pattern.written(*code)).starts_with(&wanted));
        let shown = found.iter().skip(page.skip).take(page.rows.min(MOST_ROWS));
        let homes = self.homes(shown.map(|(_, area)| *area));
        Ok(paged(&found, page, |(code, area)| {
            Some(Postcode {
                postcode: pattern.written(*code),
                home: *homes.get(area)?,
            })
        }))
    }

    fn suffix(&self, n: Option<u32>) -> &str {
        n.and_then(|n| self.more.suffixes.get(n as usize))
            .map_or("", |n| self.text(*n))
    }

    /// A street's name as it is told from others. With postcodes at stake,
    /// "Rua Flores" and "Rua das Flores" are one.
    fn alike(&self, name: u32) -> Alike {
        match self.has_doors() {
            true => Alike::Read(self.more.words.read(&fold(self.text(name))).into_owned()),
            false => Alike::Written(name),
        }
    }

    /// Every street of this one's name in its town, itself too, in order.
    fn namesakes(&self, street: StreetId) -> Result<Vec<StreetId>, PackError> {
        let at = street.0 as usize;
        let name = |street: usize| self.street_names.get(street).map(|n| n & !OUTSIDE);
        let own = self.areas.partition_point(|a| a.streets.end <= at);
        let place = self.areas.get(own).ok_or(PackError::NoSuchStreet)?.place;
        let areas = self.areas.iter().filter(|area| area.place == place);
        let wanted = name(at).map(|name| self.alike(name));
        Ok(areas
            .flat_map(|area| area.streets.clone())
            .filter(|street| name(*street).map(|name| self.alike(name)) == wanted)
            .filter_map(|street| u32::try_from(street).ok().map(StreetId))
            .collect())
    }

    /// The best other name of an area for what is wanted.
    fn known_by(&self, area: usize, wanted: &Wanted<'_>) -> Option<(Fit, u32)> {
        let from = self
            .more
            .known
            .partition_point(|row| (row.0 as usize) < area);
        let known = self.more.known.iter().skip(from);
        known
            .take_while(|row| row.0 as usize == area)
            .map(|row| row.1)
            .chain(self.more.official.get(area).copied())
            .filter_map(|name| Some((wanted.fit(&fold(self.text(name)))?, name)))
            .min()
    }

    pub fn info(&self) -> &Info {
        &self.info
    }

    /// Text `n`. Every number in the tables was checked; an unknown one
    /// would read as empty.
    fn text(&self, n: u32) -> &str {
        let n = n as usize;
        let end = self.ends.get(n).map_or(0, |end| *end as usize);
        let from = n
            .checked_sub(1)
            .and_then(|n| self.ends.get(n))
            .map_or(0, |end| *end as usize);
        self.texts.get(from..end).unwrap_or_default()
    }

    fn wanted(&self, text: &str) -> Result<Wanted<'_>, PackError> {
        if text.chars().count() > MOST_TEXT {
            return Err(PackError::TextTooLong);
        }
        Ok(Wanted::new(text, &self.more.words))
    }

    /// The towns `text` names, best first: those whose name starts with it
    /// and any larger one that has its words; then the others with its words
    /// in their name or in where they are; then those it begins. Within
    /// each, the ones with the most streets first. Nothing typed finds
    /// nothing.
    pub fn towns(&self, text: &str, page: Page) -> Result<Found<Town<'_>>, PackError> {
        let wanted = self.wanted(text)?;
        if wanted.is_empty() {
            return Ok(Found {
                rows: Vec::new(),
                total: 0,
            });
        }
        let mut found = Vec::new();
        let mut largest = 0;
        for (n, town) in self.towns.iter().enumerate() {
            let own = [town.name, town.other]
                .into_iter()
                .filter_map(|name| wanted.fit(&fold(self.text(name))))
                .min();
            // A part of a town is its one area, under any of that one's names,
            // but its own come first.
            let known = match (town.kind, self.town_areas.get(town.areas.clone())) {
                (Kind::Suburb, Some([area])) => self.known_by(*area as usize, &wanted),
                _ => None,
            };
            let (fit, around, by) = match (own, known) {
                (Some(Fit::Starts | Fit::Words), _) => (own, false, 0),
                (_, Some((Fit::Starts | Fit::Words, by))) => (Some(Fit::Words), false, by),
                _ if wanted.words(&fold(self.text(town.within))) => (Some(Fit::Words), true, 0),
                (Some(_), _) => (own, false, 0),
                (None, Some((_, by))) => (Some(Fit::Parts), false, by),
                (None, None) => (None, false, 0),
            };
            if let Some(fit) = fit {
                if fit == Fit::Starts {
                    largest = largest.max(town.streets);
                }
                found.push((fit, std::cmp::Reverse(town.streets), n, around, by));
            }
        }
        for (fit, streets, _, around, by) in &mut found {
            if *fit == Fit::Words && !*around && *by == 0 && streets.0 > largest {
                *fit = Fit::Starts;
            }
        }
        found.sort_unstable();
        Ok(paged(&found, page, |(_, _, n, around, by)| {
            let town = self.towns.get(*n)?;
            Some(Town {
                id: TownId(u32::try_from(*n).ok()?),
                name: self.text(town.name),
                other_name: self.text(town.other),
                within: self.text(town.within),
                code: self.text(town.code),
                kind: town.kind,
                areas: town.areas.len(),
                streets: town.streets,
                around: *around,
                same_name: self.common.contains(&town.name),
                same_words: self.twins.contains(&(town.name, town.within)),
                found_by: self.text(*by),
            })
        }))
    }

    fn areas_of(&self, town: TownId) -> Result<&[u32], PackError> {
        self.towns
            .get(town.0 as usize)
            .and_then(|town| self.town_areas.get(town.areas.clone()))
            .ok_or(PackError::NoSuchTown)
    }

    /// A town's name.
    pub fn town_name(&self, town: TownId) -> Result<&str, PackError> {
        let town = self
            .towns
            .get(town.0 as usize)
            .ok_or(PackError::NoSuchTown)?;
        Ok(self.text(town.name))
    }

    /// The areas of a town, by name; `text` shortens the list.
    pub fn areas(
        &self,
        town: TownId,
        text: &str,
        page: Page,
    ) -> Result<Found<Area<'_>>, PackError> {
        let wanted = self.wanted(text)?;
        // Areas are stored by name, so their numbers are in order.
        let found: Vec<(u32, u32)> = self
            .areas_of(town)?
            .iter()
            .filter_map(|n| {
                let area = self.areas.get(*n as usize)?;
                let own = wanted.is_empty()
                    || [area.name, area.other]
                        .into_iter()
                        .any(|name| wanted.fit(&fold(self.text(name))).is_some());
                match own {
                    true => Some((*n, 0)),
                    false => Some((*n, self.known_by(*n as usize, &wanted)?.1)),
                }
            })
            .collect();
        let name = |(n, _): &(u32, u32)| self.areas.get(*n as usize).map(|area| area.name);
        let same = repeated(found.iter().filter_map(name));
        Ok(paged(&found, page, |(n, by)| {
            let area = self.areas.get(*n as usize)?;
            Some(Area {
                id: AreaId(*n),
                name: self.text(area.name),
                other_name: self.text(area.other),
                code: self.text(area.code),
                place: self.text(area.place),
                streets: area.streets.len(),
                same_name: same.contains(&area.name),
                official_name: self.text(self.more.official.get(*n as usize).map_or(0, |n| *n)),
                found_by: self.text(*by),
            })
        }))
    }

    /// The streets of a town or an area, by name; `text` shortens the list,
    /// with the names that start with it first.
    pub fn streets(
        &self,
        scope: Scope,
        text: &str,
        page: Page,
    ) -> Result<Found<Street<'_>>, PackError> {
        let wanted = self.wanted(text)?;
        let one;
        let areas = match scope {
            Scope::Town(town) => self.areas_of(town)?,
            Scope::Area(area) => {
                one = [area.0];
                &one
            }
        };
        let mut found = Vec::new();
        for area in areas {
            let row = self
                .areas
                .get(*area as usize)
                .ok_or(PackError::NoSuchArea)?;
            for street in row.streets.clone() {
                let name = self.street_names.get(street).map_or(0, |n| n & !OUTSIDE);
                let fit = if wanted.is_empty() {
                    Some(Fit::Starts)
                } else {
                    [name, self.other_of(street)]
                        .into_iter()
                        .filter_map(|name| wanted.fit(&fold(self.text(name))))
                        .min()
                };
                // A half-typed word at the start is as good as a whole one.
                let first = matches!(fit, Some(Fit::Starts | Fit::Begins));
                if fit.is_some() {
                    found.push((!first, name, *area, street));
                }
            }
        }
        found.sort_unstable();
        let shown = found.iter().skip(page.skip).take(page.rows.min(MOST_ROWS));
        let shown: Vec<(u32, u32)> = shown.map(|(_, name, area, _)| (*name, *area)).collect();
        let copies = self.copies(&shown);
        let within = self.within(shown.iter().map(|(_, area)| *area));
        // What a row says of a street, for the whole list.
        let words = |name: u32, area: u32| {
            let area = self.areas.get(area as usize)?;
            Some((name, area.name, area.place))
        };
        let mut same: BTreeMap<_, usize> = shown
            .iter()
            .filter_map(|(name, area)| Some((words(*name, *area)?, 0)))
            .collect();
        for (_, name, area, _) in &found {
            if let Some(n) = words(*name, *area).and_then(|words| same.get_mut(&words)) {
                *n += 1;
            }
        }
        Ok(paged(&found, page, |(_, name, n, street)| {
            let area = self.areas.get(*n as usize)?;
            let code = *self.street_codes.get(*street)?;
            let copies = copies.get(&(self.alike(*name), area.place));
            let of_code = |code: u16| {
                let copies = copies.into_iter().flatten();
                copies.filter(|other| **other == code).count()
            };
            Some(Street {
                id: StreetId(u32::try_from(*street).ok()?),
                name: self.text(*name),
                other_name: self.text(self.other_of(*street)),
                code: self.text(*self.codes.get(usize::from(code))?),
                area: AreaId(*n),
                area_name: self.text(area.name),
                place: self.text(area.place),
                outside: self.street_names.get(*street)? & OUTSIDE != 0,
                within: within.get(n).map_or("", |within| self.text(*within)),
                shared: copies.is_some_and(|copies| copies.len() > of_code(code)),
                twice: of_code(code) > 1,
                same_words: words(*name, *n).and_then(|words| same.get(&words)) > Some(&1),
            })
        }))
    }

    /// The codes of every street with one of these names in the same town,
    /// by name and town. The streets are given by name and area.
    fn copies(&self, streets: &[(u32, u32)]) -> BTreeMap<(Alike, u32), Vec<u16>> {
        let place = |area: u32| self.areas.get(area as usize).map_or(0, |area| area.place);
        let mut codes: BTreeMap<(Alike, u32), Vec<u16>> = streets
            .iter()
            .map(|(name, area)| ((self.alike(*name), place(*area)), Vec::new()))
            .collect();
        let places: BTreeSet<u32> = codes.keys().map(|(_, place)| *place).collect();
        for area in self.areas.iter().filter(|a| places.contains(&a.place)) {
            for street in area.streets.clone() {
                let name = self.street_names.get(street).map_or(0, |n| n & !OUTSIDE);
                if let Some(seen) = codes.get_mut(&(self.alike(name), area.place)) {
                    seen.extend(self.street_codes.get(street));
                }
            }
        }
        codes
    }

    /// Where the town is that these areas' addresses are written with, for
    /// each whose town shares its name with another.
    fn within(&self, areas: impl Iterator<Item = u32>) -> BTreeMap<u32, u32> {
        let areas: BTreeMap<u32, u32> = areas
            .filter_map(|n| Some((n, self.areas.get(n as usize)?.place)))
            .filter(|(_, place)| self.unclear.contains(place))
            .collect();
        let places: BTreeSet<u32> = areas.values().copied().collect();
        let mut within = BTreeMap::new();
        for town in self.towns.iter().filter(|t| places.contains(&t.name)) {
            let own = self.town_areas.get(town.areas.clone()).unwrap_or_default();
            for (area, _) in areas.iter().filter(|(_, place)| **place == town.name) {
                // A town before a part of another town.
                let better = town.kind != Kind::Suburb || !within.contains_key(area);
                if better && own.binary_search(area).is_ok() {
                    within.insert(*area, town.within);
                }
            }
        }
        within
    }

    fn other_of(&self, street: usize) -> u32 {
        self.others
            .binary_search_by_key(&street, |(street, _)| *street as usize)
            .ok()
            .and_then(|n| self.others.get(n))
            .map_or(0, |(_, name)| *name)
    }
}

fn paged<K, T>(found: &[K], page: Page, row: impl Fn(&K) -> Option<T>) -> Found<T> {
    Found {
        rows: found
            .iter()
            .skip(page.skip)
            .take(page.rows.min(MOST_ROWS))
            .filter_map(row)
            .collect(),
        total: found.len(),
    }
}

/// A door number as people write it: `12`, `12 A`.
fn written(digits: u32, suffix: &str) -> String {
    match suffix.is_empty() {
        true => digits.to_string(),
        false => format!("{digits} {suffix}"),
    }
}

/// A street's name as it is told from others: as it is written, or as its
/// words are read.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Alike {
    Written(u32),
    Read(String),
}

/// The numbers and letters of a door, each apart: "12-a" is 12 and a, and
/// "2-4" is 2 and 4, never 24.
fn groups(door: &str) -> Vec<String> {
    let mut groups: Vec<String> = Vec::new();
    let mut last = None;
    for c in fold(door).chars() {
        let kind = (c != ' ').then(|| c.is_numeric());
        match groups.last_mut().filter(|_| kind == last) {
            Some(group) if kind.is_some() => group.push(c),
            _ if kind.is_some() => groups.push(c.into()),
            _ => {}
        }
        last = kind;
    }
    groups
}

/// Whether a door begins with what is typed: all of it but the end is there
/// as it is.
fn begins(door: &[String], typed: &[String]) -> bool {
    let Some((last, whole)) = typed.split_last() else {
        return true;
    };
    door.starts_with(whole)
        && door
            .get(whole.len())
            .is_some_and(|own| own.starts_with(last))
}

/// A postcode as it is compared, however its parts are set apart.
fn squeezed(text: &str) -> String {
    fold(text).replace(' ', "")
}

/// What is there more than once.
fn repeated<T: Ord + Copy>(all: impl Iterator<Item = T>) -> BTreeSet<T> {
    let mut seen = BTreeSet::new();
    all.filter(|one| !seen.insert(*one)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::details::STREETS_READ;
    use crate::{write, Draft, DraftArea, DraftDoor, DraftPostcode, DraftStreet};

    const STREETS: usize = 300;

    /// One area whose streets all have one name, and door 1.
    fn of_one_name() -> Pack {
        let street = |n: usize| DraftStreet {
            name: "Rua A".into(),
            code: n.to_string(),
            postcodes: vec![DraftPostcode {
                code: 1,
                doors: vec![DraftDoor {
                    number: 1,
                    suffix: String::new(),
                }],
            }],
            ..DraftStreet::default()
        };
        let draft = Draft {
            info: Info {
                country: "XX".into(),
                version: "2026-10".into(),
                credit: "Example Survey".into(),
                ..Info::default()
            },
            postcodes: "000".into(),
            areas: vec![DraftArea {
                name: "A".into(),
                place: "T".into(),
                streets: (0..STREETS).map(street).collect(),
                ..DraftArea::default()
            }],
            ..Draft::default()
        };
        Pack::read(&write(&draft).expect("written")).expect("read")
    }

    /// A list where one area has the same name many times is read twice
    /// for a question, not once for each street of the name. The streets read
    /// are counted, since a clock says how busy the machine is.
    #[test]
    fn many_streets_of_one_name_are_read_once() {
        let pack = of_one_name();
        let page = Page::first(MOST_ROWS);
        let last = StreetId(STREETS as u32 - 1);
        let read = |ask: &dyn Fn() -> usize| {
            STREETS_READ.with(|read| read.set(0));
            assert_eq!(ask(), 1);
            STREETS_READ.with(std::cell::Cell::get)
        };
        let doors = read(&|| pack.doors(last, "", page).expect("doors").total);
        let of = PostcodesOf::Door(last, "1");
        let codes = read(&|| pack.postcodes(of, "", page).expect("codes").total);
        // Once on the way to the street itself, and once for all of its name.
        assert_eq!((doors, codes), (2 * STREETS, 2 * STREETS));
    }
}
