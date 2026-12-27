//! Places picked from a list, step by step, for [`crate::address`] (ADR
//! 0046 §4.5): a town, its area, its street.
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
use place_pack::{AreaId, Pack, PackError, Page, Scope, TownId, MOST_ROWS, MOST_TEXT};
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
}

impl Step {
    const ALL: [Self; 3] = [Self::Town, Self::Area, Self::Street];

    pub fn name(self) -> &'static str {
        match self {
            Self::Town => "town",
            Self::Area => "area",
            Self::Street => "street",
        }
    }
}

/// What a source says of itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lister {
    /// The country of its places, ISO 3166-1 alpha-2.
    pub country: String,
    pub steps: Vec<Step>,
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
    /// Its id, for the step it leads to.
    pub leads: Option<(String, Step)>,
    /// What an address there has; only the last step's rows have it.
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
    json!({
        "steps": lister.steps.iter().map(|step| step.name()).collect::<Vec<_>>(),
        "country": lister.country,
        "credit": lister.credit,
        "statements": lister.statements,
        "licence": lister.licence,
        "minChars": MIN_CHARS,
    })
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

fn shown(rows: Rows) -> Value {
    let row = |row: Row| {
        json!({
            "title": row.title,
            "other": row.other,
            "line": row.line,
            "near": row.near,
            "around": row.around,
            "shared": row.shared,
            "id": row.leads.as_ref().map(|(id, _)| id),
            "leadsTo": row.leads.as_ref().map(|(_, step)| step.name()),
            "place": row.place.map(|place| json!({
                "street": place.street,
                "locality": place.locality,
                "region": place.region,
                "country": place.country,
                "district": place.district,
                "shared": place.shared,
                "twice": place.twice,
            })),
        })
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

impl PackList {
    fn new(pack: Pack, sha256: &str) -> Self {
        let version = sha256.chars().take(VERSION_CHARS).collect();
        Self { pack, version }
    }

    fn id(&self, scope: Scope) -> String {
        match scope {
            Scope::Town(TownId(n)) => format!("{}-t{n}", self.version),
            Scope::Area(AreaId(n)) => format!("{}-a{n}", self.version),
        }
    }

    fn scope(&self, id: Option<&str>) -> Result<Scope, ListTrouble> {
        let (version, row) = id
            .and_then(|id| id.split_once('-'))
            .ok_or(ListTrouble::Invalid)?;
        if version != self.version {
            return Err(ListTrouble::Changed);
        }
        let number = |n: &str| n.parse().map_err(|_| ListTrouble::Invalid);
        match row.split_at_checked(1) {
            Some(("t", n)) => Ok(Scope::Town(TownId(number(n)?))),
            Some(("a", n)) => Ok(Scope::Area(AreaId(number(n)?))),
            _ => Err(ListTrouble::Invalid),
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
        Lister {
            country: info.country.clone(),
            steps: Step::ALL.to_vec(),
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
        let (text, under) = (question.text.as_str(), question.under.as_deref());
        let (total, rows): (usize, Vec<Row>) = match question.step {
            Step::Town if text.chars().count() < MIN_CHARS => (0, Vec::new()),
            Step::Town => {
                let found = self.pack.towns(text, page)?;
                let row = |town: &place_pack::Town<'_>| Row {
                    title: town.name.to_owned(),
                    other: town.other_name.to_owned(),
                    line: told_apart(town.within, town.code, town.same_words),
                    around: town.around,
                    shared: town.same_name,
                    // One area is the whole of it: its streets are next.
                    leads: Some((
                        self.id(Scope::Town(town.id)),
                        if town.areas > 1 {
                            Step::Area
                        } else {
                            Step::Street
                        },
                    )),
                    ..Row::default()
                };
                (found.total, found.rows.iter().map(row).collect())
            }
            Step::Area => {
                let Scope::Town(town) = self.scope(under)? else {
                    return Err(ListTrouble::Invalid);
                };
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
                        leads: Some((self.id(Scope::Area(area.id)), Step::Street)),
                        ..Row::default()
                    }
                };
                (found.total, found.rows.iter().map(row).collect())
            }
            Step::Street => {
                let scope = self.scope(under)?;
                let found = self.pack.streets(scope, text, page)?;
                let whole = matches!(scope, Scope::Town(_));
                let row = |street: &place_pack::Street<'_>| {
                    let line = match (whole, street.area_name == street.place) {
                        (true, false) => format!("{}, {}", street.area_name, street.place),
                        (true, true) => street.area_name.to_owned(),
                        (false, _) if street.outside => street.area_name.to_owned(),
                        (false, _) => String::new(),
                    };
                    Row {
                        title: street.name.to_owned(),
                        other: street.other_name.to_owned(),
                        line: told_apart(&line, street.code, street.same_words),
                        near: street.outside,
                        place: Some(ListedPlace {
                            street: street.name.to_owned(),
                            locality: street.place.to_owned(),
                            region: street.within.to_owned(),
                            country: self.pack.info().country.clone(),
                            district: street.code.to_owned(),
                            shared: street.shared,
                            twice: street.twice,
                        }),
                        ..Row::default()
                    }
                };
                (found.total, found.rows.iter().map(row).collect())
            }
        };
        Ok(Rows { rows, total })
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
