//! Makes the place pack of Great Britain from OS Open Names (ADR 0046 §4.5).
//!
//! The source lists places and roads, each with a point. Its roads name the
//! town they are in and never the suburb, so this program decides:
//!
//! - **Towns** are every city, town, village and hamlet, and the
//!   metropolitan and London boroughs, since people say "Stockport" for the
//!   borough. A borough and its own town are one ("Stockport"), and London
//!   is all of its boroughs. A city whose council has its name also has the
//!   settlements that have grown into it ("Clifton" in Nottingham). Suburbs are
//!   listed as well, so that "Brixton" is not only a village in Devon.
//! - **Areas** are the source's places. A suburb belongs to the town that
//!   most of the roads around it name.
//! - **Streets** go to the nearest area of their town by distance between
//!   points, in their own borough where there is one. Where the town has no
//!   place in that borough, the street goes to the nearest area there and
//!   keeps its own town, for its address. One that names no town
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
    /// Roads whose own town has no place in their borough. They are in the
    /// nearest area there, under their own town's name.
    pub roads_elsewhere: usize,
    /// Roads with neither a town nor a place in their district, left out.
    pub roads_dropped: usize,
    /// Suburbs with no road around that names a town, left on their own.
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
    pub const LANGUAGE: usize = 3;
    pub const OTHER_NAME: usize = 4;
    pub const OTHER_LANGUAGE: usize = 5;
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

/// Metres east and north on the national grid.
type Point = (i64, i64);

struct Place {
    id: String,
    name: String,
    other_name: String,
    /// `None` for a suburb, which is an area and never a town.
    kind: Option<Kind>,
    point: Point,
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
    point: Point,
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
    let draft = Draft {
        info,
        towns,
        areas,
        ..Draft::default()
    };
    Ok((draft, report))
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
        // The app's words are in English, or in a language with no names of
        // its own here, so the English name is the first where there is one.
        let english = |language: &str| language == "eng";
        let languages = (own(column::LANGUAGE), own(column::OTHER_LANGUAGE));
        let (name, other_name) =
            if english(&languages.1) && !english(&languages.0) && !other_name.is_empty() {
                (other_name, name)
            } else {
                (name, other_name)
            };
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
    // A settlement that has grown into another one and that no road names,
    // such as Leith, is a suburb in all but its label.
    let named: BTreeSet<&str> = roads.iter().map(|road| road.place.as_str()).collect();
    for place in &mut places {
        if place.kind == Some(Kind::Other) && !named.contains(place.id.as_str()) {
            place.kind = None;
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

fn apart(a: Point, b: Point) -> i64 {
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
    let square = |point: Point| (point.0.div_euclid(1000), point.1.div_euclid(1000));
    let mut squares: BTreeMap<Point, Vec<(Point, usize)>> = BTreeMap::new();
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

/// The streets of a place, by the town their address is written with, as a
/// position in the places.
type Streets = BTreeMap<usize, Vec<DraftStreet>>;

/// The streets of each place.
fn streets(
    places: &[Place],
    parents: &[usize],
    roads: &[Road],
    report: &mut Report,
) -> Vec<Streets> {
    let named: BTreeMap<&str, usize> = places
        .iter()
        .enumerate()
        .map(|(n, place)| (place.id.as_str(), n))
        .collect();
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
    let mut streets = vec![Streets::new(); places.len()];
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
        let own = own.or(nearby).or_else(|| by_town.get(town));
        let nearest = own.and_then(|near| {
            near.iter()
                .filter_map(|n| Some((apart(places.get(*n)?.point, road.point), *n)))
                .min()
        });
        let Some((n, area)) = nearest.and_then(|(_, n)| Some((n, streets.get_mut(n)?))) else {
            report.roads_dropped += 1;
            continue;
        };
        let parent = parents.get(n).copied().unwrap_or(n);
        // The town the road names is its address's, wherever the area is.
        let written = named.get(town).copied().unwrap_or(parent);
        area.entry(written).or_default().push(DraftStreet {
            name: road.name.clone(),
            other_name: other(&road.name, &road.other_name),
            code: road.code.clone(),
            outside: town.is_empty(),
            ..DraftStreet::default()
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

/// A council's English name: the source writes the Welsh one before it,
/// "Sir Benfro - Pembrokeshire".
fn in_english(council: &str) -> &str {
    council
        .split_once(" - ")
        .map_or(council, |(_, english)| english)
}

/// Whether the place's council, in either language, has its name.
fn named_after(place: &Place) -> bool {
    let name = facts::plain(&place.name);
    let mut councils = place.county.split(" - ").chain([place.district.as_str()]);
    councils.any(|council| facts::plain(council) == name)
}

/// Where a place is, in words: its borough and county, its county, or the
/// region where its county only says its own name again.
fn within(place: &Place) -> String {
    let county = in_english(&place.county);
    let name = facts::plain(&place.name);
    if capital(place) {
        county.to_owned()
    } else if place.borough {
        format!("{}, {county}", place.district)
    } else if facts::plain(county) == name {
        place.region.clone()
    } else {
        county.to_owned()
    }
}

fn towns(
    places: &[Place],
    parents: &[usize],
    streets: Vec<Streets>,
    report: &mut Report,
) -> (Vec<DraftTown>, Vec<DraftArea>) {
    let mut areas = Vec::new();
    // What each town is made of, by where its own place is in `places`, and
    // each borough by its county and name.
    let mut own: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut boroughs: BTreeMap<(&str, &str), Vec<usize>> = BTreeMap::new();
    let mut whole_capital: Vec<usize> = Vec::new();
    let mut alone: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (n, ((place, parent), streets)) in places.iter().zip(parents).zip(streets).enumerate() {
        if streets.is_empty() {
            report.areas_empty += usize::from(!capital(place));
            continue;
        }
        for (written, streets) in streets {
            let at = areas.len();
            own.entry(*parent).or_default().push(at);
            if written != *parent {
                own.entry(written).or_default().push(at);
            }
            alone.entry(n).or_default().push(at);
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
                place: places.get(written).unwrap_or(place).name.clone(),
                streets,
                ..DraftArea::default()
            });
            report.areas += 1;
        }
    }

    let mut towns = Vec::new();
    // The place a borough is named after is the borough.
    let mut taken = BTreeSet::new();
    for ((county, district), mut areas) in boroughs {
        let same = places.iter().enumerate().find(|(_, place)| {
            place.kind.is_some()
                && (place.county.as_str(), place.district.as_str()) == (county, district)
                && facts::plain(&place.name) == facts::plain(district)
        });
        let kind = match same.and_then(|(_, place)| place.kind) {
            Some(kind @ (Kind::City | Kind::Town)) => kind,
            _ => Kind::District,
        };
        if let Some((n, _)) = same {
            taken.insert(n);
            // With the areas of other boroughs that have roads of its town.
            areas.extend(own.get(&n).into_iter().flatten());
        }
        towns.push(DraftTown {
            name: same.map_or(district, |(_, place)| &place.name).to_owned(),
            other_name: String::new(),
            within: county.to_owned(),
            code: String::new(),
            kind,
            areas,
        });
    }
    // The settlements the source calls "other" are the ones that a larger
    // town has grown around, by council.
    let mut grown: BTreeMap<(&str, &str), Vec<usize>> = BTreeMap::new();
    for (n, areas) in &own {
        if let Some(place) = places.get(*n).filter(|p| p.kind == Some(Kind::Other)) {
            let key = (place.county.as_str(), place.district.as_str());
            grown.entry(key).or_default().extend(areas);
        }
    }
    let mut rest = Vec::new();
    for (n, place) in places.iter().enumerate() {
        let mut areas = if capital(place) {
            let edge = own.get(&n).into_iter().flatten();
            whole_capital.iter().chain(edge).copied().collect()
        } else if taken.contains(&n) {
            continue;
        } else if place.kind.is_none() {
            alone.get(&n).cloned().unwrap_or_default()
        } else {
            own.get(&n).cloned().unwrap_or_default()
        };
        if matches!(place.kind, Some(Kind::City | Kind::Town)) && named_after(place) {
            let key = (place.county.as_str(), place.district.as_str());
            areas.extend(grown.get(&key).into_iter().flatten());
        }
        if areas.is_empty() {
            continue;
        }
        let within = match parents.get(n).and_then(|parent| places.get(*parent)) {
            Some(town) if place.kind.is_none() && !place.borough && town.id != place.id => {
                format!("{}, {}", town.name, within(town))
            }
            _ => within(place),
        };
        rest.push((place, within, areas));
    }
    // Two of one name in one county are told apart by their district.
    let mut seen: BTreeMap<(&str, String), usize> = BTreeMap::new();
    for (place, within, _) in &rest {
        *seen.entry((&place.name, within.clone())).or_default() += 1;
    }
    for (place, within, areas) in rest {
        let twice = seen
            .get(&(place.name.as_str(), within.clone()))
            .is_some_and(|n| *n > 1);
        towns.push(DraftTown {
            name: place.name.clone(),
            other_name: other(&place.name, &place.other_name),
            within: if twice && !place.borough && !place.district.is_empty() {
                format!("{}, {within}", place.district)
            } else {
                within
            },
            code: place.code.clone(),
            kind: place.kind.unwrap_or(Kind::Suburb),
            areas,
        });
    }
    report.towns = towns.len();
    (towns, areas)
}
