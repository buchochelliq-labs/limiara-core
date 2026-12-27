//! A made-up corner of the country, in the source's own columns. No row is
//! from OS Open Names; the boroughs' and the capital's names are real,
//! because the program knows them.

use place_pack::{write, Kind, Pack, Page, Scope};
use place_pack_gb::{build, BuildError};

const ALL: Page = Page { skip: 0, rows: 200 };

/// Where a row is: district, its type, county or unitary, region.
type At = (&'static str, &'static str, &'static str, &'static str);
const STOCKPORT: At = ("Stockport", "MetropolitanDistrict", "", "North West");
const TRAFFORD: At = ("Trafford", "MetropolitanDistrict", "", "North West");
const CAMDEN: At = ("Camden", "LondonBorough", "Greater London", "London");
const WESTMINSTER: At = (
    "City of Westminster",
    "LondonBorough",
    "Greater London",
    "London",
);
const SWANSEA: At = ("", "", "Abertawe - Swansea", "Wales");
const PEMBROKE: At = ("", "", "Sir Benfro - Pembrokeshire", "Wales");
const POWYS: At = ("", "", "Powys - Powys", "Wales");

struct Row {
    id: u32,
    name: &'static str,
    other: &'static str,
    /// The languages of the two names.
    languages: [&'static str; 2],
    kind: &'static str,
    x: i32,
    y: i32,
    code: &'static str,
    place: u32,
    at: At,
}

impl Row {
    fn line(&self) -> String {
        let road = self.kind.contains("Road") || self.kind == "Postcode";
        let mut cells = vec![String::new(); 34];
        cells[0] = format!("made-up-{}", self.id);
        cells[1] = format!("http://example.test/id/{}", self.id);
        cells[2] = format!("\"{}\"", self.name);
        cells[3] = self.languages[0].into();
        cells[4] = self.other.into();
        cells[5] = self.languages[1].into();
        cells[6] = if road {
            "transportNetwork"
        } else {
            "populatedPlace"
        }
        .into();
        cells[7] = self.kind.into();
        cells[8] = self.x.to_string();
        cells[9] = self.y.to_string();
        cells[16] = self.code.into();
        if self.place != 0 {
            cells[19] = format!("http://example.test/id/{}", self.place);
        }
        cells[21] = self.at.0.into();
        cells[23] = format!("http://example.test/admingeo/{}", self.at.1);
        cells[24] = self.at.2.into();
        cells[27] = self.at.3.into();
        cells.join(",")
    }
}

#[rustfmt::skip]
fn rows() -> Vec<Row> {
    let place = |id, name, kind, x, y, at| Row { id, name, other: "", languages: ["", ""], kind, x, y, code: "ZZ1", place: 0, at };
    let road = |id, name, x, y, place, at| Row { id, name, other: "", languages: ["", ""], kind: "Named Road", x, y, code: "ZZ1", place, at };
    vec![
        place(1, "Stockport", "Town", 1000, 1000, STOCKPORT),
        place(2, "Upper Moor", "Suburban Area", 3000, 1000, STOCKPORT),
        place(3, "Millbrook", "Village", 9000, 1000, STOCKPORT),
        place(4, "Lonely End", "Suburban Area", 90000, 90000, STOCKPORT),
        place(5, "Sale", "Town", 20000, 1000, TRAFFORD),
        place(10, "London", "City", 50000, 1000, WESTMINSTER),
        place(11, "City of Westminster", "City", 50100, 1000, WESTMINSTER),
        place(12, "Inner Green", "Suburban Area", 52000, 1000, CAMDEN),
        Row { other: "Swansea", languages: ["cym", "eng"], ..place(20, "Abertawe", "City", 100, 80000, SWANSEA) },
        place(22, "Old Harbour", "Other Settlement", 3000, 80000, SWANSEA),
        // No road names it, so it is a suburb.
        place(24, "Dock Side", "Other Settlement", 1500, 80000, SWANSEA),
        place(23, "Clydach", "Town", 100, 88000, SWANSEA),
        Row { other: "Hen Dre", languages: ["eng", "cym"], ..place(25, "Old Farm", "Hamlet", 100, 99000, PEMBROKE) },
        place(21, "Newtown", "Village", 100, 95000, POWYS),
        road(101, "Moor Road", 2900, 1000, 1, STOCKPORT),
        road(102, "Moor Lane, East", 3100, 1000, 1, STOCKPORT),
        Row { kind: "Section Of Named Road", ..road(103, "Moor Road", 2950, 1010, 1, STOCKPORT) },
        road(104, "Market Place", 1000, 1010, 1, STOCKPORT),
        // Nearest to the suburb, but its own town is the village.
        road(105, "Mill Lane", 5000, 1000, 3, STOCKPORT),
        // Names no town.
        road(106, "Hill Track", 8000, 4000, 0, STOCKPORT),
        road(107, "Station Road", 20000, 1100, 5, TRAFFORD),
        // Names a town with no place in this borough.
        road(108, "Border Road", 19000, 1000, 1, TRAFFORD),
        road(110, "Palace Road", 50000, 1010, 10, WESTMINSTER),
        road(111, "Garden Road", 52000, 1010, 10, CAMDEN),
        Row { other: "Bridge Road", languages: ["cym", "eng"], ..road(120, "Heol y Bont", 100, 80100, 20, SWANSEA) },
        road(122, "Quay Road", 3000, 80100, 22, SWANSEA),
        road(124, "Dock Road", 1500, 80100, 20, SWANSEA),
        road(123, "Mill Road", 100, 88100, 23, SWANSEA),
        road(125, "Farm Road", 100, 99100, 25, PEMBROKE),
        road(121, "Long Road", 100, 95100, 21, POWYS),
        Row { kind: "Numbered Road", ..road(130, "A1", 1000, 1000, 1, STOCKPORT) },
        Row { kind: "Postcode", ..road(131, "ZZ1 1ZZ", 1000, 1000, 1, STOCKPORT) },
    ]
}

fn source(rows: &[Row]) -> String {
    let lines: Vec<String> = rows.iter().map(Row::line).collect();
    // Two files, one after the other, each with its byte order mark.
    let (one, two) = lines.split_at(lines.len() / 2);
    format!(
        "\u{feff}{}\r\n\u{feff}{}\r\n",
        one.join("\r\n"),
        two.join("\r\n")
    )
}

fn pack() -> Pack {
    let (draft, _) = build(source(&rows()).as_bytes(), "2026-10").expect("built");
    Pack::read(&write(&draft).expect("written")).expect("read")
}

/// The first town `text` finds, as "name | within", with its areas and all
/// its streets.
fn town(pack: &Pack, text: &str) -> (String, Vec<String>, Vec<String>) {
    let town = pack.towns(text, ALL).expect("towns").rows[0];
    let areas = pack.areas(town.id, "", ALL).expect("areas").rows;
    let streets = pack
        .streets(Scope::Town(town.id), "", ALL)
        .expect("streets")
        .rows;
    (
        format!("{} | {}", town.name, town.within),
        areas.iter().map(|area| area.name.to_owned()).collect(),
        streets
            .iter()
            .map(|street| format!("{} ({}, {})", street.name, street.area_name, street.place))
            .collect(),
    )
}

#[test]
fn a_borough_and_its_town_are_one() {
    let (name, areas, streets) = town(&pack(), "stockport");
    assert_eq!(name, "Stockport | Greater Manchester");
    // A place without a street is no choice.
    // Sale is another borough's, with a road on the edge that is Stockport's.
    assert_eq!(areas, ["Millbrook", "Sale", "Stockport", "Upper Moor"]);
    assert_eq!(
        streets,
        [
            "Border Road (Sale, Stockport)",
            "Hill Track (Millbrook, Millbrook)",
            "Market Place (Stockport, Stockport)",
            "Mill Lane (Millbrook, Millbrook)",
            "Moor Lane, East (Upper Moor, Stockport)",
            "Moor Road (Upper Moor, Stockport)",
        ]
    );
}

#[test]
fn a_borough_without_a_town_of_its_name_is_one_too() {
    let pack = pack();
    let (name, _, streets) = town(&pack, "trafford");
    assert_eq!(name, "Trafford | Greater Manchester");
    // A road on the edge stays in its own borough, and keeps its own town.
    assert_eq!(
        streets,
        ["Border Road (Sale, Stockport)", "Station Road (Sale, Sale)"]
    );
    assert_eq!(town(&pack, "sale").0, "Sale | Trafford, Greater Manchester");
    let found = pack.towns("greater manchester", ALL).expect("towns");
    let names: Vec<_> = found.rows.iter().map(|town| town.name).collect();
    assert_eq!(
        names,
        ["Stockport", "Millbrook", "Sale", "Trafford", "Upper Moor"]
    );
}

#[test]
fn the_capital_is_all_of_its_boroughs() {
    let pack = pack();
    let (name, areas, streets) = town(&pack, "london");
    assert_eq!(name, "London | Greater London");
    assert_eq!(areas, ["City of Westminster", "Inner Green"]);
    assert_eq!(
        streets,
        [
            "Garden Road (Inner Green, London)",
            "Palace Road (City of Westminster, London)"
        ]
    );
    assert_eq!(town(&pack, "camden").1, ["Inner Green"]);
    let found = pack.towns("westminster", ALL).expect("towns");
    assert_eq!(found.total, 1);
}

/// Also when a road of the capital is outside its boroughs.
#[test]
fn a_road_on_the_edge_of_the_capital_is_listed_under_it() {
    let mut rows = rows();
    let mut edge = rows.remove(rows.iter().position(|row| row.id == 108).expect("row"));
    edge.place = 10;
    rows.push(edge);
    let (draft, _) = build(source(&rows).as_bytes(), "2026-10").expect("built");
    let pack = Pack::read(&write(&draft).expect("written")).expect("read");
    assert!(town(&pack, "london")
        .2
        .contains(&"Border Road (Sale, London)".to_owned()));
}

#[test]
fn both_languages_are_found_and_a_town_is_not_within_itself() {
    let pack = pack();
    assert_eq!(town(&pack, "swansea").0, "Swansea | Wales");
    assert_eq!(town(&pack, "newtown").0, "Newtown | Powys");
    // English first, whichever the source has first, and the other beside it.
    let swansea = pack.towns("abertawe", ALL).expect("towns").rows[0];
    assert_eq!((swansea.name, swansea.other_name), ("Swansea", "Abertawe"));
    let farm = pack.towns("hen dre", ALL).expect("towns").rows[0];
    assert_eq!((farm.name, farm.other_name), ("Old Farm", "Hen Dre"));
    assert_eq!(farm.within, "Pembrokeshire");
    let id = swansea.id;
    let found = pack
        .streets(Scope::Town(id), "bridge", ALL)
        .expect("streets");
    let street = found.rows[0];
    assert_eq!(
        (street.name, street.other_name),
        ("Bridge Road", "Heol y Bont")
    );
}

#[test]
fn a_city_has_the_settlements_it_grew_around() {
    let pack = pack();
    // A town of the same council is a town of its own.
    assert_eq!(
        town(&pack, "swansea").1,
        ["Dock Side", "Old Harbour", "Swansea"]
    );
    assert_eq!(town(&pack, "old harbour").1, ["Old Harbour"]);
    assert_eq!(town(&pack, "dock").0, "Dock Side | Swansea, Wales");
    assert_eq!(town(&pack, "clydach").0, "Clydach | Swansea");
}

#[test]
fn a_suburb_is_found_by_its_own_name() {
    let pack = pack();
    let (name, areas, _) = town(&pack, "upper moor");
    assert_eq!(name, "Upper Moor | Stockport, Greater Manchester");
    assert_eq!(areas, ["Upper Moor"]);
    assert_eq!(
        pack.towns("upper", ALL).expect("towns").rows[0].kind,
        Kind::Suburb
    );
}

#[test]
fn it_says_what_it_made_and_whose_data_it_is() {
    let (draft, report) = build(source(&rows()).as_bytes(), "2026-10").expect("built");
    assert_eq!((report.places, report.roads), (14, 16));
    assert_eq!((report.roads_outside, report.roads_elsewhere), (1, 2));
    assert_eq!((report.suburbs_alone, report.areas_empty), (1, 1));
    assert_eq!(report.roads_dropped, 0);
    for owner in ["OS data", "Royal Mail data", "National Statistics data"] {
        assert!(draft.info.notice.contains(&format!("Contains {owner} ©")));
    }
    assert!(
        draft.info.notice.contains("2026.") && draft.info.left_out.contains("Northern Ireland")
    );
}

#[test]
fn the_same_source_in_any_order_gives_the_same_bytes() {
    let bytes = |rows: &[Row]| {
        let (draft, _) = build(source(rows).as_bytes(), "2026-10").expect("built");
        write(&draft).expect("written")
    };
    let one = rows();
    let mut other = rows();
    other.reverse();
    assert_eq!(bytes(&one), bytes(&other));
}

#[test]
fn a_source_that_is_not_what_it_should_be_is_refused() {
    let line = |change: fn(&mut Row)| {
        let mut rows = rows();
        change(&mut rows[1]);
        build(source(&rows).as_bytes(), "2026-10")
    };
    let borough = line(|row| row.at = ("Newborough", "MetropolitanDistrict", "", ""));
    assert!(matches!(borough, Err(BuildError::Borough { line: 2, .. })));
    assert!(matches!(
        line(|row| row.name = "a\"b"),
        Err(BuildError::Row(2))
    ));
    assert!(matches!(
        build("a,b\n".as_bytes(), "2026-10"),
        Err(BuildError::Row(1))
    ));
    assert!(matches!(
        build("".as_bytes(), "2026-10"),
        Err(BuildError::Empty)
    ));
    for release in ["", "2026", "26-10", "2026-1a"] {
        assert!(matches!(
            build("".as_bytes(), release),
            Err(BuildError::Release)
        ));
    }
}

/// The file in the store was made by the format's first version, and is
/// named by its digest: the same source must go on giving the same bytes.
#[test]
fn the_bytes_are_those_of_the_first_version() {
    let (draft, _) = build(source(&rows()).as_bytes(), "2026-10").expect("built");
    let digest = "a672d93de7b62517df8585a8c4937636adf261864262581a3e3dd0f343604ec4";
    assert_eq!(Pack::digest(&write(&draft).expect("written")), digest);
}
