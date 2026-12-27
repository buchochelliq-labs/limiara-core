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
    }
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
    let mut newer = bytes.clone();
    newer[7] = 2;
    assert_eq!(Pack::read(&newer).err(), Some(PackError::NotAPack));
    for cut in 0..bytes.len() {
        assert!(Pack::read(&bytes[..cut]).is_err(), "{cut}");
    }
    let mut longer = bytes.clone();
    longer.push(0);
    assert!(Pack::read(&longer).is_err());
    assert_eq!(
        Pack::read(&vec![0; MOST_BYTES + 1]).err(),
        Some(PackError::TooLarge)
    );
}

/// Every byte changed to a few values: an error, or a pack that still
/// answers without a panic.
#[test]
fn a_damaged_file_never_panics() {
    let bytes = write(&draft()).expect("written");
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
                let _ = pack.areas(TownId(n), "e", ALL);
                let _ = pack.streets(Scope::Town(TownId(n)), "r", ALL);
                let _ = pack.streets(Scope::Area(AreaId(n)), "", ALL);
            }
        }
    }
    assert!(refused > bytes.len());
}
