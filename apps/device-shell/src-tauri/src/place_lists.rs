//! Places picked from a list, step by step, for [`crate::address`] (ADR
//! 0046 §4.5): a town, its area, its street, and where the list has them its
//! numbers and their postcodes.
//!
//! - `GET /api/device/address-lookup/list?step=&under=&text=&skip=` answers
//!   a page of the rows of a step, under a row picked before, that fit the
//!   text.
//!
//! A source is one that implements [`PlaceList`], and [`Lists::of`] is the
//! only place that chooses one, by country. Nothing else in the shell, and
//! nothing in the page, names a source or a country: they follow the steps,
//! the rows and the words the source gives. No source for a country means
//! no steps there, and the address box works without them.
//!
//! The lists here are in the app itself. Asking one sends nothing anywhere
//! and keeps nothing, so the workspace's switch for the maps, their pace
//! and their daily cap have no part in it, and neither has a connection.

use flate2::read::ZlibDecoder;
use http::{Request, Response, StatusCode};
use place_pack::{
    AreaId, AreaKind, Door, Home, Kind, Pack, PackError, Page, Postcode, PostcodesOf, Scope,
    StreetId, TownId, MOST_ROWS, MOST_TEXT,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Read as _;
use std::sync::{Arc, Mutex};

/// The shell route for a page of a step.
pub const LIST_PATH: &str = "/api/device/address-lookup/list";
/// The fewest characters looked for in the first step.
pub const MIN_CHARS: usize = 2;
/// The rows of a page.
pub const PAGE_ROWS: usize = 50;

/// What a step picks. A source has some of them, in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Step {
    Town,
    Area,
    Street,
    /// A door number of a street. Those listed are suggestions: another may
    /// be typed.
    Number,
    /// One of several postcodes: of a number or a street that has more than
    /// one, or of a place's addresses without a street.
    Postcode,
}

impl Step {
    const ALL: [Self; 5] = [
        Self::Town,
        Self::Area,
        Self::Street,
        Self::Number,
        Self::Postcode,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Town => "town",
            Self::Area => "area",
            Self::Street => "street",
            Self::Number => "number",
            Self::Postcode => "postcode",
        }
    }
}

/// What a source says of itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lister {
    /// The country of its places, ISO 3166-1 alpha-2.
    pub country: String,
    pub steps: Vec<Step>,
    /// Its areas are parishes, and the towns municipalities: the page has
    /// words for those.
    pub parishes: bool,
    /// Whose data it is, for the line under a list ("Ordnance Survey").
    pub credit: String,
    /// The statements its licence asks for, one for each line.
    pub statements: Vec<String>,
    pub licence: String,
}

/// One question: the rows of a step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub step: Step,
    /// The row picked before; the first step has none.
    pub under: Option<String>,
    /// What the rows must fit; empty for all of them.
    pub text: String,
    pub skip: usize,
}

/// What people call a place, where that helps to tell two apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceKind {
    Municipality,
    Parish,
}

impl PlaceKind {
    fn name(self) -> &'static str {
        match self {
            Self::Municipality => "municipality",
            Self::Parish => "parish",
        }
    }
}

/// One row to pick.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Row {
    pub title: String,
    /// Its name in the place's other language, or nothing.
    pub other: String,
    /// Where it is, as much as tells it apart from the other rows.
    pub line: String,
    /// It is only near what `line` says, and not in it.
    pub near: bool,
    /// It was found by where it is and not by its own name.
    pub around: bool,
    /// Another in this step has its title.
    pub shared: bool,
    /// The other name it was found by, when it is none of the above.
    pub found_by: String,
    pub kind: Option<PlaceKind>,
    /// Its id, for the step it leads to.
    pub leads: Option<(String, Step)>,
    /// What an address there has, from the street on.
    pub place: Option<ListedPlace>,
}

/// The parts of an address a list knows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListedPlace {
    pub street: String,
    pub locality: String,
    /// Where the locality is, when the country has another of its name.
    pub region: String,
    pub country: String,
    /// What its postcodes begin with.
    pub district: String,
    /// The locality has another street of this name, in another district.
    pub shared: bool,
    /// The locality has another in the same district, or this one goes on
    /// in another area: a postcode may be the other's.
    pub twice: bool,
    /// The rest is only in a list that has numbers. The area it is in.
    pub area: String,
    pub number: String,
    /// The whole postcode, when it is the only one it can be.
    pub postcode: String,
    /// All those of a street, for one the maps or the member give.
    pub postcodes: Vec<String>,
}

/// A page of rows, and how many there are in all.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rows {
    pub rows: Vec<Row>,
    pub total: usize,
}

/// Why a list did not answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListTrouble {
    /// The row picked before is of other data: pick again from the start.
    Changed,
    /// Not a question this source has.
    Invalid,
}

/// A source that lists places. Calls block for a moment.
pub trait PlaceList: Send + Sync {
    fn lister(&self) -> Lister;
    fn list(&self, question: &Question) -> Result<Rows, ListTrouble>;
}

/// A list the app was built with.
pub struct BuiltIn {
    pub country: &'static str,
    pub size: usize,
    pub sha256: &'static str,
    /// The file, compressed: an app's own code is not compressed for the
    /// download.
    pub packed: &'static [u8],
}

static BUILT_IN: &[BuiltIn] = include!(concat!(env!("OUT_DIR"), "/place_lists.rs"));

impl BuiltIn {
    /// Opens the list, and checks that it is the one it was built with.
    fn open(&self) -> Result<Pack, String> {
        let mut bytes = Vec::with_capacity(self.size);
        // One byte more shows a file that is longer than it should be.
        ZlibDecoder::new(self.packed)
            .take(self.size as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        Pack::read_expected(&bytes, self.sha256).map_err(|error| error.to_string())
    }
}

type Opened = HashMap<&'static str, Option<Arc<dyn PlaceList>>>;

/// The lists of this app, each opened once, when its country first asks.
pub struct Lists {
    built_in: &'static [BuiltIn],
    opened: Mutex<Opened>,
}

impl Lists {
    pub fn built_in() -> Self {
        Self::over(BUILT_IN)
    }

    pub fn over(built_in: &'static [BuiltIn]) -> Self {
        Self {
            built_in,
            opened: Mutex::default(),
        }
    }

    /// The app was built without any.
    pub fn is_empty(&self) -> bool {
        self.built_in.is_empty()
    }

    /// The list for `country` (ISO 3166-1 alpha-2): the one place that
    /// chooses. `None` where there is none, or it is damaged.
    fn of(&self, country: &str) -> Option<Arc<dyn PlaceList>> {
        let list = self.built_in.iter().find(|list| list.country == country)?;
        let mut opened = self.opened.lock().ok()?;
        opened
            .entry(list.country)
            .or_insert_with(|| match list.open() {
                Ok(pack) => Some(Arc::new(PackList::new(pack, list.sha256)) as Arc<dyn PlaceList>),
                Err(error) => {
                    eprintln!("the place list for {country} cannot be used: {error}");
                    None
                }
            })
            .clone()
    }

    /// [`Self::of`], away from the calls that wait: the first one opens the
    /// file.
    async fn for_country(
        self: &Arc<Self>,
        country: Option<&'static str>,
    ) -> Option<Arc<dyn PlaceList>> {
        let (lists, country) = (self.clone(), country?);
        tokio::task::spawn_blocking(move || lists.of(country))
            .await
            .ok()?
    }

    /// What the page is told of the list for `country`, or `null`.
    pub async fn state(self: &Arc<Self>, country: Option<&'static str>) -> Value {
        match self.for_country(country).await {
            Some(list) => described(&list.lister()),
            None => Value::Null,
        }
    }

    /// Answers one request to [`LIST_PATH`].
    pub async fn respond(
        self: &Arc<Self>,
        request: &Request<Vec<u8>>,
        country: Option<&'static str>,
    ) -> Response<Vec<u8>> {
        let Some(list) = self.for_country(country).await else {
            return crate::problem(
                StatusCode::NOT_FOUND,
                "address_lookup.no_list",
                "there is no list of places here; type the address",
            );
        };
        answer(list, request.uri().query().unwrap_or_default()).await
    }
}

fn described(lister: &Lister) -> Value {
    let mut described = json!({
        "steps": lister.steps.iter().map(|step| step.name()).collect::<Vec<_>>(),
        "country": lister.country,
        "credit": lister.credit,
        "statements": lister.statements,
        "licence": lister.licence,
        "minChars": MIN_CHARS,
    });
    if lister.parishes {
        described["areas"] = json!(PlaceKind::Parish.name());
    }
    described
}

/// Asks `list` what a request's query says.
async fn answer(list: Arc<dyn PlaceList>, query: &str) -> Response<Vec<u8>> {
    let invalid = || {
        crate::problem(
            StatusCode::BAD_REQUEST,
            "address_lookup.list_invalid",
            "that is not a list of places",
        )
    };
    let Some(question) = asked(query, &list.lister().steps) else {
        return invalid();
    };
    let answered = tokio::task::spawn_blocking(move || list.list(&question))
        .await
        .unwrap_or(Err(ListTrouble::Invalid));
    match answered {
        Ok(rows) => crate::json_response(StatusCode::OK, &shown(rows)),
        Err(ListTrouble::Invalid) => invalid(),
        Err(ListTrouble::Changed) => crate::problem(
            StatusCode::CONFLICT,
            "address_lookup.list_changed",
            "the list of places has changed; start again from the town",
        ),
    }
}

/// The question in a query: a step the source has, with the row picked
/// before for every step but the first.
fn asked(query: &str, steps: &[Step]) -> Option<Question> {
    let asked: HashMap<_, _> = url::form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect();
    let step = Step::ALL
        .into_iter()
        .find(|step| asked.get("step").is_some_and(|name| name == step.name()))?;
    let first = steps.first() == Some(&step);
    let under = asked.get("under").filter(|id| !id.is_empty()).cloned();
    if !steps.contains(&step) || first == under.is_some() {
        return None;
    }
    let skip = match asked.get("skip") {
        Some(skip) => skip.parse::<u32>().ok()? as usize,
        None => 0,
    };
    let text = asked.get("text").cloned().unwrap_or_default();
    Some(Question {
        step,
        under,
        text: text.trim().to_owned(),
        skip,
    })
}

/// What a list has is said; what it does not have is left out.
fn shown(rows: Rows) -> Value {
    let place = |place: ListedPlace| {
        let mut shown = json!({
            "street": place.street,
            "locality": place.locality,
            "region": place.region,
            "country": place.country,
            "district": place.district,
            "shared": place.shared,
            "twice": place.twice,
        });
        for (key, text) in [
            ("area", place.area),
            ("number", place.number),
            ("postcode", place.postcode),
        ] {
            if !text.is_empty() {
                shown[key] = json!(text);
            }
        }
        if !place.postcodes.is_empty() {
            shown["postcodes"] = json!(place.postcodes);
        }
        shown
    };
    let row = |row: Row| {
        let mut shown = json!({
            "title": row.title,
            "other": row.other,
            "line": row.line,
            "near": row.near,
            "around": row.around,
            "shared": row.shared,
            "id": row.leads.as_ref().map(|(id, _)| id),
            "leadsTo": row.leads.as_ref().map(|(_, step)| step.name()),
            "place": row.place.map(place),
        });
        if !row.found_by.is_empty() {
            shown["foundBy"] = json!(row.found_by);
        }
        if let Some(kind) = row.kind {
            shown["kind"] = json!(kind.name());
        }
        shown
    };
    json!({"total": rows.total, "rows": rows.rows.into_iter().map(row).collect::<Vec<_>>()})
}

/// A place pack as a list. An id is its row in the pack with the start of
/// the file's digest, so one from an older file is refused.
struct PackList {
    pack: Pack,
    version: String,
}

/// The digits of the digest in an id.
const VERSION_CHARS: usize = 12;

/// What an id names: a row that a step was picked in.
enum Picked {
    Place(Scope),
    Street(StreetId),
    /// A number of a street.
    Door(StreetId, String),
}

impl PackList {
    fn new(pack: Pack, sha256: &str) -> Self {
        let version = sha256.chars().take(VERSION_CHARS).collect();
        Self { pack, version }
    }

    fn id(&self, picked: &Picked) -> String {
        match picked {
            Picked::Place(Scope::Town(TownId(n))) => format!("{}-t{n}", self.version),
            Picked::Place(Scope::Area(AreaId(n))) => format!("{}-a{n}", self.version),
            Picked::Street(StreetId(n)) => format!("{}-s{n}", self.version),
            Picked::Door(StreetId(n), door) => format!("{}-d{n}.{door}", self.version),
        }
    }

    fn picked(&self, id: Option<&str>) -> Result<Picked, ListTrouble> {
        let (version, row) = id
            .and_then(|id| id.split_once('-'))
            .ok_or(ListTrouble::Invalid)?;
        if version != self.version {
            return Err(ListTrouble::Changed);
        }
        let number = |n: &str| n.parse().map_err(|_| ListTrouble::Invalid);
        match row.split_at_checked(1) {
            Some(("t", n)) => Ok(Picked::Place(Scope::Town(TownId(number(n)?)))),
            Some(("a", n)) => Ok(Picked::Place(Scope::Area(AreaId(number(n)?)))),
            Some(("s", n)) => Ok(Picked::Street(StreetId(number(n)?))),
            Some(("d", door)) => {
                let (street, door) = door.split_once('.').ok_or(ListTrouble::Invalid)?;
                Ok(Picked::Door(StreetId(number(street)?), door.to_owned()))
            }
            _ => Err(ListTrouble::Invalid),
        }
    }

    fn towns(&self, text: &str, page: Page) -> Result<Rows, ListTrouble> {
        let found = self.pack.towns(text, page)?;
        let parishes = self.pack.areas_are() == AreaKind::Parish;
        let row = |town: &place_pack::Town<'_>| Row {
            title: town.name.to_owned(),
            other: town.other_name.to_owned(),
            line: told_apart(town.within, town.code, town.same_words),
            around: town.around,
            shared: town.same_name,
            found_by: town.found_by.to_owned(),
            kind: match town.kind {
                Kind::District if parishes => Some(PlaceKind::Municipality),
                Kind::Suburb if parishes => Some(PlaceKind::Parish),
                _ => None,
            },
            // One area is the whole of it: its streets are next.
            leads: Some((
                self.id(&Picked::Place(Scope::Town(town.id))),
                if town.areas > 1 {
                    Step::Area
                } else {
                    Step::Street
                },
            )),
            place: None,
            near: false,
        };
        Ok(Rows {
            total: found.total,
            rows: found.rows.iter().map(row).collect(),
        })
    }

    fn areas(&self, town: TownId, text: &str, page: Page) -> Result<Rows, ListTrouble> {
        let found = self.pack.areas(town, text, page)?;
        let name = self.pack.town_name(town)?;
        let row = |area: &place_pack::Area<'_>| {
            let own = area.place == name || area.place == area.name;
            // Two of one name may differ in nothing but their town.
            let place = if own && !area.same_name {
                ""
            } else {
                area.place
            };
            Row {
                title: area.name.to_owned(),
                other: area.other_name.to_owned(),
                line: told_apart(place, area.code, area.same_name),
                shared: area.same_name,
                found_by: area.found_by.to_owned(),
                leads: Some((self.id(&Picked::Place(Scope::Area(area.id))), Step::Street)),
                ..Row::default()
            }
        };
        Ok(Rows {
            total: found.total,
            rows: found.rows.iter().map(row).collect(),
        })
    }

    fn streets(&self, scope: Scope, text: &str, page: Page) -> Result<Rows, ListTrouble> {
        let found = self.pack.streets(scope, text, page)?;
        let whole = matches!(scope, Scope::Town(_));
        let numbers = self.pack.has_doors();
        let row = |street: &place_pack::Street<'_>| {
            let line = match (whole, street.area_name == street.place) {
                (true, false) => format!("{}, {}", street.area_name, street.place),
                (true, true) => street.area_name.to_owned(),
                (false, _) if street.outside => street.area_name.to_owned(),
                (false, _) => String::new(),
            };
            let mut place = ListedPlace {
                street: street.name.to_owned(),
                locality: street.place.to_owned(),
                region: street.within.to_owned(),
                country: self.pack.info().country.clone(),
                district: street.code.to_owned(),
                shared: street.shared,
                twice: street.twice,
                ..ListedPlace::default()
            };
            if numbers {
                place.area = street.area_name.to_owned();
                place.postcodes = self.pack.street_postcodes(street.id)?;
            }
            Ok(Row {
                title: street.name.to_owned(),
                other: street.other_name.to_owned(),
                line: told_apart(&line, street.code, street.same_words),
                near: street.outside,
                leads: numbers.then(|| (self.id(&Picked::Street(street.id)), Step::Number)),
                place: Some(place),
                ..Row::default()
            })
        };
        Ok(Rows {
            total: found.total,
            rows: found
                .rows
                .iter()
                .map(row)
                .collect::<Result<_, PackError>>()?,
        })
    }

    fn numbers(&self, street: StreetId, text: &str, page: Page) -> Result<Rows, ListTrouble> {
        let (name, home) = self.pack.street(street)?;
        let found = self.pack.doors(street, text, page)?;
        let row = |door: Door| Row {
            title: door.number.clone(),
            // Which of several it is, is the member's to say.
            leads: door.postcode.is_none().then(|| {
                let door = Picked::Door(street, door.number.clone());
                (self.id(&door), Step::Postcode)
            }),
            place: Some(ListedPlace {
                street: name.to_owned(),
                number: door.number,
                postcode: door.postcode.unwrap_or_default(),
                ..self.at(&home)
            }),
            ..Row::default()
        };
        Ok(Rows {
            total: found.total,
            rows: found.rows.into_iter().map(row).collect(),
        })
    }

    fn postcodes(&self, under: &Picked, text: &str, page: Page) -> Result<Rows, ListTrouble> {
        let (of, street, number) = match under {
            Picked::Place(scope) => (PostcodesOf::NoStreet(*scope), "", ""),
            Picked::Street(street) => (
                PostcodesOf::Street(*street),
                self.pack.street(*street)?.0,
                "",
            ),
            Picked::Door(street, door) => (
                PostcodesOf::Door(*street, door),
                self.pack.street(*street)?.0,
                door.as_str(),
            ),
        };
        let found = self.pack.postcodes(of, text, page)?;
        // The area is said where it helps to tell them apart.
        let all = self.pack.postcodes(of, "", Page::first(MOST_ROWS))?;
        let mut areas = all.rows.iter().map(|row| row.home.area_name);
        let first = areas.next();
        let one = all.total <= MOST_ROWS && areas.all(|area| Some(area) == first);
        let row = |postcode: Postcode<'_>| Row {
            title: postcode.postcode.clone(),
            line: if one { "" } else { postcode.home.area_name }.to_owned(),
            place: Some(ListedPlace {
                street: street.to_owned(),
                number: number.to_owned(),
                postcode: postcode.postcode,
                ..self.at(&postcode.home)
            }),
            ..Row::default()
        };
        Ok(Rows {
            total: found.total,
            rows: found.rows.into_iter().map(row).collect(),
        })
    }

    fn at(&self, home: &Home<'_>) -> ListedPlace {
        ListedPlace {
            area: home.area_name.to_owned(),
            locality: home.place.to_owned(),
            region: home.within.to_owned(),
            country: self.pack.info().country.clone(),
            ..ListedPlace::default()
        }
    }
}

impl From<PackError> for ListTrouble {
    fn from(_: PackError) -> Self {
        Self::Invalid
    }
}

impl PlaceList for PackList {
    fn lister(&self) -> Lister {
        let info = self.pack.info();
        let mut steps = vec![Step::Town, Step::Area, Step::Street];
        if self.pack.has_doors() {
            steps.extend([Step::Number, Step::Postcode]);
        }
        Lister {
            country: info.country.clone(),
            steps,
            parishes: self.pack.areas_are() == AreaKind::Parish,
            credit: info.credit.clone(),
            statements: info.notice.lines().map(str::to_owned).collect(),
            licence: info.licence.clone(),
        }
    }

    fn list(&self, question: &Question) -> Result<Rows, ListTrouble> {
        // No name is as long, so nothing fits it.
        if question.text.chars().count() > MOST_TEXT {
            return Ok(Rows::default());
        }
        let page = Page {
            skip: question.skip,
            rows: PAGE_ROWS.min(MOST_ROWS),
        };
        let text = question.text.as_str();
        if question.step == Step::Town {
            return match text.chars().count() < MIN_CHARS {
                true => Ok(Rows::default()),
                false => self.towns(text, page),
            };
        }
        match (question.step, self.picked(question.under.as_deref())?) {
            (Step::Area, Picked::Place(Scope::Town(town))) => self.areas(town, text, page),
            (Step::Street, Picked::Place(scope)) => self.streets(scope, text, page),
            (Step::Number, Picked::Street(street)) => self.numbers(street, text, page),
            (Step::Postcode, under) => self.postcodes(&under, text, page),
            _ => Err(ListTrouble::Invalid),
        }
    }
}

/// `line`, with the code that tells a place from one with the same words.
fn told_apart(line: &str, code: &str, alike: bool) -> String {
    let code = if alike { code } else { "" };
    let parts = [line, code];
    let parts = parts.into_iter().filter(|part| !part.is_empty());
    parts.collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
#[path = "../build/place_lists.rs"]
mod built;

#[cfg(test)]
mod tests;
