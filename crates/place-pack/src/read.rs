//! Reading a pack, and the three questions the steps ask.

use crate::format::{AREA, COUNTS, INFO, MAGIC, OUTSIDE, TOWN};
use crate::text::{fold, is_shown, Fit, Wanted};
use crate::{MOST_BYTES, MOST_NAME, MOST_ROWS, MOST_TEXT};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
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
    /// Who the places come from, in a few words.
    pub credit: String,
    /// The statements the source asks for, one a line.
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Street<'a> {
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
        if rest.take(MAGIC.len()).ok() != Some(MAGIC.as_slice()) {
            return Err(PackError::NotAPack);
        }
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
        };
        pack.common = repeated(pack.towns.iter().map(|town| town.name));
        pack.twins = repeated(pack.towns.iter().map(|town| (town.name, town.within)));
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

    fn wanted(text: &str) -> Result<Wanted, PackError> {
        if text.chars().count() > MOST_TEXT {
            return Err(PackError::TextTooLong);
        }
        Ok(Wanted::new(text))
    }

    /// The towns `text` names, best first: those whose name starts with it
    /// and any larger one that has its words; then the others with its words
    /// in their name or in where they are; then those it begins. Within
    /// each, the ones with the most streets first. Nothing typed finds
    /// nothing.
    pub fn towns(&self, text: &str, page: Page) -> Result<Found<Town<'_>>, PackError> {
        let wanted = Self::wanted(text)?;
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
            let (fit, around) = match own {
                Some(Fit::Starts | Fit::Words) => (own, false),
                _ if wanted.words(&fold(self.text(town.within))) => (Some(Fit::Words), true),
                _ => (own, false),
            };
            if let Some(fit) = fit {
                if fit == Fit::Starts {
                    largest = largest.max(town.streets);
                }
                found.push((fit, std::cmp::Reverse(town.streets), n, around));
            }
        }
        for (fit, streets, _, around) in &mut found {
            if *fit == Fit::Words && !*around && streets.0 > largest {
                *fit = Fit::Starts;
            }
        }
        found.sort_unstable();
        Ok(paged(&found, page, |(_, _, n, around)| {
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
        let wanted = Self::wanted(text)?;
        // Areas are stored by name, so their numbers are in order.
        let found: Vec<u32> = self
            .areas_of(town)?
            .iter()
            .copied()
            .filter(|n| {
                wanted.is_empty()
                    || self.areas.get(*n as usize).is_some_and(|area| {
                        [area.name, area.other]
                            .into_iter()
                            .any(|name| wanted.fit(&fold(self.text(name))).is_some())
                    })
            })
            .collect();
        let name = |n: &u32| self.areas.get(*n as usize).map(|area| area.name);
        let same = repeated(found.iter().filter_map(name));
        Ok(paged(&found, page, |n| {
            let area = self.areas.get(*n as usize)?;
            Some(Area {
                id: AreaId(*n),
                name: self.text(area.name),
                other_name: self.text(area.other),
                code: self.text(area.code),
                place: self.text(area.place),
                streets: area.streets.len(),
                same_name: same.contains(&area.name),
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
        let wanted = Self::wanted(text)?;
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
            let copies = copies.get(&(*name, area.place));
            let of_code = |code: u16| {
                let copies = copies.into_iter().flatten();
                copies.filter(|other| **other == code).count()
            };
            Some(Street {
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
    fn copies(&self, streets: &[(u32, u32)]) -> BTreeMap<(u32, u32), Vec<u16>> {
        let place = |area: u32| self.areas.get(area as usize).map_or(0, |area| area.place);
        let mut codes: BTreeMap<(u32, u32), Vec<u16>> = streets
            .iter()
            .map(|(name, area)| ((*name, place(*area)), Vec::new()))
            .collect();
        let places: BTreeSet<u32> = codes.keys().map(|(_, place)| *place).collect();
        for area in self.areas.iter().filter(|a| places.contains(&a.place)) {
            for street in area.streets.clone() {
                let name = self.street_names.get(street).map_or(0, |n| n & !OUTSIDE);
                if let Some(seen) = codes.get_mut(&(name, area.place)) {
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
            .filter(|(_, place)| self.common.contains(place))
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

/// What is there more than once.
fn repeated<T: Ord + Copy>(all: impl Iterator<Item = T>) -> BTreeSet<T> {
    let mut seen = BTreeSet::new();
    all.filter(|one| !seen.insert(*one)).collect()
}
