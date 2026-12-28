//! Builds the place pack for Portugal (ADR 0046 §4.5).
//!
//! The addresses are the statistics office's (INE, Base Nacional de
//! Moradas), as its own files ([`inspire`]) or as a volunteer's copy of them
//! ([`source::read_copy`]). They name no municipality or parish, so each
//! address goes to the parish it stands in, by the official limits (DGT,
//! Carta Administrativa Oficial de Portugal; [`limits`]).
//!
//! - A **town** is a municipality; each of its areas is one too, so that it
//!   is found by its own name.
//! - An **area** is a parish. The merged ones of 2013 are split into the old
//!   ones where the source's own localities tell them apart.
//! - A **street** is one name in one area, with every door number and
//!   postcode the source has there. [`names`] says how names are read, and
//!   which are left out because they may say whose home an address is.
//!
//! The same addresses give the same bytes, in whatever order they come.

#![forbid(unsafe_code)]

mod areas;
pub mod compare;
mod csv;
mod facts;
pub mod inspire;
pub mod limits;
mod names;
pub mod plane;
pub mod source;
mod streets;

use areas::Areas;
use limits::Limits;
use place_pack::{Draft, DraftArea, DraftTown, Info, Kind};
use source::{Address, SourceError};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum BuildError {
    #[error(transparent)]
    Source(#[from] SourceError),
    #[error("the release must be a year and a month, such as 2026-10: {0:?}")]
    Release(String),
    #[error("no address of the source is in a parish of the limits")]
    Empty,
    #[error("the source has more different texts than are counted")]
    TooMany,
}

/// What was made, and what was left out. Only counts: an address may be
/// somebody's home.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Report {
    pub addresses: usize,
    /// Without a postcode of seven digits.
    pub no_postcode: usize,
    /// In none of the parishes.
    pub no_parish: usize,
    /// At a point where the source puts what it could not place.
    pub not_placed: usize,
    /// Naming another municipality than the one they stand in: no address
    /// is given a town that its source does not say.
    pub other_town: usize,
    pub towns: usize,
    pub areas: usize,
    pub merged_split: usize,
    pub merged_whole: usize,
    /// Addresses that the source has no street for.
    pub no_street: usize,
    /// Names that say no kind of way, mostly houses', and their addresses.
    pub names_without_kind: usize,
    pub addresses_without_kind: usize,
    /// Names that may be a person's, or say that there is none.
    pub names_hidden: usize,
    pub addresses_hidden: usize,
    /// Names with a letter that the source has lost.
    pub names_broken: usize,
    /// Different ways of writing a street of its area.
    pub names_written: usize,
    pub streets: usize,
    /// Door numbers by street and postcode.
    pub doors: usize,
    /// Addresses whose door number is no number ("LOTE 3", "KM 4,2").
    pub other_doors: usize,
}

/// Texts by number: the source says the same few again and again.
#[derive(Default)]
pub(crate) struct Texts {
    numbers: HashMap<String, u32>,
    texts: Vec<String>,
}

impl Texts {
    pub(crate) fn number(&mut self, text: &str) -> Option<u32> {
        if let Some(n) = self.numbers.get(text) {
            return Some(*n);
        }
        let n = u32::try_from(self.texts.len()).ok()?;
        self.numbers.insert(text.to_owned(), n);
        self.texts.push(text.to_owned());
        Some(n)
    }

    pub(crate) fn text(&self, n: u32) -> &str {
        self.texts.get(n as usize).map_or("", String::as_str)
    }

    pub(crate) fn all(&self) -> &[String] {
        &self.texts
    }
}

/// One address, as much of it as is used.
pub(crate) struct Row {
    street: u32,
    house: u32,
    locality: u32,
    postcode: u32,
    /// Its parish in the limits.
    parish: u32,
    /// Where it stands there, in tenths of a metre.
    spot: (i32, i32),
}

/// The source puts an address it cannot place at one of a few points, with
/// others from all over the country. So many addresses of so many localities
/// at one spot are none of them there.
const MOST_AT_A_SPOT: usize = 20;
const MOST_LOCALITIES_AT_A_SPOT: usize = 8;

/// Leaves out what the source did not place, and says how many.
fn drop_unplaced(rows: &mut Vec<Row>) -> usize {
    let mut spots: HashMap<(i32, i32), usize> = HashMap::new();
    for row in rows.iter() {
        *spots.entry(row.spot).or_default() += 1;
    }
    spots.retain(|_, rows| *rows >= MOST_AT_A_SPOT);
    let mut localities: HashMap<(i32, i32), BTreeSet<u32>> = HashMap::new();
    for row in rows.iter().filter(|row| spots.contains_key(&row.spot)) {
        localities.entry(row.spot).or_default().insert(row.locality);
    }
    localities.retain(|_, own| own.len() >= MOST_LOCALITIES_AT_A_SPOT);
    let before = rows.len();
    rows.retain(|row| !localities.contains_key(&row.spot));
    before - rows.len()
}

/// Takes the addresses one by one, then makes the pack's draft.
pub struct Builder<'a> {
    limits: &'a Limits,
    release: String,
    texts: Texts,
    rows: Vec<Row>,
    report: Report,
    too_many: bool,
}

impl<'a> Builder<'a> {
    pub fn new(limits: &'a Limits, release: &str) -> Result<Self, BuildError> {
        let good = release.split_once('-').is_some_and(|(year, month)| {
            let digits = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
            year.len() == 4
                && digits(year)
                && month.len() == 2
                && digits(month)
                && ("01"..="12").contains(&month)
        });
        if !good {
            return Err(BuildError::Release(release.to_owned()));
        }
        Ok(Self {
            limits,
            release: release.to_owned(),
            texts: Texts::default(),
            rows: Vec::new(),
            report: Report::default(),
            too_many: false,
        })
    }

    pub fn add(&mut self, address: Address) {
        self.report.addresses += 1;
        let Some(postcode) = address.postcode else {
            self.report.no_postcode += 1;
            return;
        };
        let place = address.point.and_then(|point| {
            let parish = u32::try_from(self.limits.parish(point)?).ok()?;
            // No parish is near the end of what this holds.
            let tenths = |metres: f64| (metres * 10.0).round() as i32;
            Some((parish, (tenths(point.x), tenths(point.y))))
        });
        let Some((parish, spot)) = place else {
            self.report.no_parish += 1;
            return;
        };
        let texts = [&address.street, &address.house, &address.locality];
        let [Some(street), Some(house), Some(locality)] =
            texts.map(|text| self.texts.number(text.trim()))
        else {
            self.too_many = true;
            return;
        };
        self.rows.push(Row {
            street,
            house,
            locality,
            postcode,
            parish,
            spot,
        });
    }

    pub fn finish(mut self) -> Result<(Draft, Report), BuildError> {
        if self.too_many {
            return Err(BuildError::TooMany);
        }
        self.report.not_placed = drop_unplaced(&mut self.rows);
        if self.rows.is_empty() {
            return Err(BuildError::Empty);
        }
        let parishes = &self.limits.parishes;
        let mut elsewhere = areas::elsewhere(parishes, &self.rows, &self.texts).into_iter();
        let before = self.rows.len();
        self.rows.retain(|_| !elsewhere.next().unwrap_or_default());
        self.report.other_town = before - self.rows.len();
        let areas = Areas::of(parishes, &self.rows, &self.texts, &mut self.report);
        let made = streets::of(&areas, parishes, &self.rows, &self.texts, &mut self.report);
        let (towns, areas) = draft(&areas, made, self.limits);
        self.report.towns = towns.len() - areas.len();
        self.report.areas = areas.len();
        let draft = Draft {
            areas_are: place_pack::AreaKind::Parish,
            info: Info {
                country: "PT".into(),
                version: self.release,
                credit: facts::CREDIT.into(),
                notice: facts::NOTICE.into(),
                licence: facts::LICENCE.into(),
                left_out: String::new(),
            },
            towns,
            areas,
            postcodes: facts::POSTCODE.into(),
            words: facts::WORDS
                .map(|(word, read_as)| (word.into(), read_as.into()))
                .into(),
        };
        Ok((draft, self.report))
    }
}

/// The municipalities, with their areas; and each area as a part of one.
fn draft(
    areas: &Areas,
    made: Vec<streets::Made>,
    limits: &Limits,
) -> (Vec<DraftTown>, Vec<DraftArea>) {
    let mut drafts = Vec::new();
    let mut municipalities: BTreeMap<&str, (usize, Vec<usize>)> = BTreeMap::new();
    let mut parts = Vec::new();
    for (area, made) in areas.list.iter().zip(made) {
        let Some(parish) = limits.parishes.get(area.parish) else {
            continue;
        };
        if made.is_empty() {
            continue;
        }
        let at = drafts.len();
        let own = municipalities
            .entry(parish.municipality_code())
            .or_insert_with(|| (area.parish, Vec::new()));
        own.1.push(at);
        parts.push(DraftTown {
            name: area.name.clone(),
            other_name: String::new(),
            within: parish.municipality.clone(),
            code: made.code.clone(),
            kind: Kind::Suburb,
            areas: vec![at],
        });
        drafts.push(DraftArea {
            name: area.name.clone(),
            code: made.code,
            place: parish.municipality.clone(),
            streets: made.streets,
            official_name: match parish.name == area.name {
                true => String::new(),
                false => parish.name.clone(),
            },
            known_as: area.known_as.clone(),
            postcodes: made.alone.into_iter().collect(),
            ..DraftArea::default()
        });
    }
    let whole = municipalities.into_values().filter_map(|(parish, areas)| {
        let parish = limits.parishes.get(parish)?;
        let same = parish.district == parish.municipality;
        Some(DraftTown {
            name: parish.municipality.clone(),
            other_name: String::new(),
            within: match same {
                true => String::new(),
                false => parish.district.clone(),
            },
            code: String::new(),
            kind: Kind::District,
            areas,
        })
    });
    let towns = whole.chain(parts).collect();
    (towns, drafts)
}
