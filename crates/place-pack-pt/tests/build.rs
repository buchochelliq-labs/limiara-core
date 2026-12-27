//! Made-up addresses, through the builder and back out of the pack.

mod common;

use common::{address, limits};
use place_pack::{write, Kind, Pack, Page, Scope, StreetId, TownId};
use place_pack_pt::source::Address;
use place_pack_pt::{BuildError, Builder, Report};

const ALL: Page = Page { skip: 0, rows: 200 };

fn addresses() -> Vec<Address> {
    let mut all = Vec::new();
    let mut add = |x: f64, street: &str, houses: &[&str], code: u32, locality: &str| {
        for house in houses {
            all.push(address(x, street, house, code, locality));
        }
    };
    // Olmeda. One street written in three ways, and one side of it has
    // another postcode.
    add(
        0.0,
        "R FLORES",
        &["1", "3", "5", "7", "9"],
        9900001,
        "OLMEDA",
    );
    add(0.0, "R DAS FLORES", &["11"], 9900001, "OLMEDA");
    add(0.0, "RUA FLORES", &["2", "4", "4A"], 9900002, "OLMEDA");
    add(0.0, "R FLORES VIVENDA SOL", &["13"], 9900001, "OLMEDA");
    // A house's name after the street's, without a word that says so.
    add(0.0, "R FLORES SOSSEGO", &["15"], 9900001, "OLMEDA");
    // And a street of its own that begins the same.
    add(
        0.0,
        "R FLORES NOVAS",
        &["1", "2", "3", "4", "5", "6"],
        9900003,
        "OLMEDA",
    );
    add(
        0.0,
        "R 1º DE MAIO",
        &["12", "LOTE 3", ""],
        9900004,
        "OLMEDA",
    );
    add(0.0, "AV DR S PEDRO VII", &["8"], 9900004, "OLMEDA");
    // As many as make a street, all with a house's name after it.
    add(
        0.0,
        "R LIMA VIVENDA LUA",
        &["1", "2", "3", "4"],
        9900004,
        "OLMEDA",
    );
    add(0.0, "LG CORAÇÃO", &["1", "2"], 9900004, "OLMEDA");
    add(0.0, "TV CORAÇÃO", &["1"], 9900004, "OLMEDA");
    add(0.0, "BC CORACAO", &["1"], 9900004, "OLMEDA");
    add(0.0, "OLHO D AGUA", &["1"], 9900004, "OLMEDA");
    add(0.0, "R OLHO D AGUA", &["1"], 9900004, "OLMEDA");
    add(0.0, "", &["7"], 9900009, "OLMEDA");
    // The merged parish, with the localities of both old ones, a slip, and
    // one that is only a neighbour's.
    let many: Vec<String> = (1..=40).map(|n| n.to_string()).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    add(2000.0, "R MAR", &many, 9910001, "PRAIAL ODA");
    add(2000.0, "R MAR", &many[..30], 9920001, "SANTA OLAIA");
    // One postcode is on both sides, mostly on one.
    add(2000.0, "R MAR", &["50"], 9910001, "SANTA OLAIA");
    add(2000.0, "R SAL", &["1"], 9910001, "PRAYAL");
    add(2000.0, "R SOL", &["1"], 9920001, "STA OLAYA");
    // The town's short form ends other localities too, so it is one.
    add(0.0, "R FLORES", &["3"], 9900001, "CABO ODA");
    add(0.0, "R FLORES", &["5"], 9900001, "SERRA ODA");
    // The other: its addresses all name the town.
    add(4000.0, "R MAR", &many, 9930001, "OLMEDA");
    add(4000.0, "R CIMA", &many[..25], 9930002, "FONTE SECA");
    add(6000.0, "R MAR", &["1"], 9940001, "VILA ALVA");
    add(8000.0, "R MAR", &["1"], 9950001, "CAROLA");
    all
}

/// Names that say whose home an address is. All of them are made up.
const HOMES: [&str; 9] = [
    "FAMILIA TESTE EXEMPLO",
    "R FLORES FAMILIA TESTE",
    "VIVENDA EXEMPLO TESTE",
    "QTA FAMÍLIA TESTE",
    "LUGAR HERDEIROS DE TESTE",
    "CASA DO TESTE",
    "MTE JOSÉ TESTE",
    "QTA SR TESTE",
    "R SEM NOME",
];

fn build(all: Vec<Address>) -> (Vec<u8>, Report) {
    let limits = limits();
    let mut builder = Builder::new(&limits, "2026-10").expect("release");
    for address in all {
        builder.add(address);
    }
    let (draft, report) = builder.finish().expect("built");
    (write(&draft).expect("written"), report)
}

fn pack(all: Vec<Address>) -> Pack {
    Pack::read(&build(all).0).expect("read")
}

fn town(pack: &Pack, text: &str, within: &str) -> TownId {
    let found = pack.towns(text, ALL).expect("towns");
    let mut rows = found.rows.iter();
    let row = rows.find(|town| town.within == within);
    row.unwrap_or_else(|| panic!("{text} in {within}: {found:?}"))
        .id
}

fn streets(pack: &Pack, town: TownId, text: &str) -> Vec<(String, StreetId)> {
    let found = pack.streets(Scope::Town(town), text, ALL).expect("streets");
    let rows = found.rows.iter();
    rows.map(|street| (street.name.to_owned(), street.id))
        .collect()
}

fn names(pack: &Pack, town: TownId, text: &str) -> Vec<String> {
    let rows = streets(pack, town, text).into_iter();
    rows.map(|row| row.0).collect()
}

fn doors(pack: &Pack, street: StreetId) -> Vec<String> {
    let found = pack.doors(street, "", ALL).expect("doors");
    let rows = found.rows.into_iter();
    rows.map(|door| format!("{} {}", door.number, door.postcode.unwrap_or_default()))
        .collect()
}

#[test]
fn one_street_written_in_many_ways_is_one() {
    let pack = pack(addresses());
    let olmeda = town(&pack, "olmeda", "Olmeda");
    let found = streets(&pack, olmeda, "flores");
    let shown: Vec<&str> = found.iter().map(|row| row.0.as_str()).collect();
    // With the small word, as one of its records has it.
    assert_eq!(shown, ["Rua das Flores", "Rua Flores Novas"]);
    assert_eq!(
        doors(&pack, found[0].1),
        [
            "1 9900-001",
            "2 9900-002",
            "3 9900-001",
            "4 9900-002",
            "4 A 9900-002",
            "5 9900-001",
            "7 9900-001",
            "9 9900-001",
            "11 9900-001",
            "13 9900-001",
            "15 9900-001",
        ]
    );
}

#[test]
fn names_are_read_and_never_completed() {
    let pack = pack(addresses());
    let olmeda = town(&pack, "olmeda", "Olmeda");
    let all = names(&pack, olmeda, "");
    for name in [
        "Rua 1º de Maio",
        "Avenida Dr. São Pedro VII",
        // An accent that most records of the word have.
        "Beco Coração",
        "Rua Olho d'Agua",
        // Without the house's name.
        "Rua Lima",
    ] {
        assert!(all.iter().any(|own| own == name), "{name}: {all:?}");
    }
    // Nothing says which small word "R MAR" leaves out.
    let alva = town(&pack, "vila alva", "Distrito Um");
    assert_eq!(names(&pack, alva, ""), ["Rua Mar"]);
}

#[test]
fn a_member_need_not_know_how_the_source_writes() {
    let pack = pack(addresses());
    let olmeda = town(&pack, "olmeda", "Olmeda");
    for (text, name) in [
        ("rua flores nov", "Rua Flores Novas"),
        ("R. do 1.º de Maio", "Rua 1º de Maio"),
        ("1 de maio", "Rua 1º de Maio"),
        ("primeiro de maio", "Rua 1º de Maio"),
        ("av. doutor s. pedro", "Avenida Dr. São Pedro VII"),
        ("Largo do Coração", "Largo Coração"),
    ] {
        assert_eq!(names(&pack, olmeda, text), [name], "{text}");
    }
}

/// The source has a few points for all it could not place.
#[test]
fn addresses_from_everywhere_at_one_point_are_left_out() {
    let mut all = addresses();
    let spot = common::at(6500.0);
    for n in 0..20 {
        let locality = format!("LONGE {}", n % 8);
        all.push(address(6500.0, "R LONGE", "1", 9_900_001, &locality));
    }
    let (bytes, report) = build(all.clone());
    assert_eq!(report.not_placed, 20);
    assert_eq!(bytes, build(addresses()).0);
    // As many in a tower of one or two localities do stand there.
    for address in all.iter_mut().filter(|address| address.point == spot) {
        address.locality = "VILA ALVA".into();
    }
    assert_eq!(build(all).1.not_placed, 0);
}

/// An address is never given a town that its source does not say.
#[test]
fn an_address_that_names_another_town_is_left_out() {
    let mut all = addresses();
    // It stands in Vila Alva, and says Olmeda, by name and by short form.
    all.push(address(6000.0, "R LONGE", "1", 9_900_001, "OLMEDA"));
    all.push(address(6000.0, "R LONGE", "1", 9_900_001, "CABO ODA"));
    let (bytes, report) = build(all);
    assert_eq!(report.other_town, 2);
    assert_eq!(bytes, build(addresses()).0);
    // A village of the same name, under a postcode of its own, is itself.
    let mut all = addresses();
    all.push(address(6000.0, "R PERTO", "1", 9_940_001, "OLMEDA"));
    let (bytes, report) = build(all);
    assert_eq!(report.other_town, 0);
    let pack = Pack::read(&bytes).expect("read");
    let alva = town(&pack, "vila alva", "Distrito Um");
    assert_eq!(names(&pack, alva, "perto"), ["Rua Perto"]);
}

/// Some records have a byte of another alphabet where a letter was.
#[test]
fn a_name_with_a_lost_letter_is_not_listed() {
    let mut all = addresses();
    all.push(address(0.0, "R FLOR\u{8a}ES", "1", 9900001, "OLMEDA"));
    all.push(address(4000.0, "R LONGA", "1", 9930001, "SERR\u{fffd}O"));
    let (bytes, report) = build(all);
    assert_eq!(report.names_broken, 1);
    let pack = Pack::read(&bytes).expect("read");
    let olmeda = town(&pack, "olmeda", "Distrito Um");
    let names = names(&pack, olmeda, "");
    assert!(names.iter().all(|name| !name.contains("Flor\u{8a}")));
    assert!(names.contains(&"Rua Longa".to_owned()));
}

/// A street field may hold a family's name. No text of the pack may.
#[test]
fn whose_home_it_is_is_left_out() {
    let mut all = addresses();
    for home in HOMES {
        all.push(address(0.0, home, "1", 9900077, "OLMEDA"));
    }
    let (bytes, report) = build(all);
    let text = String::from_utf8_lossy(&bytes).to_lowercase();
    for word in [
        "teste",
        "exemplo",
        "familia",
        "família",
        "herdeiros",
        "sem nome",
    ] {
        assert!(!text.contains(word), "{word}");
    }
    assert!(report.names_hidden >= 5, "{report:?}");
    // The address is still there, as one without a street.
    let pack = Pack::read(&bytes).expect("read");
    let olmeda = town(&pack, "olmeda", "Distrito Um");
    let area = pack.areas(olmeda, "olmeda", ALL).expect("areas").rows[0].id;
    let alone = pack.area_postcodes(area).expect("postcodes");
    assert_eq!(alone, ["9900-004", "9900-009", "9900-077"]);
}

#[test]
fn a_merged_parish_is_the_old_ones_where_the_source_tells() {
    let pack = pack(addresses());
    let olmeda = town(&pack, "olmeda", "Distrito Um");
    let found = pack.areas(olmeda, "", ALL).expect("areas");
    let areas: Vec<_> = found
        .rows
        .iter()
        .map(|area| (area.name, area.official_name))
        .collect();
    let whole = "Vale Fundo, Pinhal Novo de Cima e Serro";
    let merged = "União das freguesias de Praial e Santa Olaia";
    assert_eq!(
        areas,
        [
            ("Olmeda", ""),
            ("Praial", merged),
            ("Santa Olaia", merged),
            (
                whole,
                "União das freguesias de Vale Fundo, Pinhal Novo de Cima e Serro"
            ),
        ]
    );
    // The slip went where its postcode is.
    let olaia = town(&pack, "santa olaia", "Olmeda");
    assert_eq!(names(&pack, olaia, ""), ["Rua Mar", "Rua Sol"]);
    let praial = town(&pack, "praial", "Olmeda");
    assert_eq!(names(&pack, praial, ""), ["Rua Mar", "Rua Sal"]);
    // The other is found by each old name, and by the localities in it.
    for (text, by) in [
        ("serro", "Serro"),
        ("pinhal", "Pinhal Novo de Cima"),
        ("fonte", "Fonte Seca"),
    ] {
        let found = pack.areas(olmeda, text, ALL).expect("areas");
        let row = found
            .rows
            .iter()
            .find(|area| area.name == whole)
            .expect("found");
        assert!(row.found_by.is_empty() || row.found_by == by, "{text}");
        let found = pack.towns(text, ALL).expect("towns");
        assert_eq!(found.rows[0].name, whole, "{text}");
    }
}

#[test]
fn towns_are_municipalities_and_their_parts() {
    let pack = pack(addresses());
    let rows = |text| -> Vec<(String, String, Kind)> {
        let found = pack.towns(text, ALL).expect("towns");
        let rows = found.rows.iter();
        rows.map(|t| (t.name.into(), t.within.into(), t.kind))
            .collect()
    };
    let olmeda = rows("olmeda");
    // Two municipalities of one name are told apart by where they are.
    assert_eq!(
        olmeda[0],
        ("Olmeda".into(), "Distrito Um".into(), Kind::District)
    );
    assert!(olmeda.contains(&("Olmeda".into(), "Ilha Dois".into(), Kind::District)));
    assert_eq!(olmeda[1], ("Olmeda".into(), "Olmeda".into(), Kind::Suburb));
    // Which of the two it is stays with the street, for the address.
    for within in ["Distrito Um", "Ilha Dois"] {
        let streets = Scope::Town(town(&pack, "olmeda", within));
        let found = pack.streets(streets, "", ALL).expect("streets");
        assert!(found.total > 0);
        for street in found.rows {
            assert_eq!((street.place, street.within), ("Olmeda", within));
        }
    }
    // One is found by any word of its name, and its parish by its own.
    assert_eq!(rows("alva")[0].0, "Vila Alva");
    assert_eq!(rows("são brás")[0].0, "São Brás");
    assert_eq!(rows("carola")[0].0, "Çarola");
}

#[test]
fn it_says_whose_data_it_is_and_what_it_made() {
    let (bytes, report) = build(addresses());
    let pack = Pack::read(&bytes).expect("read");
    let info = pack.info();
    assert_eq!(
        (info.country.as_str(), info.version.as_str()),
        ("PT", "2026-10")
    );
    assert_eq!(info.credit, "INE · DGT");
    assert_eq!(info.licence, "CC BY 4.0");
    for said in [
        "Instituto Nacional de Estatística",
        "Direção-Geral do Território",
        "creativecommons.org/licenses/by/4.0",
        "Os dados foram alterados",
        "The data was changed",
        "não aprovam",
    ] {
        assert!(info.notice.contains(said), "{said}");
    }
    assert_eq!(report.addresses, addresses().len());
    assert_eq!((report.towns, report.areas), (3, 6));
    assert_eq!((report.merged_split, report.merged_whole), (1, 1));
    assert_eq!((report.no_street, report.names_without_kind), (1, 1));
    assert_eq!(report.other_doors, 1);
    assert!(report.names_written > report.streets);
}

#[test]
fn the_same_addresses_in_any_order_give_the_same_bytes() {
    let one = build(addresses());
    let mut all = addresses();
    all.reverse();
    assert_eq!(build(all.clone()), one);
    // And not only from the end: every third first.
    for step in [3, 7] {
        let n = all.len();
        let order = (0..step).flat_map(|from| (from..n).step_by(step));
        let mixed: Vec<Address> = order.map(|n| all[n].clone()).collect();
        assert_eq!(build(mixed), one);
    }
}

#[test]
fn what_cannot_be_placed_is_counted_and_a_bad_release_refused() {
    let mut all = addresses();
    all.push(address(500_000.0, "R LONGE", "1", 9900001, "LONGE"));
    let mut nowhere = address(0.0, "R LONGE", "1", 9900001, "LONGE");
    nowhere.point = None;
    all.push(nowhere);
    let mut none = address(0.0, "R LONGE", "1", 9900001, "LONGE");
    none.postcode = None;
    all.push(none);
    let (bytes, report) = build(all);
    assert_eq!((report.no_parish, report.no_postcode), (2, 1));
    assert_eq!(bytes, build(addresses()).0);

    let limits = limits();
    for release in ["", "2026", "2026-13", "2026-1", "26-10", "abcd-10"] {
        let refused = Builder::new(&limits, release).err();
        assert!(matches!(refused, Some(BuildError::Release(_))), "{release}");
    }
    let empty = Builder::new(&limits, "2026-10").expect("release").finish();
    assert!(matches!(empty, Err(BuildError::Empty)));
}

/// Whoever lives on a farm is in its name in many ways. All are hidden
/// while it has hardly an address, whichever word says it.
#[test]
fn a_farm_with_a_persons_name_is_hidden_however_it_is_written() {
    let listed = |names: &[(&str, usize)]| {
        let mut all = vec![address(6000.0, "R FLORES", "1", 9_900_001, "X")];
        for (n, (name, times)) in names.iter().enumerate() {
            for house in 0..*times {
                let house = (house + 1).to_string();
                all.push(address(
                    6000.0,
                    name,
                    &house,
                    8_000_000 + n as u32 * 1000,
                    "X",
                ));
            }
        }
        let pack = pack(all);
        let alva = town(&pack, "vila alva", "Distrito Um");
        let rows = names_all(&pack, alva);
        rows.into_iter()
            .filter(|name| name != "Rua Flores")
            .collect::<Vec<_>>()
    };
    for name in [
        "MTE DA MARIA TESTE",
        "QTA D MARIA TESTE",
        "QTA D. TESTE",
        "QTA DONA TESTE",
        "QTA DA DONA TESTE",
        "QTA SENHOR TESTE",
        "QTA DA SENHORA TESTE",
        "QTA SRA TESTE",
        "QTA DOUTOR TESTE",
        "QTA DOUTORA TESTE",
        "QTA DRA TESTE",
        "CSL ANTONIO TESTE",
        "CSL ANTÓNIO TESTE",
        "CSL MANUEL TESTE",
        "CSL DO MANUEL",
        "MTE NOVO DO JOAQUIM TESTE",
        "MTE DA TIA TESTE",
        "PTO JOSE TESTE",
    ] {
        assert!(listed(&[(name, 2)]).is_empty(), "{name}");
        // With more addresses it is a place like another.
        assert_eq!(listed(&[(name, 3)]).len(), 1, "{name}");
    }
    // Places called after a saint, or after no one.
    for name in [
        "QTA S JOSE",
        "QTA NOSSA SENHORA SAUDE",
        "MTE SANTA MARIA",
        "VALE D AGUA",
        "MTE NOVO",
    ] {
        assert_eq!(listed(&[(name, 1)]).len(), 1, "{name}");
    }
}

/// One street written in two ways, of which only one says that it is a
/// home, is hidden under both.
#[test]
fn one_way_of_writing_a_home_hides_the_others() {
    for (one, other) in [
        ("QTA PROFESSOR TESTE", "QTA PROF TESTE"),
        ("QTA PADRE TESTE", "QTA PE TESTE"),
    ] {
        let all = vec![
            address(6000.0, "R FLORES", "1", 9_900_001, "X"),
            address(6000.0, one, "1", 9_900_002, "X"),
            address(6000.0, other, "2", 9_900_002, "X"),
        ];
        let (_, report) = build(all.clone());
        assert_eq!(
            (report.names_hidden, report.addresses_hidden),
            (1, 2),
            "{one}"
        );
        let pack = pack(all);
        let alva = town(&pack, "vila alva", "Distrito Um");
        assert_eq!(names_all(&pack, alva), ["Rua Flores"]);
    }
}

fn names_all(pack: &Pack, town: TownId) -> Vec<String> {
    names(pack, town, "")
}
