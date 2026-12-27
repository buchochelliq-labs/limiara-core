//! Makes the place pack of Great Britain from OS Open Names (ADR 0046 §4.5).
//!
//! The source lists places and roads, each with a point. Its roads name the
//! town they are in and never the suburb, so this program decides:
//!
//! - **Towns** are every city, town, village and hamlet, and the
//!   metropolitan and London boroughs, since people say "Stockport" for the
//!   borough. A borough and its own town are one ("Stockport"), and London
//!   is all of its boroughs.
//! - **Areas** are the source's places. A suburb belongs to the town that
//!   most of the roads around it name.
//! - **Streets** go to the nearest area of their town by distance between
//!   points, in their own borough where there is one. One that names no town
//!   goes to the nearest place of its district and is marked as outside.
//!   So the edges of an area are not exact, and a town's own list is.
//!
//! Nothing here reads a clock, a random number or a hash map's order: the
//! same source gives the same bytes.

#![forbid(unsafe_code)]

mod csv;
mod facts;

use place_pack::{Draft, DraftArea, DraftStreet, DraftTown, Info, Kind, WriteError};
use std::collections::{BTreeMap, BTreeSet};
use std::io::BufRead;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum BuildError {
    #[error("the source could not be read: {0}")]
    Read(#[from] std::io::Error),
    #[error("line {0} is not a row of OS Open Names")]
    Row(u64),
    #[error("line {line} has a metropolitan borough with no known county: {borough}")]
    Borough { line: u64, borough: String },
    #[error("the release must be written as year and month, such as 2026-10")]
    Release,
    #[error("the source has no places or no roads")]
    Empty,
    #[error(transparent)]
    Write(#[from] WriteError),
}

/// What was made, and what could not be placed well.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub places: usize,
    pub roads: usize,
    /// Roads that name no town.
    pub roads_outside: usize,
    /// Roads whose own town has no place in their borough.
    pub roads_elsewhere: usize,
    /// Roads in a district without any place, left out.
    pub roads_dropped: usize,
    /// Suburbs with no road near that names a town, left on their own.
    pub suburbs_alone: usize,
    /// Places no road is nearest to, left out.
    pub areas_empty: usize,
    pub towns: usize,
    pub areas: usize,
}

/// The columns used, of the 34 in the source's header.
mod column {
    pub const ALL: usize = 34;
    pub const ID: usize = 1;
    pub const NAME: usize = 2;
    pub const OTHER_NAME: usize = 4;
    pub const TYPE: usize = 6;
    pub const LOCAL_TYPE: usize = 7;
    pub const X: usize = 8;
    pub const Y: usize = 9;
    pub const CODE: usize = 16;
    pub const PLACE: usize = 19;
    pub const DISTRICT: usize = 21;
    pub const DISTRICT_TYPE: usize = 23;
    pub const COUNTY: usize = 24;
    pub const REGION: usize = 27;
}

/// How many of the roads around a suburb say which town it is in.
const ROADS_AROUND: usize = 9;
/// How far around a suburb roads are looked for, in squares of a kilometre.
const SQUARES_AROUND: i64 = 3;
/// The town that is all of its boroughs.
const CAPITAL: &str = "London";
const CAPITAL_REGION: &str = "Greater London";

struct Place {
    id: String,
    name: String,
    other_name: String,
    /// `None` for a suburb, which is an area and never a town.
    kind: Option<Kind>,
    point: (i64, i64),
    code: String,
    district: String,
    county: String,
    region: String,
    /// A borough that is a town of its own.
    borough: bool,
}

struct Road {
    id: String,
    name: String,
    other_name: String,
    point: (i64, i64),
    code: String,
    /// The id of the town it names, or empty.
    place: String,
    district: String,
    county: String,
    borough: bool,
}

/// The pack's contents, from the source's data files one after the other.
pub fn build(source: impl BufRead, release: &str) -> Result<(Draft, Report), BuildError> {
    let year = release
        .split_once('-')
        .filter(|(year, month)| {
            let digits = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
            year.len() == 4 && month.len() == 2 && digits(year) && digits(month)
        })
        .map(|(year, _)| year)
        .ok_or(BuildError::Release)?;
    let (places, roads) = read(source)?;
    if places.is_empty() || roads.is_empty() {
        return Err(BuildError::Empty);
    }
    let mut report = Report {
        places: places.len(),
        roads: roads.len(),
        ..Report::default()
    };
    let parents = parents(&places, &roads, &mut report);
    let streets = streets(&places, &parents, &roads, &mut report);
    let (towns, areas) = towns(&places, &parents, streets, &mut report);
    let info = Info {
        country: "GB".into(),
        version: release.into(),
        credit: facts::CREDIT.into(),
        notice: facts::notice(year),
        licence: facts::LICENCE.into(),
        left_out: facts::LEFT_OUT.into(),
    };
    Ok((Draft { info, towns, areas }, report))
}

fn read(source: impl BufRead) -> Result<(Vec<Place>, Vec<Road>), BuildError> {
    let (mut places, mut roads) = (Vec::new(), Vec::new());
    for (n, line) in source.lines().enumerate() {
        let n = n as u64 + 1;
        let line = line?;
        // Each data file starts with a byte order mark.
        let line = line.trim_start_matches('\u{feff}').trim_end_matches('\r');
        let mut row = csv::values(line)
            .filter(|row| row.len() == column::ALL)
            .ok_or(BuildError::Row(n))?;
        let mut own = |at: usize| row.get_mut(at).map(std::mem::take).unwrap_or_default();
        let (kind, local) = (own(column::TYPE), own(column::LOCAL_TYPE));
        let road = matches!(local.as_str(), "Named Road" | "Section Of Named Road");
        if kind != "populatedPlace" && !road {
            continue;
        }
        let point = (own(column::X), own(column::Y));
        // Whole metres.
        let (Ok(x), Ok(y)) = (point.0.parse::<i32>(), point.1.parse::<i32>()) else {
            return Err(BuildError::Row(n));
        };
        let point = (i64::from(x), i64::from(y));
        let district_type = own(column::DISTRICT_TYPE);
        let metropolitan = last(&district_type) == "MetropolitanDistrict";
        let borough = metropolitan || last(&district_type) == "LondonBorough";
        let district = own(column::DISTRICT);
        let mut county = own(column::COUNTY);
        if metropolitan {
            county = facts::metropolitan_county(&district)
                .ok_or_else(|| BuildError::Borough {
                    line: n,
                    borough: district.clone(),
                })?
                .to_owned();
        }
        let (id, name, code) = (own(column::ID), own(column::NAME), own(column::CODE));
        let (id, other_name) = (last(&id).to_owned(), own(column::OTHER_NAME));
        if id.is_empty() || name.is_empty() {
            return Err(BuildError::Row(n));
        }
        if road {
            roads.push(Road {
                id,
                name,
                other_name,
                point,
                code,
                place: last(&own(column::PLACE)).to_owned(),
                district,
                county,
                borough,
            });
        } else {
            places.push(Place {
                id,
                name,
                other_name,
                kind: match local.as_str() {
                    "City" => Some(Kind::City),
                    "Town" => Some(Kind::Town),
                    "Village" => Some(Kind::Village),
                    "Hamlet" => Some(Kind::Hamlet),
                    "Suburban Area" => None,
                    _ => Some(Kind::Other),
                },
                point,
                code,
                district,
                county,
                region: own(column::REGION),
                borough,
            });
        }
    }
    places.sort_by(|a, b| a.id.cmp(&b.id));
    roads.sort_by(|a, b| a.id.cmp(&b.id));
    Ok((places, roads))
}

/// What follows the last `/` or `#` of an address on the web.
fn last(uri: &str) -> &str {
    uri.rsplit(['/', '#']).next().unwrap_or_default()
}

fn apart(a: (i64, i64), b: (i64, i64)) -> i64 {
    (a.0 - b.0).pow(2) + (a.1 - b.1).pow(2)
}

/// The town each place belongs to, as a position in `places`: a suburb's is
/// the one most of the nearest roads name, and any other place is its own.
fn parents(places: &[Place], roads: &[Road], report: &mut Report) -> Vec<usize> {
    let towns: BTreeMap<&str, usize> = places
        .iter()
        .enumerate()
        .filter(|(_, place)| place.kind.is_some())
        .map(|(n, place)| (place.id.as_str(), n))
        .collect();
    let square = |point: (i64, i64)| (point.0.div_euclid(1000), point.1.div_euclid(1000));
    let mut squares: BTreeMap<(i64, i64), Vec<((i64, i64), usize)>> = BTreeMap::new();
    for road in roads {
        if let Some(town) = towns.get(road.place.as_str()) {
            let own = squares.entry(square(road.point)).or_default();
            own.push((road.point, *town));
        }
    }
    let mut parents = Vec::with_capacity(places.len());
    for (n, place) in places.iter().enumerate() {
        if place.kind.is_some() {
            parents.push(n);
            continue;
        }
        let (x, y) = square(place.point);
        let mut near: Vec<(i64, usize)> = (x - SQUARES_AROUND..=x + SQUARES_AROUND)
            .flat_map(|x| (y - SQUARES_AROUND..=y + SQUARES_AROUND).map(move |y| (x, y)))
            .filter_map(|square| squares.get(&square))
            .flatten()
            .map(|(point, town)| (apart(place.point, *point), *town))
            .collect();
        near.sort_unstable();
        let mut votes: BTreeMap<usize, usize> = BTreeMap::new();
        for (_, town) in near.iter().take(ROADS_AROUND) {
            *votes.entry(*town).or_default() += 1;
        }
        // The most votes, and of equals the nearest.
        let first = |town: usize| near.iter().position(|(_, own)| *own == town);
        let town = votes
            .iter()
            .max_by_key(|(town, votes)| (**votes, std::cmp::Reverse(first(**town))))
            .map(|(town, _)| *town);
        if town.is_none() {
            report.suburbs_alone += 1;
        }
        parents.push(town.unwrap_or(n));
    }
    parents
}

/// The streets of each place.
fn streets(
    places: &[Place],
    parents: &[usize],
    roads: &[Road],
    report: &mut Report,
) -> Vec<Vec<DraftStreet>> {
    // The capital is not an area of itself: its streets go to its areas.
    let mut by_town: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    let mut by_district: BTreeMap<(&str, &str), Vec<usize>> = BTreeMap::new();
    let mut in_district: BTreeMap<(&str, &str, &str), Vec<usize>> = BTreeMap::new();
    for ((n, place), parent) in places.iter().enumerate().zip(parents) {
        if capital(place) {
            continue;
        }
        let town = places.get(*parent).map_or("", |town| town.id.as_str());
        let (county, district) = (place.county.as_str(), place.district.as_str());
        by_town.entry(town).or_default().push(n);
        by_district.entry((county, district)).or_default().push(n);
        let own = in_district.entry((county, district, town)).or_default();
        own.push(n);
    }
    let mut streets = vec![Vec::new(); places.len()];
    for road in roads {
        let (county, district) = (road.county.as_str(), road.district.as_str());
        let town = road.place.as_str();
        let nearby = by_district.get(&(county, district));
        let own = if town.is_empty() {
            report.roads_outside += 1;
            None
        } else if road.borough {
            in_district.get(&(county, district, town))
        } else {
            by_town.get(town)
        };
        if own.is_none() && !town.is_empty() {
            report.roads_elsewhere += 1;
        }
        let nearest = own.or(nearby).and_then(|near| {
            near.iter()
                .filter_map(|n| Some((apart(places.get(*n)?.point, road.point), *n)))
                .min()
        });
        let Some(area) = nearest.and_then(|(_, n)| streets.get_mut(n)) else {
            report.roads_dropped += 1;
            continue;
        };
        area.push(DraftStreet {
            name: road.name.clone(),
            other_name: other(&road.name, &road.other_name),
            code: road.code.clone(),
            outside: town.is_empty(),
        });
    }
    streets
}

fn capital(place: &Place) -> bool {
    place.kind == Some(Kind::City) && place.name == CAPITAL && place.county == CAPITAL_REGION
}

fn other(name: &str, other: &str) -> String {
    if name == other {
        String::new()
    } else {
        other.to_owned()
    }
}

/// A name the source writes in two languages, "Powys - Powys", once where
/// both are the same.
fn once(name: &str) -> &str {
    match name.split_once(" - ") {
        Some((one, two)) if one == two => one,
        _ => name,
    }
}

fn towns(
    places: &[Place],
    parents: &[usize],
    streets: Vec<Vec<DraftStreet>>,
    report: &mut Report,
) -> (Vec<DraftTown>, Vec<DraftArea>) {
    let mut areas = Vec::new();
    // What each town is made of, by where its own place is in `places`, and
    // each borough by its county and name.
    let mut own: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut boroughs: BTreeMap<(&str, &str), Vec<usize>> = BTreeMap::new();
    let mut whole_capital = Vec::new();
    for ((place, parent), streets) in places.iter().zip(parents).zip(streets) {
        if streets.is_empty() {
            report.areas_empty += usize::from(!capital(place));
            continue;
        }
        let at = areas.len();
        own.entry(*parent).or_default().push(at);
        if place.borough {
            let key = (place.county.as_str(), place.district.as_str());
            boroughs.entry(key).or_default().push(at);
        }
        if place.county == CAPITAL_REGION {
            whole_capital.push(at);
        }
        areas.push(DraftArea {
            name: place.name.clone(),
            other_name: other(&place.name, &place.other_name),
            code: place.code.clone(),
            place: places.get(*parent).unwrap_or(place).name.clone(),
            streets,
        });
        report.areas += 1;
    }

    let mut towns = Vec::new();
    // The place a borough is named after is the borough.
    let mut taken = BTreeSet::new();
    for ((county, district), own) in boroughs {
        let same = places.iter().enumerate().find(|(_, place)| {
            place.kind.is_some()
                && (place.county.as_str(), place.district.as_str()) == (county, district)
                && facts::plain(&place.name) == facts::plain(district)
        });
        let kind = match same.and_then(|(_, place)| place.kind) {
            Some(kind @ (Kind::City | Kind::Town)) => kind,
            _ => Kind::District,
        };
        taken.extend(same.map(|(n, _)| n));
        towns.push(DraftTown {
            name: same.map_or(district, |(_, place)| &place.name).to_owned(),
            other_name: String::new(),
            within: county.to_owned(),
            code: String::new(),
            kind,
            areas: own,
        });
    }
    for (n, place) in places.iter().enumerate() {
        let areas = if capital(place) {
            std::mem::take(&mut whole_capital)
        } else if taken.contains(&n) {
            continue;
        } else {
            own.remove(&n).unwrap_or_default()
        };
        if areas.is_empty() {
            continue;
        }
        let county = once(&place.county);
        let same = |county: &str| facts::plain(county) == facts::plain(&place.name);
        let within = if capital(place) {
            county.to_owned()
        } else if place.borough {
            format!("{}, {county}", place.district)
        } else if county.split(" - ").any(same) {
            place.region.clone()
        } else {
            county.to_owned()
        };
        towns.push(DraftTown {
            name: place.name.clone(),
            other_name: other(&place.name, &place.other_name),
            within,
            code: place.code.clone(),
            kind: place.kind.unwrap_or(Kind::Other),
            areas,
        });
    }
    report.towns = towns.len();
    (towns, areas)
}
