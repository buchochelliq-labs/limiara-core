//! A made-up country, written and read back, and the same file damaged.

use place_pack::*;

fn street(name: &str, code: &str) -> DraftStreet {
    DraftStreet {
        name: name.into(),
        code: code.into(),
        ..DraftStreet::default()
    }
}

fn area(name: &str, code: &str, place: &str, streets: Vec<DraftStreet>) -> DraftArea {
    DraftArea {
        name: name.into(),
        code: code.into(),
        place: place.into(),
        streets,
        ..DraftArea::default()
    }
}

fn town(name: &str, within: &str, kind: Kind, areas: Vec<usize>) -> DraftTown {
    DraftTown {
        name: name.into(),
        other_name: String::new(),
        within: within.into(),
        code: "X1".into(),
        kind,
        areas,
    }
}

fn draft() -> Draft {
    let mut welsh = street("Heol y Bont", "X2");
    welsh.other_name = "Bridge Road".into();
    let mut lane = street("Far Lane", "X2");
    lane.outside = true;
    Draft {
        info: Info {
            country: "XX".into(),
            version: "2026-10".into(),
            credit: "Example Survey".into(),
            notice: "Contains example data.\nSecond line.".into(),
            licence: "Example Licence".into(),
            left_out: "The Islands".into(),
        },
        areas: vec![
            area(
                "North End",
                "X1",
                "Oldport",
                vec![
                    street("Station Road", "X1"),
                    street("Abbey Street", "X1"),
                    street("Church Road", "X1"),
                    street("Church Road", "X2"),
                    street("Church Road", "X1"),
                ],
            ),
            area(
                "Beach",
                "X2",
                "Oldport",
                vec![welsh, lane, street("Church Road", "X2")],
            ),
            area(
                "Elm",
                "X3",
                "Elm",
                vec![street("Église Row", "X3"), street("Eel Pie", "X3")],
            ),
        ],
        towns: vec![
            town("Elm", "Trentham, Greater Oldport", Kind::Village, vec![2]),
            town("Oldport", "", Kind::City, vec![0, 1]),
            town("Trentham", "Greater Oldport", Kind::District, vec![2, 1]),
            town("Oldportham", "Elsewhere", Kind::Hamlet, vec![2]),
        ],
        ..Draft::default()
    }
}

/// Doors written as `12` or `12 A`, of one postcode.
fn doors(code: u32, doors: &[&str]) -> DraftPostcode {
    let door = |door: &&str| {
        let (digits, suffix) = door.split_once(' ').unwrap_or((door, ""));
        DraftDoor {
            number: digits.parse().expect("digits"),
            suffix: suffix.into(),
        }
    };
    DraftPostcode {
        code,
        doors: doors.iter().map(door).collect(),
    }
}

/// The same country with postcodes, door numbers, areas of several names
/// and small words.
fn numbered() -> Draft {
    let mut draft = draft();
    draft.info.credit = "Addresses: Example Survey · Limits: Example Maps".into();
    draft.postcodes = "0000-000".into();
    draft.areas_are = AreaKind::Parish;
    draft.words = [("de", ""), ("do", ""), ("dr", "doutor"), ("1o", "1")]
        .map(|(word, read_as)| (word.into(), read_as.into()))
        .into();
    let beach = &mut draft.areas[1];
    beach.official_name = "Union of Beach and Dunes".into();
    beach.known_as = vec!["Dunes".into(), "Low Sands".into()];
    beach.postcodes = vec![1_000_020, 1_000_001, 1_000_020];
    let mut long = street("Rua de Dr. Olmo", "1000");
    long.postcodes = vec![
        doors(1_000_300, &["2", "10", "12 B", "12", "12 A", "120"]),
        doors(1_000_004, &["1", "12"]),
    ];
    let mut again = street("Rua de Dr. Olmo", "1000");
    again.postcodes = vec![doors(1_000_004, &["3", "1"])];
    let mut plain = street("Rua 1º de Maio", "1000");
    plain.postcodes = vec![doors(1_000_777, &[])];
    beach.streets.extend([long, again, plain]);
    draft.areas[2].streets[0].postcodes = vec![doors(9_999_999, &["7 BIS"])];
    draft
        .towns
        .push(town("Beach", "Oldport", Kind::Suburb, vec![1]));
    draft
}

fn pack() -> Pack {
    Pack::read(&write(&draft()).expect("written")).expect("read")
}

const ALL: Page = Page { skip: 0, rows: 200 };

fn towns(pack: &Pack, text: &str) -> Vec<String> {
    let found = pack.towns(text, ALL).expect("towns");
    assert_eq!(found.total, found.rows.len());
    found.rows.iter().map(|town| town.name.to_owned()).collect()
}

fn id(pack: &Pack, name: &str) -> TownId {
    pack.towns(name, ALL).expect("towns").rows[0].id
}

#[test]
fn the_pack_says_what_it_is() {
    assert_eq!(pack().info(), &draft().info);
}

#[test]
fn the_town_itself_comes_first_then_those_around_it() {
    let pack = pack();
    assert_eq!(
        towns(&pack, "oldport"),
        ["Oldport", "Trentham", "Elm", "Oldportham"]
    );
    assert_eq!(towns(&pack, " OLDP"), ["Oldport", "Oldportham"]);
    for nothing in ["", "  ", "-", "zzz"] {
        assert!(towns(&pack, nothing).is_empty(), "{nothing:?}");
    }
    let found = pack
        .towns("oldport", Page { skip: 1, rows: 1 })
        .expect("towns");
    assert_eq!((found.rows[0].name, found.total), ("Trentham", 4));
    let town = found.rows[0];
    assert_eq!(
        (town.kind, town.areas, town.streets),
        (Kind::District, 2, 5)
    );
}

/// "Hull" is Kingston upon Hull before the village of Hull Bridge, and
/// "London" is not followed by every Little London.
#[test]
fn a_larger_place_with_the_word_in_its_name_comes_first() {
    let streets = |n: usize| (0..n).map(|n| street(&format!("Road {n}"), "X1")).collect();
    let pack = |sizes: [(&str, &str, usize); 5]| {
        let mut draft = draft();
        draft.areas = sizes
            .map(|(name, _, n)| area(name, "X1", name, streets(n)))
            .into();
        draft.towns = sizes
            .iter()
            .enumerate()
            .map(|(n, (name, within, _))| town(name, within, Kind::Town, vec![n]))
            .collect();
        Pack::read(&write(&draft).expect("written")).expect("read")
    };
    let hull = pack([
        ("Hull Bridge", "East", 2),
        ("Kings Town upon Hull", "East", 90),
        ("Dairy", "Kings Town upon Hull", 50),
        ("Hulland", "West", 60),
        ("Wold", "East", 70),
    ]);
    assert_eq!(
        towns(&hull, "hull"),
        ["Kings Town upon Hull", "Hull Bridge", "Dairy", "Hulland"]
    );
    let capital = pack([
        ("London", "", 90),
        ("Little London", "East", 3),
        ("Camden", "Greater London", 50),
        ("London Colney", "West", 9),
        ("Wold", "East", 70),
    ]);
    assert_eq!(
        towns(&capital, "london"),
        ["London", "London Colney", "Camden", "Little London"]
    );
    let around = |pack: &Pack, text: &str| -> Vec<bool> {
        let found = pack.towns(text, ALL).expect("towns");
        found.rows.iter().map(|town| town.around).collect()
    };
    assert_eq!(around(&capital, "london"), [false, false, true, false]);
}

/// The same name in the same town on another street: what is asked about it
/// needs more than the two.
#[test]
fn a_street_says_when_its_town_has_another_of_its_name() {
    let pack = pack();
    let found = pack
        .streets(Scope::Town(id(&pack, "Oldport")), "", ALL)
        .expect("streets");
    let shared: Vec<_> = found
        .rows
        .iter()
        .filter(|s| s.shared)
        .map(|s| s.name)
        .collect();
    assert_eq!(shared, ["Church Road"; 3]);
    // Also when the list holds only one of them.
    let beach = pack
        .areas(id(&pack, "Trentham"), "beach", ALL)
        .expect("areas")
        .rows[0]
        .id;
    let found = pack
        .streets(Scope::Area(beach), "church", ALL)
        .expect("streets");
    assert!(found.rows.len() == 1 && found.rows[0].shared);
}

/// Whether another looks the same is said of the whole list, on every page.
#[test]
fn what_looks_like_another_says_so_on_every_page() {
    let mut draft = draft();
    let of = |name: &str, place: &str, code: &str| {
        area(name, code, place, vec![street("High Street", code)])
    };
    draft.areas = vec![
        of("Newton", "Newton", "N1"),
        of("Newton", "Newton", "S1"),
        of("Dock", "Newton", "S1"),
        of("Dock", "Oldport", "S1"),
        of("Elm", "Elm", "E1"),
        of("Newton", "Newton", "S2"),
    ];
    draft.towns = vec![
        town("Newton", "Northshire", Kind::Town, vec![0]),
        town("Newton", "Southshire", Kind::Town, vec![1, 2, 3]),
        // A part of a town, of the same name, with the same area.
        town("Newton", "Elm, Southshire", Kind::Suburb, vec![1]),
        town("Newton", "Southshire", Kind::Hamlet, vec![5]),
        town("Elm", "Southshire", Kind::Town, vec![4]),
    ];
    let pack = Pack::read(&write(&draft).expect("written")).expect("read");
    let mut towns = Vec::new();
    for skip in 0..4 {
        let page = pack.towns("newton", Page { skip, rows: 1 }).expect("towns");
        towns.extend(page.rows.iter().map(|town| {
            assert!(town.same_name);
            (town.within, town.same_words)
        }));
    }
    towns.sort_unstable();
    assert_eq!(
        towns,
        [
            ("Elm, Southshire", false),
            ("Northshire", false),
            ("Southshire", true),
            ("Southshire", true),
        ]
    );
    let elm = pack.towns("elm", ALL).expect("towns").rows[0];
    assert!(elm.name == "Elm" && !elm.same_name && !elm.same_words);
    let south = pack.towns("newton", ALL).expect("towns").rows;
    let south = south.iter().find(|town| town.areas == 3).expect("town").id;
    let mut areas = Vec::new();
    let mut streets = Vec::new();
    for skip in 0..3 {
        let one = Page { skip, rows: 1 };
        let page = pack.areas(south, "", one).expect("areas");
        areas.extend(page.rows.iter().map(|a| (a.name, a.place, a.same_name)));
        let page = pack.streets(Scope::Town(south), "", one).expect("streets");
        // The town says where it is when it is not the only one of its name.
        streets.extend(page.rows.iter().map(|s| (s.place, s.within, s.twice)));
    }
    assert_eq!(
        areas,
        [
            ("Dock", "Newton", true),
            ("Dock", "Oldport", true),
            ("Newton", "Newton", false)
        ]
    );
    // Both under S1 in Newton: no code tells them apart.
    assert_eq!(
        streets,
        [
            ("Newton", "Southshire", true),
            ("Oldport", "", false),
            ("Newton", "Southshire", true),
        ]
    );
    // Two of one name in one area, a page each.
    let pack = self::pack();
    let oldport = Scope::Town(id(&pack, "Oldport"));
    let church = (0..3).map(|skip| {
        let page = pack.streets(oldport, "church", Page { skip, rows: 1 });
        let rows = page.expect("streets").rows;
        (rows[0].area_name.to_owned(), rows[0].same_words)
    });
    let north = || ("North End".to_owned(), true);
    assert_eq!(
        church.collect::<Vec<_>>(),
        [("Beach".to_owned(), false), north(), north()]
    );
}

#[test]
fn areas_are_listed_by_name_and_shortened_by_what_is_typed() {
    let pack = pack();
    let areas = |text| -> Vec<&str> {
        let found = pack.areas(id(&pack, "Oldport"), text, ALL).expect("areas");
        found.rows.iter().map(|area| area.name).collect()
    };
    assert_eq!(areas(""), ["Beach", "North End"]);
    assert_eq!(areas("end"), ["North End"]);
    assert_eq!(pack.areas(TownId(99), "", ALL), Err(PackError::NoSuchTown));
}

#[test]
fn streets_of_an_area_and_of_the_whole_town() {
    let pack = pack();
    let oldport = id(&pack, "Oldport");
    let north = pack.areas(oldport, "north", ALL).expect("areas").rows[0].id;
    let rows = |scope, text| -> Vec<(&str, &str, &str)> {
        let found = pack.streets(scope, text, ALL).expect("streets");
        assert_eq!(found.total, found.rows.len());
        let rows = found.rows.iter();
        rows.map(|street| (street.name, street.code, street.area_name))
            .collect()
    };
    // The same street twice is one; two of one name keep their codes.
    assert_eq!(
        rows(Scope::Area(north), ""),
        [
            ("Abbey Street", "X1", "North End"),
            ("Church Road", "X1", "North End"),
            ("Church Road", "X2", "North End"),
            ("Station Road", "X1", "North End"),
        ]
    );
    // The whole town, the areas told apart.
    assert_eq!(
        rows(Scope::Town(oldport), "chur"),
        [
            ("Church Road", "X2", "Beach"),
            ("Church Road", "X1", "North End"),
            ("Church Road", "X2", "North End"),
        ]
    );
    // By its other name too, and what starts with the text first.
    assert_eq!(
        rows(Scope::Town(oldport), "bridge"),
        [("Heol y Bont", "X2", "Beach")]
    );
    let found = pack
        .streets(Scope::Town(oldport), "far", ALL)
        .expect("streets");
    assert!(found.rows[0].outside && found.rows[0].place == "Oldport");
    // Accents do not matter to the order or the search.
    let elm = id(&pack, "Elm");
    assert_eq!(
        rows(Scope::Town(elm), "e"),
        [("Eel Pie", "X3", "Elm"), ("Église Row", "X3", "Elm")]
    );
    assert_eq!(rows(Scope::Town(elm), "eglise").len(), 1);
    assert_eq!(
        pack.streets(Scope::Area(AreaId(99)), "", ALL),
        Err(PackError::NoSuchArea)
    );
    assert_eq!(
        pack.streets(Scope::Town(TownId(99)), "", ALL),
        Err(PackError::NoSuchTown)
    );
}

#[test]
fn what_is_asked_has_limits() {
    let mut draft = draft();
    draft.areas[2].streets = (0..500)
        .map(|n| street(&format!("Road {n}"), "X3"))
        .collect();
    let pack = Pack::read(&write(&draft).expect("written")).expect("read");
    let elm = Scope::Town(id(&pack, "Elm"));
    let all = Page {
        skip: 0,
        rows: usize::MAX,
    };
    let found = pack.streets(elm, "", all).expect("streets");
    assert_eq!((found.rows.len(), found.total), (MOST_ROWS, 500));
    let past = Page {
        skip: usize::MAX,
        rows: 5,
    };
    assert!(pack
        .streets(elm, "", past)
        .expect("streets")
        .rows
        .is_empty());
    let long = "a".repeat(MOST_TEXT + 1);
    assert_eq!(pack.towns(&long, ALL), Err(PackError::TextTooLong));
    assert_eq!(pack.streets(elm, &long, ALL), Err(PackError::TextTooLong));
}

/// The same places in another order are the same file.
#[test]
fn the_order_they_came_in_does_not_matter() {
    let one = draft();
    let mut other = one.clone();
    other.areas.reverse();
    other.towns.reverse();
    for town in &mut other.towns {
        for area in &mut town.areas {
            *area = 2 - *area;
        }
    }
    for area in &mut other.areas {
        area.streets.reverse();
    }
    assert_eq!(write(&one), write(&other));
}

#[test]
fn nor_does_it_with_door_numbers() {
    let one = numbered();
    let mut other = one.clone();
    other.areas.reverse();
    other.towns.reverse();
    other.words.reverse();
    for town in &mut other.towns {
        for area in &mut town.areas {
            *area = 2 - *area;
        }
    }
    for area in &mut other.areas {
        area.streets.reverse();
        area.known_as.reverse();
        area.postcodes.reverse();
        for street in &mut area.streets {
            street.postcodes.reverse();
            for code in &mut street.postcodes {
                code.doors.reverse();
            }
        }
    }
    assert_eq!(write(&one), write(&other));
}

fn numbered_pack() -> Pack {
    let bytes = write(&numbered()).expect("written");
    assert_eq!(bytes[7], 2);
    Pack::read(&bytes).expect("read")
}

fn a_street(pack: &Pack, text: &str) -> StreetId {
    let scope = Scope::Town(id(pack, "Oldport"));
    let found = pack.streets(scope, text, ALL).expect("streets");
    assert_eq!(found.total, 1, "{text}");
    found.rows[0].id
}

#[test]
fn a_street_has_its_doors_and_their_postcodes() {
    let pack = numbered_pack();
    assert!(pack.has_doors());
    let olmo = a_street(&pack, "olmo");
    let doors = |text| -> Vec<(String, String)> {
        let found = pack.doors(olmo, text, ALL).expect("doors");
        assert_eq!(found.total, found.rows.len());
        let rows = found.rows.into_iter();
        rows.map(|door| (door.number, door.postcode.unwrap_or_default()))
            .collect()
    };
    let numbers = |text| -> Vec<String> { doors(text).into_iter().map(|door| door.0).collect() };
    // The street was there twice: both have a part of its doors.
    assert_eq!(
        numbers(""),
        ["1", "2", "3", "10", "12", "12 A", "12 B", "120"]
    );
    // One number with two postcodes is one row, and does not say either.
    assert_eq!(
        doors("12"),
        [
            ("12".into(), String::new()),
            ("12 A".into(), "1000-300".into()),
            ("12 B".into(), "1000-300".into()),
            ("120".into(), "1000-300".into()),
        ]
    );
    // They are listed for the member to pick.
    let listed = |of, text| -> Vec<(String, String)> {
        let found = pack.postcodes(of, text, ALL).expect("postcodes");
        assert_eq!(found.total, found.rows.len());
        let rows = found.rows.into_iter();
        rows.map(|row| (row.postcode, row.home.area_name.to_owned()))
            .collect()
    };
    let beach = |code: &str| (code.to_owned(), "Beach".to_owned());
    let both = [beach("1000-004"), beach("1000-300")];
    assert_eq!(listed(PostcodesOf::Door(olmo, "12"), ""), both);
    assert_eq!(listed(PostcodesOf::Street(olmo), ""), both);
    assert_eq!(listed(PostcodesOf::Street(olmo), "10003"), both[1..]);
    assert_eq!(listed(PostcodesOf::Door(olmo, "12 a"), ""), both[1..]);
    assert!(listed(PostcodesOf::Door(olmo, "13"), "").is_empty());
    let (name, home) = pack.street(olmo).expect("street");
    assert_eq!(
        (name, home.area_name, home.place, home.within),
        ("Rua de Dr. Olmo", "Beach", "Oldport", "")
    );
    for typed in ["12a", "12 A", " 12-a"] {
        assert_eq!(numbers(typed), ["12 A"], "{typed}");
    }
    assert!(numbers("99").is_empty());
    assert_eq!(
        pack.street_postcodes(olmo),
        Ok(vec!["1000-004".into(), "1000-300".into()])
    );
    // A street with a postcode and no numbers, and one with neither.
    let maio = a_street(&pack, "1 maio");
    assert_eq!(pack.street_postcodes(maio), Ok(vec!["1000-777".into()]));
    assert_eq!(pack.doors(maio, "", ALL).expect("doors").total, 0);
    let bare = a_street(&pack, "abbey");
    assert_eq!(pack.street_postcodes(bare), Ok(Vec::new()));
    // In another area, with other than one letter after the digits.
    let scope = Scope::Town(id(&pack, "Elm"));
    let eglise = pack.streets(scope, "eglise", ALL).expect("streets").rows[0].id;
    let found = pack.doors(eglise, "7", ALL).expect("doors");
    assert_eq!(found.rows[0].number, "7 BIS");
    assert_eq!(found.rows[0].postcode.as_deref(), Some("9999-999"));
    let page = Page { skip: 1, rows: 2 };
    let found = pack.doors(olmo, "", page).expect("doors");
    assert_eq!((found.rows.len(), found.total), (2, 8));
    assert_eq!(found.rows[0].number, "2");
}

#[test]
fn an_area_has_the_postcodes_of_what_has_no_street() {
    let pack = numbered_pack();
    let own = |town: &str, area: &str| {
        let found = pack.areas(id(&pack, town), area, ALL).expect("areas");
        pack.area_postcodes(found.rows[0].id)
    };
    assert_eq!(
        own("Oldport", "beach"),
        Ok(vec!["1000-001".into(), "1000-020".into()])
    );
    assert_eq!(own("Oldport", "north"), Ok(Vec::new()));
    assert_eq!(pack.area_postcodes(AreaId(3)), Err(PackError::NoSuchArea));
    let none = StreetId(99);
    assert_eq!(pack.street_postcodes(none), Err(PackError::NoSuchStreet));
    assert_eq!(pack.doors(none, "", ALL), Err(PackError::NoSuchStreet));
    let long = "1".repeat(MOST_TEXT + 1);
    let street = a_street(&pack, "olmo");
    assert_eq!(pack.doors(street, &long, ALL), Err(PackError::TextTooLong));
}

/// Two areas of one town have a street of one name: a number of both, with
/// two postcodes, is certain in neither.
#[test]
fn a_door_is_shared_with_the_same_street_of_another_area() {
    let mut draft = numbered();
    let mut other = street("Rua de Dr. Olmo", "1000");
    other.postcodes = vec![doors(1_000_555, &["2"]), doors(1_000_300, &["10"])];
    draft.areas[0].streets.push(other);
    let pack = Pack::read(&write(&draft).expect("written")).expect("read");
    let beach = pack
        .areas(id(&pack, "Oldport"), "beach", ALL)
        .expect("areas");
    let scope = Scope::Area(beach.rows[0].id);
    let olmo = pack.streets(scope, "olmo", ALL).expect("streets").rows[0].id;
    let found = pack.doors(olmo, "", ALL).expect("doors");
    let shared: Vec<&str> = found
        .rows
        .iter()
        .filter(|door| door.postcode.is_none())
        .map(|door| door.number.as_str())
        .collect();
    // Number 10 is on both under one postcode, which is certain.
    assert_eq!(shared, ["2", "12"]);
    // Its own first, then the other area's, which says so.
    let two = pack.postcodes(PostcodesOf::Door(olmo, "2"), "", ALL);
    let two: Vec<(String, &str)> = two
        .expect("postcodes")
        .rows
        .into_iter()
        .map(|row| (row.postcode, row.home.area_name))
        .collect();
    let own = ("1000-300".to_owned(), "Beach");
    assert_eq!(two, [own, ("1000-555".to_owned(), "North End")]);
}

/// Without a street there are the postcodes of an area, or of all of a town.
#[test]
fn addresses_without_a_street_have_the_postcodes_of_their_area() {
    let mut draft = numbered();
    draft.areas[0].postcodes = vec![1_000_010];
    let pack = Pack::read(&write(&draft).expect("written")).expect("read");
    assert_eq!(pack.areas_are(), AreaKind::Parish);
    let oldport = id(&pack, "Oldport");
    let codes = |scope, text| -> Vec<(String, String)> {
        let found = pack.postcodes(PostcodesOf::NoStreet(scope), text, ALL);
        let rows = found.expect("postcodes").rows.into_iter();
        rows.map(|row| {
            (
                row.postcode,
                format!("{} {}", row.home.area_name, row.home.place),
            )
        })
        .collect()
    };
    let beach = |code: &str| (code.to_owned(), "Beach Oldport".to_owned());
    let north = ("1000-010".to_owned(), "North End Oldport".to_owned());
    let all = [beach("1000-001"), north, beach("1000-020")];
    assert_eq!(codes(Scope::Town(oldport), ""), all);
    assert_eq!(codes(Scope::Town(oldport), "1000-02"), all[2..]);
    let page = Page { skip: 2, rows: 1 };
    let of = PostcodesOf::NoStreet(Scope::Town(oldport));
    let found = pack.postcodes(of, "", page).expect("postcodes");
    assert_eq!((found.rows.len(), found.total), (1, 3));
    for wrong in [Scope::Area(AreaId(99)), Scope::Town(TownId(99))] {
        assert!(pack
            .postcodes(PostcodesOf::NoStreet(wrong), "", ALL)
            .is_err());
    }
    // The first version has none, and calls its areas nothing special.
    let first = self::pack();
    let scope = Scope::Town(id(&first, "Oldport"));
    let none = first.postcodes(PostcodesOf::NoStreet(scope), "", ALL);
    assert_eq!(none.expect("postcodes").total, 0);
    assert_eq!(first.areas_are(), AreaKind::Area);
}

/// A pack of the first version answers that it has none.
#[test]
fn a_pack_without_doors_says_so() {
    let pack = pack();
    assert!(!pack.has_doors());
    let abbey = a_street(&pack, "abbey");
    assert_eq!(pack.street_postcodes(abbey), Ok(Vec::new()));
    assert_eq!(pack.doors(abbey, "", ALL).expect("doors").total, 0);
    assert_eq!(pack.area_postcodes(AreaId(0)), Ok(Vec::new()));
    assert_eq!(
        pack.street_postcodes(StreetId(99)),
        Err(PackError::NoSuchStreet)
    );
}

#[test]
fn an_area_is_found_by_all_of_its_names() {
    let pack = numbered_pack();
    let oldport = id(&pack, "Oldport");
    let area = |text| {
        let found = pack.areas(oldport, text, ALL).expect("areas");
        assert_eq!(found.total, 1, "{text}");
        found.rows[0]
    };
    for (text, by) in [
        ("beach", ""),
        ("dunes", "Dunes"),
        ("low", "Low Sands"),
        ("union", "Union of Beach and Dunes"),
    ] {
        assert_eq!((area(text).name, area(text).found_by), ("Beach", by));
        assert_eq!(area(text).official_name, "Union of Beach and Dunes");
    }
    // And in the first box, after what has the name itself.
    let found = pack.towns("dunes", ALL).expect("towns");
    let rows: Vec<_> = found.rows.iter().map(|t| (t.name, t.found_by)).collect();
    assert_eq!(rows, [("Beach", "Dunes")]);
}

/// The larger place only has the name in its long one: the small one is it.
#[test]
fn a_places_own_name_comes_before_another_ones_long_name() {
    let streets = |n: usize| (0..n).map(|n| street(&format!("Road {n}"), "X")).collect();
    let mut draft = draft();
    draft.areas = vec![
        area("Harbour", "", "Port", streets(50)),
        area("Dunes", "", "Port", streets(5)),
    ];
    for area in &mut draft.areas {
        area.official_name = "Union of Harbour and Dunes".into();
    }
    draft.towns = vec![
        town("Port", "", Kind::District, vec![0, 1]),
        town("Harbour", "Port", Kind::Suburb, vec![0]),
        town("Dunes", "Port", Kind::Suburb, vec![1]),
    ];
    let pack = Pack::read(&write(&draft).expect("written")).expect("read");
    assert_eq!(towns(&pack, "dunes"), ["Dunes", "Harbour"]);
}

#[test]
fn small_words_and_short_forms_do_not_matter() {
    let pack = numbered_pack();
    for text in [
        "rua dr olmo",
        "Rua do Doutor Olmo",
        "rua doutor de olmo",
        "rua dout",
    ] {
        a_street(&pack, text);
    }
    for text in ["rua 1 de maio", "1º de maio", "rua 1 maio"] {
        a_street(&pack, text);
    }
}

#[test]
fn what_cannot_be_written_is_refused() {
    let with = |change: fn(&mut Draft)| {
        let mut draft = draft();
        change(&mut draft);
        write(&draft).err()
    };
    let name = |text: &str| Some(WriteError::Name(text.into()));
    assert_eq!(with(|d| d.areas[0].name = String::new()), name(""));
    assert_eq!(with(|d| d.towns[0].name = "a\nb".into()), name("a\nb"));
    let turned = "a\u{202e}b";
    assert_eq!(
        with(|d| d.areas[0].place = "a\u{202e}b".into()),
        name(turned)
    );
    assert_eq!(
        with(|d| d.towns[0].areas = vec![9]),
        Some(WriteError::NoSuchArea)
    );
    let with = |change: fn(&mut Draft)| {
        let mut draft = numbered();
        change(&mut draft);
        write(&draft).err()
    };
    let code = |text: &str| Some(WriteError::Postcode(text.into()));
    assert_eq!(
        with(|d| d.areas[0].postcodes = vec![10_000_000]),
        code("10000000")
    );
    assert_eq!(with(|d| d.postcodes = String::new()), code("1000300"));
    assert_eq!(with(|d| d.postcodes = "0001".into()), code("0001"));
    assert_eq!(with(|d| d.postcodes = "AB".into()), code("AB"));
    let word = |text: &str| Some(WriteError::Word(text.into()));
    for (one, read_as, bad) in [
        ("De", "", "De"),
        ("a b", "", "a b"),
        ("x", "Y", "x"),
        ("de", "x", "de"),
    ] {
        let mut draft = numbered();
        draft.words.push((one.into(), read_as.into()));
        assert_eq!(write(&draft).err(), word(bad));
    }
    assert_eq!(
        with(|d| d.areas[2].streets[0].postcodes[0].doors[0].number = 1 << 30),
        Some(WriteError::Door(1 << 30))
    );
}

/// Characters that show nothing would make two names look the same.
#[test]
fn a_name_with_characters_nobody_sees_is_refused() {
    for unseen in ['\u{e0041}', '\u{3164}', '\u{180e}', '\u{115f}', '\u{ffa0}'] {
        let mut draft = draft();
        draft.areas[0].streets[0].name = format!("Mill{unseen} Lane");
        assert!(
            matches!(write(&draft), Err(WriteError::Name(_))),
            "{unseen:?}"
        );
    }
}

/// The long texts of the pack's own statements are no names.
#[test]
fn a_file_with_a_statement_or_nothing_for_a_name_is_refused() {
    let mut draft = draft();
    draft.info.notice = "x\n".repeat(1_000);
    let bytes = write(&draft).expect("written");
    let number = |at: usize| {
        let bytes = bytes[at..at + 4].try_into().expect("four bytes");
        u32::from_le_bytes(bytes) as usize
    };
    // As the format's table says: what comes before the first town.
    let info = 8 + 8 * 4 + 4 * number(8) + number(12);
    let town = info + 6 * 4 + 4 * number(16);
    let with = |at: usize, text: [u8; 4]| {
        let mut other = bytes.clone();
        other[at..at + 4].copy_from_slice(&text);
        Pack::read(&other).err()
    };
    let notice = bytes[info + 12..info + 16].try_into().expect("four bytes");
    let refused = |error| matches!(error, Some(PackError::Damaged(_)));
    // Its name and where it is.
    assert!(refused(with(town, notice)) && refused(with(town + 8, notice)));
    assert!(refused(with(town, [0; 4])));
    assert_eq!(with(town + 8, [0; 4]), None);
}

#[test]
fn only_the_expected_file_is_read() {
    let bytes = write(&draft()).expect("written");
    let digest = Pack::digest(&bytes);
    assert_eq!(digest.len(), 64);
    assert!(Pack::read_expected(&bytes, &digest).is_ok());
    let mut other = bytes.clone();
    other[60] ^= 1;
    assert_eq!(
        Pack::read_expected(&other, &digest).err(),
        Some(PackError::WrongDigest)
    );
}

#[test]
fn another_file_or_a_cut_one_is_an_error() {
    let bytes = write(&draft()).expect("written");
    assert_eq!(Pack::read(b"").err(), Some(PackError::NotAPack));
    assert_eq!(
        Pack::read(b"SQLite format 3\0").err(),
        Some(PackError::NotAPack)
    );
    for (bytes, other) in [(&bytes, 2), (&write(&numbered()).expect("written"), 1)] {
        let mut newer = bytes.clone();
        newer[7] = 3;
        assert_eq!(Pack::read(&newer).err(), Some(PackError::NotAPack));
        // One version is not taken for the other.
        newer[7] = other;
        assert!(Pack::read(&newer).is_err());
        for cut in 0..bytes.len() {
            assert!(Pack::read(&bytes[..cut]).is_err(), "{cut}");
        }
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(Pack::read(&longer).is_err());
    }
    assert_eq!(
        Pack::read(&vec![0; MOST_BYTES + 1]).err(),
        Some(PackError::TooLarge)
    );
}

/// Every byte changed to a few values: an error, or a pack that still
/// answers without a panic.
#[test]
fn a_damaged_file_never_panics() {
    for draft in [draft(), numbered()] {
        let bytes = write(&draft).expect("written");
        let mut refused = 0;
        for at in 0..bytes.len() {
            for value in [0, 1, 0x7f, 0x80, 0xff, bytes[at].wrapping_add(1)] {
                let mut damaged = bytes.clone();
                damaged[at] = value;
                let Ok(pack) = Pack::read(&damaged) else {
                    refused += 1;
                    continue;
                };
                for n in 0..5 {
                    let _ = pack.towns("oldport", ALL);
                    let _ = pack.towns("dunes", ALL);
                    let _ = pack.areas(TownId(n), "e", ALL);
                    let _ = pack.streets(Scope::Town(TownId(n)), "r", ALL);
                    let _ = pack.streets(Scope::Area(AreaId(n)), "", ALL);
                }
                // What was read answers: nothing in it is found damaged later.
                for n in 0..20 {
                    let none = Err(PackError::NoSuchStreet);
                    let doors = pack.doors(StreetId(n), "1", ALL).map(|_| ());
                    assert!(doors.is_ok() || doors == none);
                    let codes = pack.street_postcodes(StreetId(n)).map(|_| ());
                    let _ = pack.street(StreetId(n));
                    let door = PostcodesOf::Door(StreetId(n), "12");
                    let open = PostcodesOf::NoStreet(Scope::Area(AreaId(n)));
                    let town = PostcodesOf::NoStreet(Scope::Town(TownId(n)));
                    for of in [PostcodesOf::Street(StreetId(n)), door, open, town] {
                        let _ = pack.postcodes(of, "", ALL);
                    }
                    assert!(codes.is_ok() || codes == none);
                    let codes = pack.area_postcodes(AreaId(n)).map(|_| ());
                    assert!(codes.is_ok() || codes == Err(PackError::NoSuchArea));
                }
            }
        }
        assert!(refused > bytes.len());
    }
}

/// Nor may the second version's names be such: what is not seen is refused in
/// each of them.
#[test]
fn no_name_of_the_second_version_has_characters_nobody_sees() {
    type Change = fn(&mut Draft);
    let changes: [Change; 3] = [
        |draft| draft.areas[0].official_name = "Beach\u{e0041}".into(),
        |draft| draft.areas[0].known_as.push("Strand\u{3164}".into()),
        |draft| {
            let doors = &mut draft.areas[2].streets[0].postcodes[0].doors;
            doors[0].suffix = "A\u{180e}".into();
        },
    ];
    for (n, change) in changes.into_iter().enumerate() {
        let mut draft = numbered();
        change(&mut draft);
        assert!(write(&draft).is_err(), "{n}");
    }
}

/// The second version's own tables, each with one thing wrong.
#[test]
fn a_table_that_does_not_fit_the_others_is_refused() {
    let bytes = write(&numbered()).expect("written");
    let number = |at: usize| {
        let four = bytes[at..at + 4].try_into().expect("four");
        u32::from_le_bytes(four) as usize
    };
    // From the end: the numbers, then for three areas where each ends, three
    // suffixes, and two known names.
    let sum = (0..bytes.len() - 45).find(|at| {
        [number(*at), number(at + 4), number(at + 8)] == [4, 2, 3]
            && at + 24 + 4 * 8 + 4 * 3 + 8 * 2 + 4 * 3 + 4 * 3 + number(at + 12) == bytes.len()
    });
    let details = number(sum.expect("the counts") + 12);
    let ends = bytes.len() - details - 12;
    let (suffixes, known) = (ends - 12, ends - 12 - 16);
    let damaged = |change: &dyn Fn(&mut Vec<u8>)| {
        let mut bytes = bytes.clone();
        change(&mut bytes);
        Pack::read(&bytes).err()
    };
    let wrong = |what| Some(PackError::Damaged(what));
    let put = |at: usize, n: u8| move |bytes: &mut Vec<u8>| bytes[at] = n;
    assert_eq!(damaged(&put(known, 3)), wrong("an area is missing"));
    let kind = sum.expect("the counts") + 20;
    assert_eq!(bytes[kind], 1);
    assert_eq!(damaged(&put(kind, 2)), wrong("its areas are of no kind"));
    let turned = |bytes: &mut Vec<u8>| bytes[known..known + 16].rotate_left(8);
    assert_eq!(damaged(&turned), wrong("the known names are out of order"));
    let none = |at: usize| move |bytes: &mut Vec<u8>| bytes[at..at + 4].fill(0);
    assert_eq!(damaged(&none(known + 4)), wrong("a name is empty"));
    // The notice, which has two lines, is no name.
    let info = 8 + 8 * 4 + 4 * number(8) + number(12);
    let notice: [u8; 4] = bytes[info + 12..info + 16].try_into().expect("four");
    let official = known - 12;
    for at in [official, suffixes] {
        let long = |bytes: &mut Vec<u8>| bytes[at..at + 4].copy_from_slice(&notice);
        assert_eq!(damaged(&long), wrong("a name is too long"), "{at}");
    }
    assert_eq!(damaged(&none(suffixes)), wrong("a name is empty"));
    // The first area takes the start of the second one's numbers.
    let first = bytes[ends];
    assert_eq!(
        damaged(&put(ends, first + 1)),
        wrong("a number belongs to no street")
    );
}

/// Counts that promise more than the file has are refused before anything is
/// allocated for them.
#[test]
fn a_count_larger_than_the_file_is_refused() {
    let bytes = write(&numbered()).expect("written");
    let run = bytes.len() - 60..bytes.len();
    for at in (8..40).chain(run) {
        let mut damaged = bytes.clone();
        let end = (at + 5).min(damaged.len());
        damaged[at..end].copy_from_slice(&[0xff, 0xff, 0xff, 0xff, 0x0f][..end - at]);
        assert!(Pack::read(&damaged).is_err(), "{at}");
    }
}

/// The files of the first version are pinned by their digest, so what makes
/// one must not change by a byte.
#[test]
fn a_pack_without_numbers_is_still_the_first_version() {
    let bytes = write(&draft()).expect("written");
    assert_eq!(bytes[7], 1);
    let digest = "f849a9c34efa3246ce280a19f13403259d75c0d0625fb020b89c6677dae42e22";
    assert_eq!(Pack::digest(&bytes), digest);
}

/// "2-4" is two numbers, and no other door: neither 24 nor one that begins
/// with it.
#[test]
fn two_numbers_are_never_read_as_one() {
    let mut draft = numbered();
    let mut range = street("Rua Nova", "1000");
    range.postcodes = vec![doors(1_000_300, &["24", "240", "1214", "12 A", "3 AB"])];
    draft.areas[1].streets.push(range);
    let pack = Pack::read(&write(&draft).expect("written")).expect("read");
    let nova = a_street(&pack, "rua nova");
    let numbers = |text| -> Vec<String> {
        let found = pack.doors(nova, text, ALL).expect("doors").rows;
        found.into_iter().map(|door| door.number).collect()
    };
    for text in ["2-4", "2/4", "2 4", "12-14", "12 14", "12 A 1", "1-2A"] {
        assert!(numbers(text).is_empty(), "{text}");
        let of = PostcodesOf::Door(nova, text);
        assert_eq!(pack.postcodes(of, "", ALL).expect("codes").total, 0);
    }
    for text in ["12A", "12 A", "12-a", " 12 a "] {
        assert_eq!(numbers(text), ["12 A"], "{text}");
        let of = PostcodesOf::Door(nova, text);
        assert_eq!(pack.postcodes(of, "", ALL).expect("codes").total, 1);
    }
    assert_eq!(numbers("24"), ["24", "240"]);
    assert_eq!(numbers("3a"), ["3 AB"]);
    // A postcode is one number however it is typed.
    for text in ["1000-3", "10003", "1000 300"] {
        let of = PostcodesOf::Street(nova);
        assert_eq!(pack.postcodes(of, text, ALL).expect("codes").total, 1);
    }
}

/// Two ways of writing one name, each in its own area, may be one street:
/// neither has a sure postcode.
#[test]
fn a_street_is_the_same_with_and_without_its_small_words() {
    let mut draft = numbered();
    for (area, name, code) in [(1, "Rua do Porto", 1_000_300), (2, "Rua Porto", 1_000_777)] {
        let mut own = street(name, "1000");
        own.postcodes = vec![doors(code, &["1"])];
        draft.areas[area].place = "Oldport".into();
        draft.areas[area].streets.push(own);
    }
    let pack = Pack::read(&write(&draft).expect("written")).expect("read");
    let mut names = Vec::new();
    for area in 0..3 {
        let found = pack.streets(Scope::Area(AreaId(area)), "porto", ALL);
        for street in found.expect("streets").rows {
            names.push(street.name);
            assert!(street.twice, "{street:?}");
            let door = &pack.doors(street.id, "1", ALL).expect("doors").rows[0];
            assert_eq!(door.postcode, None, "{door:?}");
            let of = PostcodesOf::Street(street.id);
            assert_eq!(pack.postcodes(of, "", ALL).expect("codes").total, 2);
        }
    }
    names.sort_unstable();
    assert_eq!(names, ["Rua Porto", "Rua do Porto"]);
}

/// A town with a part of its own name is still the only town of that name.
#[test]
fn a_parish_of_a_towns_name_does_not_make_two_towns() {
    let mut draft = numbered();
    let mut alone = area("Pinhal", "", "Pinhal", vec![street("Rua Sol", "1000")]);
    alone.streets[0].postcodes = vec![doors(1_000_300, &["1"])];
    draft.areas.push(alone);
    let last = draft.areas.len() - 1;
    draft
        .towns
        .push(town("Pinhal", "Shire", Kind::District, vec![last]));
    draft
        .towns
        .push(town("Pinhal", "Pinhal", Kind::Suburb, vec![last]));
    let within = |draft: &Draft| {
        let pack = Pack::read(&write(draft).expect("written")).expect("read");
        let rows = pack.towns("pinhal", ALL).expect("towns").rows;
        assert!(rows.iter().all(|town| town.same_name));
        let of = Scope::Town(rows[0].id);
        let street = &pack.streets(of, "sol", ALL).expect("streets").rows[0];
        assert_eq!(
            pack.street(street.id).expect("street").1.within,
            street.within
        );
        street.within.to_owned()
    };
    assert_eq!(within(&draft), "");
    // Where areas are not parishes, all are towns, as before.
    draft.areas_are = AreaKind::Area;
    assert_eq!(within(&draft), "Shire");
}

/// A list where one area has the same name thousands of times takes no
/// longer than reading it a few times.
#[test]
fn many_streets_of_one_name_are_read_once() {
    let streets = (0..12_000).map(|n| {
        let mut own = street("Rua A", &n.to_string());
        own.postcodes = vec![doors(1, &["1"])];
        own
    });
    let draft = Draft {
        postcodes: "000".into(),
        areas: vec![area("A", "", "T", streets.collect())],
        ..numbered_info()
    };
    let pack = Pack::read(&write(&draft).expect("written")).expect("read");
    let start = std::time::Instant::now();
    let found = pack.doors(StreetId(5), "", ALL).expect("doors");
    let of = PostcodesOf::Door(StreetId(5), "1");
    let codes = pack.postcodes(of, "", ALL).expect("codes");
    assert_eq!((found.total, codes.total), (1, 1));
    assert!(start.elapsed().as_millis() < 1_500, "{:?}", start.elapsed());
}

fn numbered_info() -> Draft {
    Draft {
        info: draft().info,
        ..Draft::default()
    }
}

/// How a postcode is written is a name like any other: short, on one line.
#[test]
fn a_pattern_as_long_as_a_statement_is_refused() {
    let mut draft = numbered();
    draft.info.notice = format!("0000-000{}\nmore", "y".repeat(2_000));
    let mut bytes = write(&draft).expect("written");
    // The statement's and the pattern's places in the table of texts.
    let number = |bytes: &[u8], at: usize| {
        u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four")) as usize
    };
    let [texts, text_bytes, codes, towns, town_areas, areas, streets, others] =
        [8, 12, 16, 20, 24, 28, 32, 36].map(|at| number(&bytes, at));
    let info = 40 + texts * 4 + text_bytes;
    let notice = number(&bytes, info + 12) as u32;
    let tables = codes * 4 + towns * 24 + town_areas * 4 + areas * 20 + streets * 6 + others * 8;
    let pattern = info + 24 + tables + 16;
    bytes[pattern..pattern + 4].copy_from_slice(&notice.to_le_bytes());
    let error = Pack::read(&bytes).err().expect("refused");
    assert_eq!(error, PackError::Damaged("a name is too long"));
}
