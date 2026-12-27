//! What every list keeps to, asked through the shell's own routes, over a
//! made-up country; and the build step that puts the lists in the app.

use super::built::{build, entries, Entry, SOURCE};
use super::*;
use crate::address::{Country, Decision, Limits, LookupSwitch, Lookups, LOOKUP_PATH};
use place_pack::{
    write, AreaKind, Draft, DraftArea, DraftDoor, DraftPostcode, DraftStreet, DraftTown, Info, Kind,
};
use std::io::Write as _;

const SHARED: &str = "Church Road";

fn street(name: &str, code: &str) -> DraftStreet {
    DraftStreet {
        name: name.into(),
        code: code.into(),
        ..DraftStreet::default()
    }
}

fn area(name: &str, place: &str, streets: Vec<DraftStreet>) -> DraftArea {
    DraftArea {
        name: name.into(),
        code: "X1".into(),
        place: place.into(),
        streets,
        ..DraftArea::default()
    }
}

fn town(name: &str, within: &str, code: &str, areas: Vec<usize>) -> DraftTown {
    DraftTown {
        name: name.into(),
        within: within.into(),
        code: code.into(),
        other_name: String::new(),
        kind: Kind::Town,
        areas,
    }
}

fn file(version: &str) -> Vec<u8> {
    let mut lane = street("Far Lane", "X2");
    lane.outside = true;
    write(&Draft {
        info: Info {
            country: "PT".into(),
            version: version.into(),
            credit: "Example Survey".into(),
            notice: "Contains example data.\nSecond line.".into(),
            licence: "Example Licence".into(),
            left_out: String::new(),
        },
        areas: vec![
            area("North End", "Oldport", vec![street(SHARED, "X1"), lane]),
            area(
                "Beach",
                "Oldport",
                vec![street(SHARED, "X2"), street(SHARED, "X1")],
            ),
            area("Elm", "Elm", vec![street("Eel Pie", "X3")]),
            area(
                "Long",
                "Long",
                (0..120)
                    .map(|n| street(&format!("Road {n:03}"), "X4"))
                    .collect(),
            ),
        ],
        towns: vec![
            town("Oldport", "", "X1", vec![0, 1, 2]),
            town("Elm", "Oldport", "X3", vec![2]),
            town("Elm", "Oldport", "X5", vec![2]),
            town("Long", "", "X4", vec![3]),
        ],
        ..Draft::default()
    })
    .expect("written")
}

/// A street with its numbers under each of its postcodes.
fn numbered(name: &str, postcodes: &[(u32, &[u32])]) -> DraftStreet {
    let door = |number: &u32| DraftDoor {
        number: *number,
        suffix: String::new(),
    };
    let code = |(code, doors): &(u32, &[u32])| DraftPostcode {
        code: *code,
        doors: doors.iter().map(door).collect(),
    };
    DraftStreet {
        postcodes: postcodes.iter().map(code).collect(),
        ..street(name, "1000")
    }
}

/// A country whose list has numbers and postcodes, and parishes for areas.
fn file_with_numbers() -> Vec<u8> {
    let mut beach = area(
        "Beach",
        "Oldport",
        vec![
            numbered(
                "Mill Lane",
                &[(1_000_001, &[2, 12, 120]), (1_000_002, &[12])],
            ),
            numbered("Far Lane", &[(1_000_003, &[7])]),
            numbered(SHARED, &[(1_000_004, &[1])]),
        ],
    );
    beach.known_as = vec!["Old Sands".into()];
    beach.postcodes = vec![1_000_009, 1_000_008];
    let north = area(
        "North End",
        "Oldport",
        vec![numbered(SHARED, &[(1_000_005, &[1, 3])])],
    );
    let far = area("Far", "Oldport", vec![street("Quay", "2000")]);
    let suburb = DraftTown {
        kind: Kind::Suburb,
        ..town("Beach", "Oldport", "1000", vec![0])
    };
    let district = |within: &str, areas| DraftTown {
        kind: Kind::District,
        ..town("Oldport", within, "", areas)
    };
    write(&Draft {
        info: Info {
            country: "PT".into(),
            version: "1".into(),
            credit: "Example Survey".into(),
            notice: "Contains example data.".into(),
            licence: "Example Licence".into(),
            left_out: String::new(),
        },
        areas: vec![beach, north, far],
        towns: vec![
            district("Shire", vec![0, 1]),
            district("Isle", vec![2]),
            suburb,
        ],
        postcodes: "0000-000".into(),
        areas_are: AreaKind::Parish,
        ..Draft::default()
    })
    .expect("written")
}

fn device_with_numbers() -> Arc<Lookups> {
    let bytes = file_with_numbers();
    device(Some("PT"), built_in(&bytes, &Pack::digest(&bytes)))
}

fn built_in(bytes: &[u8], sha256: &str) -> Lists {
    let mut packed = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    packed.write_all(bytes).expect("packed");
    Lists::over(Box::leak(Box::new([BuiltIn {
        country: "PT",
        size: bytes.len(),
        sha256: Box::leak(sha256.to_owned().into_boxed_str()),
        packed: Box::leak(packed.finish().expect("packed").into_boxed_slice()),
    }])))
}

fn lists(version: &str) -> Lists {
    let bytes = file(version);
    built_in(&bytes, &Pack::digest(&bytes))
}

/// A workspace with the maps turned off, in a country or in none.
struct In(Option<&'static str>);

#[async_trait::async_trait]
impl LookupSwitch for In {
    async fn decision(&self, _: Country) -> Decision {
        Decision::Off
    }
    async fn country(&self) -> Option<&'static str> {
        self.0
    }
}

/// A device with no maps at all, so whatever is answered came from the list.
fn device(country: Option<&'static str>, lists: Lists) -> Arc<Lookups> {
    Arc::new(Lookups::new(None, Arc::new(In(country)), Limits::DEFAULT, None).with_lists(lists))
}

async fn ask(device: &Arc<Lookups>, query: &str) -> (StatusCode, Value) {
    let path = if query.is_empty() {
        LOOKUP_PATH.to_owned()
    } else {
        format!("{LIST_PATH}?{query}")
    };
    let request = Request::builder().uri(path).body(Vec::new()).expect("uri");
    let answer = device.respond(&request).await;
    let body = serde_json::from_slice(answer.body()).expect("json");
    (answer.status(), body)
}

fn lines(body: &Value) -> Vec<String> {
    let rows = body["rows"].as_array().expect("rows").iter();
    let text = |row: &Value, key: &str| row[key].as_str().unwrap_or("-").to_owned();
    rows.map(|row| {
        format!(
            "{} | {} | {}",
            text(row, "title"),
            text(row, "line"),
            text(row, "leadsTo")
        )
    })
    .collect()
}

fn id(body: &Value, n: usize) -> String {
    body["rows"][n]["id"].as_str().expect("id").to_owned()
}

#[tokio::test]
async fn a_town_its_areas_and_their_streets() {
    let device = device(Some("PT"), lists("1"));
    let (_, state) = ask(&device, "").await;
    assert_eq!(
        state,
        json!({"available": false, "on": false, "lists": {
            "steps": ["town", "area", "street"],
            "country": "PT",
            "credit": "Example Survey",
            "statements": ["Contains example data.", "Second line."],
            "licence": "Example Licence",
            "minChars": 2,
        }})
    );
    let (status, towns) = ask(&device, "step=town&text=oldport").await;
    assert_eq!(status, StatusCode::OK);
    // Two of one name in one place are told apart by their code.
    assert_eq!(
        lines(&towns),
        [
            "Oldport |  | area",
            "Elm | Oldport, X3 | street",
            "Elm | Oldport, X5 | street"
        ]
    );
    assert_eq!(towns["rows"][0]["around"], false);
    assert_eq!(towns["rows"][1]["around"], true);
    let oldport = id(&towns, 0);
    let (_, areas) = ask(&device, &format!("step=area&under={oldport}")).await;
    assert_eq!(
        lines(&areas),
        [
            "Beach |  | street",
            "Elm |  | street",
            "North End |  | street"
        ]
    );
    let (_, streets) = ask(&device, &format!("step=street&under={}", id(&areas, 2))).await;
    assert_eq!(
        lines(&streets),
        ["Church Road |  | -", "Far Lane | North End | -"]
    );
    assert_eq!(streets["rows"][1]["near"], true);
    assert_eq!(streets["rows"][0]["id"], Value::Null);
    assert_eq!(
        streets["rows"][0]["place"],
        json!({"street": SHARED, "locality": "Oldport", "region": "", "country": "PT", "district": "X1", "shared": true, "twice": true})
    );
    // All of the town, with each street's area, and its code beside another
    // of its name there.
    let (_, whole) = ask(&device, &format!("step=street&under={oldport}&text=church")).await;
    assert_eq!(
        lines(&whole),
        [
            "Church Road | Beach, Oldport, X1 | -",
            "Church Road | Beach, Oldport, X2 | -",
            "Church Road | North End, Oldport | -"
        ]
    );
}

/// A list with numbers goes on after the street: to its numbers, and to the
/// postcodes where a number has several.
#[tokio::test]
async fn a_street_with_numbers_leads_to_them_and_to_their_postcodes() {
    let device = device_with_numbers();
    let state = ask(&device, "").await.1;
    assert_eq!(
        state["lists"]["steps"],
        json!(["town", "area", "street", "number", "postcode"])
    );
    assert_eq!(state["lists"]["areas"], "parish");
    let towns = ask(&device, "step=town&text=oldport").await.1;
    assert_eq!(
        lines(&towns),
        [
            "Oldport | Shire | area",
            "Oldport | Isle | street",
            "Beach | Oldport | street"
        ]
    );
    let kinds = |n: usize| towns["rows"][n]["kind"].clone();
    assert_eq!(
        (kinds(0), kinds(2)),
        (json!("municipality"), json!("parish"))
    );
    let sands = ask(&device, "step=town&text=old%20sands").await.1;
    assert_eq!(sands["rows"][0]["title"], "Beach");
    assert_eq!(sands["rows"][0]["foundBy"], "Old Sands");
    assert_eq!(towns["rows"][0].get("foundBy"), None);

    let beach = id(&towns, 2);
    let streets = ask(&device, &format!("step=street&under={beach}")).await.1;
    assert_eq!(
        lines(&streets),
        [
            "Church Road | Beach, Oldport | number",
            "Far Lane | Beach, Oldport | number",
            "Mill Lane | Beach, Oldport | number"
        ]
    );
    assert_eq!(
        streets["rows"][2]["place"],
        json!({"street": "Mill Lane", "locality": "Oldport", "region": "Shire", "country": "PT",
            "district": "1000", "shared": false, "twice": false, "area": "Beach",
            "postcodes": ["1000-001", "1000-002"]})
    );
    let mill = id(&streets, 2);
    let numbers = ask(&device, &format!("step=number&under={mill}")).await.1;
    assert_eq!(numbers["total"], 3);
    assert_eq!(
        lines(&numbers),
        ["2 |  | -", "12 |  | postcode", "120 |  | -"]
    );
    let place = |number: &str, postcode: Option<&str>| {
        let mut place = json!({"street": "Mill Lane", "locality": "Oldport", "region": "Shire",
            "country": "PT", "district": "", "shared": false, "twice": false, "area": "Beach",
            "number": number});
        if let Some(postcode) = postcode {
            place["postcode"] = json!(postcode);
        }
        place
    };
    assert_eq!(numbers["rows"][0]["place"], place("2", Some("1000-001")));
    // One with several says none, and leads to them.
    assert_eq!(numbers["rows"][1]["place"], place("12", None));
    let twelve = id(&numbers, 1);
    let codes = ask(&device, &format!("step=postcode&under={twelve}"))
        .await
        .1;
    assert_eq!(
        lines(&codes),
        ["1000-001 | Beach | -", "1000-002 | Beach | -"]
    );
    assert_eq!(codes["rows"][1]["place"], place("12", Some("1000-002")));
    let begins = ask(&device, &format!("step=number&under={mill}&text=12"))
        .await
        .1;
    assert_eq!(begins["total"], 2);
    // All of a street, for a number it does not have.
    let codes = ask(&device, &format!("step=postcode&under={mill}")).await.1;
    assert_eq!(codes["total"], 2);
    assert_eq!(codes["rows"][0]["place"].get("number"), None);
    // The street goes on in another area, which its postcodes say.
    let church = id(&streets, 0);
    assert_eq!(streets["rows"][0]["place"]["twice"], true);
    let codes = ask(&device, &format!("step=postcode&under={church}"))
        .await
        .1;
    assert_eq!(
        lines(&codes),
        ["1000-004 | Beach | -", "1000-005 | North End | -"]
    );
}

/// An address without a street has one of the postcodes of its area.
#[tokio::test]
async fn an_area_leads_to_the_postcodes_of_what_has_no_street() {
    let device = device_with_numbers();
    let towns = ask(&device, "step=town&text=oldport").await.1;
    for (n, line) in [(0, "Beach"), (2, "")] {
        let under = id(&towns, n);
        let codes = ask(&device, &format!("step=postcode&under={under}"))
            .await
            .1;
        assert_eq!(
            lines(&codes),
            [
                format!("1000-008 | {line} | -"),
                format!("1000-009 | {line} | -")
            ]
        );
        assert_eq!(
            codes["rows"][0]["place"],
            json!({"street": "", "locality": "Oldport", "region": "Shire", "country": "PT",
                "district": "", "shared": false, "twice": false, "area": "Beach",
                "postcode": "1000-008"})
        );
    }
    let isle = id(&towns, 1);
    let (status, none) = ask(&device, &format!("step=postcode&under={isle}")).await;
    assert_eq!((status, &none["total"]), (StatusCode::OK, &json!(0)));
}

#[tokio::test]
async fn a_step_is_only_asked_under_a_row_that_leads_to_it() {
    let device = device_with_numbers();
    let towns = ask(&device, "step=town&text=oldport").await.1;
    let town = id(&towns, 0);
    let version = town.split('-').next().expect("version").to_owned();
    for query in [
        "step=number".to_owned(),
        "step=postcode".into(),
        format!("step=number&under={town}"),
        format!("step=street&under={version}-s0"),
        format!("step=area&under={version}-s0"),
        format!("step=number&under={version}-s99"),
        format!("step=number&under={version}-d0.1"),
        format!("step=postcode&under={version}-d0"),
        format!("step=postcode&under={version}-d99.1"),
        format!("step=postcode&under={version}-dx.1"),
    ] {
        let (status, body) = ask(&device, &query).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
        assert_eq!(body["code"], "address_lookup.list_invalid");
    }
    // A list without numbers has neither step.
    let without = self::device(Some("PT"), lists("1"));
    let town = id(&ask(&without, "step=town&text=long").await.1, 0);
    let streets = ask(&without, &format!("step=street&under={town}")).await.1;
    assert_eq!(streets["rows"][0]["id"], Value::Null);
    let version = town.split('-').next().expect("version").to_owned();
    for step in ["number", "postcode"] {
        let query = format!("step={step}&under={version}-s0");
        assert_eq!(ask(&without, &query).await.0, StatusCode::BAD_REQUEST);
    }
}

/// A name that is not the only one says so, and where its town is.
#[tokio::test]
async fn a_name_that_is_not_the_only_one_says_where_it_is() {
    let device = device(Some("PT"), lists("1"));
    let (_, one) = ask(&device, "step=town&text=elm").await;
    let (_, other) = ask(&device, "step=town&text=elm&skip=1").await;
    // The second page knows of the row on the first.
    assert_eq!(
        (lines(&one), lines(&other)),
        (
            vec![
                "Elm | Oldport, X3 | street".to_owned(),
                "Elm | Oldport, X5 | street".to_owned()
            ],
            vec!["Elm | Oldport, X5 | street".to_owned()]
        )
    );
    assert_eq!(one["rows"][0]["shared"], true);
    let (_, long) = ask(&device, "step=town&text=long").await;
    assert_eq!(long["rows"][0]["shared"], false);
    let under = id(&one, 0);
    let (_, streets) = ask(&device, &format!("step=street&under={under}")).await;
    assert_eq!(streets["rows"][0]["place"]["region"], "Oldport");
    assert_eq!(streets["rows"][0]["place"]["twice"], false);
}

#[tokio::test]
async fn a_long_list_comes_a_page_at_a_time() {
    let device = device(Some("PT"), lists("1"));
    let long = id(&ask(&device, "step=town&text=long").await.1, 0);
    let mut titles = Vec::new();
    for skip in [0, 50, 100, 150] {
        let (_, page) = ask(&device, &format!("step=street&under={long}&skip={skip}")).await;
        assert_eq!(page["total"], 120);
        titles.extend(lines(&page));
    }
    titles.dedup();
    assert_eq!(titles.len(), 120);
}

#[tokio::test]
async fn an_id_of_other_data_is_refused() {
    let newer = device(Some("PT"), lists("2"));
    let old = id(
        &ask(&device(Some("PT"), lists("1")), "step=town&text=oldport")
            .await
            .1,
        0,
    );
    let (status, body) = ask(&newer, &format!("step=area&under={old}")).await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("address_lookup.list_changed"))
    );
}

#[tokio::test]
async fn what_is_not_a_question_is_refused() {
    let device = device(Some("PT"), lists("1"));
    let town = id(&ask(&device, "step=town&text=oldport").await.1, 0);
    let version = town.split('-').next().expect("version").to_owned();
    for query in [
        "step=door".to_owned(),
        "text=oldport".into(),
        "step=area".into(),
        format!("step=town&under={town}"),
        format!("step=area&under={version}-a0"),
        format!("step=area&under={version}-t99"),
        format!("step=area&under={version}-t"),
        format!("step=area&under={version}-t-1"),
        "step=area&under=t0".into(),
        format!("step=street&under={version}-x0"),
        format!("step=area&under={town}&skip=-1"),
        format!("step=area&under={town}&skip=99999999999"),
    ] {
        let (status, body) = ask(&device, &query).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
        assert_eq!(body["code"], "address_lookup.list_invalid");
    }
    // Text no place has finds nothing, however it is made.
    let long = "x".repeat(5_000);
    for text in ["", "o", "%00", "%F0%9F%8F%A0", "%20%20", long.as_str()] {
        let (status, body) = ask(&device, &format!("step=town&text={text}")).await;
        assert_eq!(
            (status, &body["total"]),
            (StatusCode::OK, &json!(0)),
            "{text}"
        );
    }
}

/// No workspace or no country, a country with no list, a file that is not
/// the one the app was built with, and an app built without any.
#[tokio::test]
async fn without_a_list_there_are_no_steps() {
    let bytes = file("1");
    // A good list, and not the one the app names.
    let other = file("2");
    let digest = Pack::digest(&bytes);
    for device in [
        device(None, lists("1")),
        device(Some("FR"), lists("1")),
        device(Some("PT"), built_in(&other, &digest)),
        device(Some("PT"), built_in(&bytes[..40], &digest)),
        device(Some("PT"), Lists::over(&[])),
    ] {
        assert_eq!(ask(&device, "").await.1["lists"], Value::Null);
        let (status, body) = ask(&device, "step=town&text=oldport").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["code"], "address_lookup.no_list");
    }
}

fn entry(bytes: &[u8]) -> Entry {
    Entry {
        country: "PT".into(),
        file: "pt.places".into(),
        size: bytes.len() as u64,
        sha256: Pack::digest(bytes),
    }
}

#[test]
fn a_build_takes_only_the_list_that_is_named() {
    let folder = tempfile::tempdir().expect("folder");
    let out = tempfile::tempdir().expect("out");
    let source = || std::fs::read_to_string(out.path().join(SOURCE)).expect("source");
    let bytes = file("1");
    let named = [entry(&bytes)];
    // No folder: no list, and no failure.
    build(&named, None, out.path()).expect("built");
    assert_eq!(source(), "&[\n]\n");
    // A folder without the file, and one with another.
    assert!(build(&named, Some(folder.path()), out.path()).is_err());
    let put = |bytes: &[u8]| std::fs::write(folder.path().join("pt.places"), bytes).expect("put");
    put(&bytes[1..]);
    assert!(build(&named, Some(folder.path()), out.path()).is_err());
    put(&file("2"));
    let error = build(&named, Some(folder.path()), out.path()).expect_err("another");
    assert!(error.contains("SHA-256"), "{error}");
    put(&bytes);
    build(&named, Some(folder.path()), out.path()).expect("built");
    assert!(source().contains("country: \"PT\""), "{}", source());
}

#[test]
fn the_table_of_lists_is_checked() {
    let table = include_str!("../../place-lists.json");
    assert_eq!(entries(table).expect("table").len(), 1);
    let digest = "a".repeat(64);
    let list = |country: &str, file: &str, size: i64, sha256: &str| {
        json!({"lists": [{"country": country, "file": file, "size": size, "sha256": sha256}]})
            .to_string()
    };
    assert!(entries(&list("PT", "pt.places", 1, &digest)).is_ok());
    for bad in [
        list("pt", "pt.places", 1, &digest),
        list("PT", "../pt.places", 1, &digest),
        list("PT", "", 1, &digest),
        list("PT", "pt.places", 0, &digest),
        list("PT", "pt.places", 1, "abc"),
        "{}".into(),
        "".into(),
    ] {
        assert!(entries(&bad).is_err(), "{bad}");
    }
}

/// With `TAURI_PLACE_LISTS` set, the lists that went into this build open.
#[test]
fn the_lists_of_this_build_open() {
    for list in BUILT_IN {
        let pack = list.open().expect(list.country);
        assert_eq!(pack.info().country, list.country);
    }
}
